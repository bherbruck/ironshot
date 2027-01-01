// Run against the offline file or a local container. See docs/browser.md.
import { chromium } from "playwright-core";
import assert from "node:assert/strict";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { readFile } from "node:fs/promises";

// Both containers carry the same three clips, including an unnamed clip
// with a fractional duration and a one-key static pose.
function animationFixture(glb) {
  const values = [0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 1, 0, 0, 0, 4, 0, 0, 0, 2.5, 0, 0, 0, 0, 3, 0];
  const data = Buffer.alloc(values.length * 4);
  values.forEach((v, i) => data.writeFloatLE(v, i * 4));
  const accessor = (byteOffset, type, count, max) => ({
    bufferView: 0,
    byteOffset,
    componentType: 5126,
    type,
    count,
    max,
    min: max?.map(() => 0),
  });
  const clip = (name, input, output) => ({
    name,
    channels: [{ sampler: 0, target: { node: 0, path: "translation" } }],
    samplers: [{ input, output }],
  });
  const json = JSON.stringify({
    asset: { version: "2.0" },
    buffers: [
      {
        byteLength: data.length,
        uri: glb ? undefined : "data:application/octet-stream;base64," + data.toString("base64"),
      },
    ],
    bufferViews: [{ buffer: 0, byteLength: data.length }],
    accessors: [
      accessor(0, "VEC3", 3, [1, 1, 0]),
      accessor(36, "SCALAR", 2, [1]),
      accessor(44, "VEC3", 2),
      accessor(68, "SCALAR", 2, [2.5]),
      accessor(76, "VEC3", 2),
      accessor(36, "SCALAR", 1, [0]),
      accessor(44, "VEC3", 1),
    ],
    meshes: [{ primitives: [{ attributes: { POSITION: 0 } }] }],
    nodes: [{ mesh: 0 }],
    scenes: [{ nodes: [0] }],
    animations: [clip("Slide", 1, 2), clip(undefined, 3, 4), clip("Hold", 5, 6)],
  });
  if (!glb) return Buffer.from(json);
  const text = Buffer.from(json.padEnd(Math.ceil(json.length / 4) * 4));
  const word = (value) => {
    const bytes = Buffer.alloc(4);
    bytes.writeUInt32LE(value);
    return bytes;
  };
  return Buffer.concat([
    Buffer.from("glTF"),
    word(2),
    word(28 + text.length + data.length),
    word(text.length),
    Buffer.from("JSON"),
    text,
    word(data.length),
    Buffer.from("BIN\0"),
    data,
  ]);
}
const input = process.argv[2] ?? "target/viewer/index.html";
const source = /^https?:/.test(input) ? new URL(input).href : pathToFileURL(resolve(input)).href;
const cpuOnly = process.env.CPU_ONLY === "1";
const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM,
  headless: true,
  args: cpuOnly ? ["--disable-gpu"] : [],
});
try {
  const unsupported = await browser.newPage();
  await unsupported.addInitScript(() => {
    Object.defineProperty(window, "VideoEncoder", { value: undefined });
    Object.defineProperty(navigator, "gpu", { value: undefined });
  });
  await unsupported.goto(source + "#coupling");
  await unsupported.waitForSelector("body[data-ready=true]");
  assert.equal(await unsupported.textContent("#parts"), "15 parts");
  assert.equal(await unsupported.textContent("#gltfCamera option:checked"), "Assembly");
  assert.equal(await unsupported.textContent("#duration"), "6.000 s");
  assert.equal(await unsupported.textContent("#webm"), "WebM unavailable");
  assert.ok(await unsupported.isDisabled("#webm"));
  assert.ok(await unsupported.isEnabled('#format option[value="gif"]'));
  await unsupported.close();
  for (const fallback of cpuOnly ? [true] : [true, false]) {
    const page = await browser.newPage({ viewport: { width: 980, height: 690 } });
    const errors = [];
    page.on("pageerror", (error) => {
      errors.push(error);
      console.error(error);
    });
    page.on("console", (event) => {
      if (event.type() === "error") errors.push(event.text());
    });
    page.on("request", (r) => {
      if (r.url() !== source && /^https?:/.test(r.url())) errors.push(r.url());
    });
    if (fallback)
      await page.addInitScript(() => Object.defineProperty(navigator, "gpu", { value: undefined }));
    await page.goto(source);
    await page.waitForSelector("body[data-ready=true]", { timeout: 12000 });
    const active = () => page.getAttribute("body", "data-backend");
    const mode = await active();
    console.log(fallback ? "WebGPU disabled" : "Auto", mode);
    if (fallback || process.env.REQUIRE_GPU) assert.equal(mode, fallback ? "cpu" : "gpu");
    assert.equal(await page.textContent("#parts"), "56 parts");
    await page.selectOption("#scene", "coated");
    assert.equal(await page.textContent("#scene option:checked"), "F6 thin film");
    assert.equal(await page.textContent("#parts"), "15 parts");
    assert.equal(await page.inputValue("#gltfCamera"), "0");
    await page.selectOption("#scene", "coupling");
    assert.equal(await page.textContent("#parts"), "15 parts");
    assert.equal(await page.inputValue("#gltfCamera"), "0");
    await page.selectOption("#scene", "bearing");
    assert.equal(await page.textContent("#parts"), "56 parts");
    await page.click("#studio summary");
    if (mode === "cpu") assert.ok(await page.isDisabled("#quality"));
    if (mode === "gpu" && process.env.REQUIRE_GPU) assert.ok(await page.isEnabled("#quality"));
    await page.setInputFiles("#hdrFile", {
      name: "dome.hdr",
      mimeType: "application/octet-stream",
      buffer: Buffer.from(
        "#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 1\n\x80\x40\x20\x81",
        "latin1",
      ),
    });
    await page.waitForFunction(() => document.querySelector("#light").value === "hdri");
    await page.selectOption("#finish", "copper");
    await page.selectOption("#light", "strips");
    await page.locator("#angle").fill("90");
    assert.equal(await page.textContent("#degrees"), "90°");
    await page.locator("#angle").fill("0");
    await page.selectOption("#light", "softbox");
    await page.locator("#strength").fill("1.75");
    assert.equal(await page.textContent("#gain"), "1.75×");
    await page.check("#floor");
    await page.locator("#ev").fill("0.5");
    assert.equal(await page.textContent("#stops"), "0.5 EV");
    if (mode === "gpu" && (await page.isEnabled("#quality"))) {
      await page.selectOption("#quality", "128");
      await page.waitForSelector("#progress:not([hidden])");
      const exportFrame = page.waitForEvent("download");
      await page.click("#export");
      const snapshot = await exportFrame;
      assert.ok((await readFile(await snapshot.path())).length > 10000);
      assert.ok(await page.isVisible("#progress"));
      await page.click("#studio summary");
      await page.click("#tune");
      await page.locator("#bounces").fill("3");
      assert.equal(await page.textContent("#depth"), "3");
      await page.selectOption("#quality", "32");
      await page.selectOption("#guiding", "4096");
      await page.waitForFunction(() => document.querySelector("#guideHelp").textContent.includes("Trained"));
      await page.locator("#bounces").fill("0");
      assert.ok(await page.isDisabled("#guiding"));
      await page.locator("#bounces").fill("3");
      await page.selectOption("#guiding", "0");
      await page.click("#pickFocus");
      await page.locator("#viewport").click({ position: { x: 210, y: 321 } });
      assert.equal(await page.inputValue("#aperture"), "2");
      assert.notEqual(await page.inputValue("#focus"), "100");
      await page.click("#studio summary");
      await page.locator("#aperture").fill("1.5");
      await page.selectOption("#resolution", "1920");
      await page.selectOption("#quality", "32");
      await page.click("#export");
      await page.waitForSelector("#export.busy");
      await page.keyboard.press("Escape");
      await page.waitForSelector("#export:not(.busy)");
      const still = page.waitForEvent("download", { timeout: 60000 });
      await page.click("#export");
      const full = await readFile(await (await still).path());
      assert.equal(full.readUInt32BE(16), 1920);
      assert.equal(full.readUInt32BE(20), Math.round((1920 * (690 - 66 - 88)) / 980));
      await page.click("#studio summary");
      await page.selectOption("#resolution", "0");
      await page.selectOption("#quality", "0");
      assert.ok(await page.isDisabled("#aperture"));
      await page.click("#tune");
      assert.ok(await page.isHidden("#progress"));
    }
    await page.click("#restore");
    assert.equal(await page.inputValue("#finish"), "original");
    assert.ok(!(await page.isChecked("#floor")));
    await page.click("#pickPart");
    await page.locator("#viewport").click({ position: { x: 210, y: 321 } });
    const id = await page.inputValue("#part");
    assert.ok(Number(id) > 0);
    assert.equal(await page.inputValue("#finish"), "inherit");
    await page.selectOption("#finish", "copper");
    await page.selectOption("#part", "0");
    assert.equal(await page.inputValue("#finish"), "original");
    await page.selectOption("#part", id);
    assert.equal(await page.inputValue("#finish"), "copper");
    await page.selectOption("#format", "gif");
    await page.selectOption("#gifSize", "320");
    await page.selectOption("#frameStep", "2");
    if (mode === "gpu" && (await page.isEnabled("#quality"))) {
      await page.selectOption("#quality", "32");
      await page.selectOption("#animationSamples", "4");
    }
    await page.click("#export");
    await page.waitForSelector("#export.busy");
    await page.keyboard.press("Escape");
    await page.waitForSelector("#export:not(.busy)");
    const gif = page.waitForEvent("download", { timeout: 90000 });
    await page.click("#export");
    const animation = await gif;
    assert.equal(animation.suggestedFilename(), "bearing.gif");
    const loop = await readFile(await animation.path());
    assert.equal(loop.toString("ascii", 0, 6), "GIF89a");
    assert.equal(loop.readUInt16LE(6), 320);
    assert.equal(loop.readUInt16LE(8), 175);
    assert.equal(loop.at(-1), 0x3b);
    const decoded = await page.evaluate(async (encoded) => {
      const decoder = new ImageDecoder({
        type: "image/gif",
        data: Uint8Array.from(atob(encoded), (c) => c.charCodeAt(0)),
      });
      await decoder.tracks.ready;
      const count = decoder.tracks.selectedTrack.frameCount;
      const canvas = document.createElement("canvas");
      canvas.width = 64;
      canvas.height = 40;
      const ctx = canvas.getContext("2d", { willReadFrequently: true });
      const frame = async (frameIndex) => {
        const { image } = await decoder.decode({ frameIndex });
        ctx.drawImage(image, 0, 0, 64, 40);
        image.close();
        return ctx.getImageData(0, 0, 64, 40).data;
      };
      const first = await frame(0);
      const middle = await frame(24);
      decoder.close();
      return { count, changed: first.filter((v, i) => Math.abs(v - middle[i]) > 45).length };
    }, loop.toString("base64"));
    assert.equal(decoded.count, 48);
    assert.ok(decoded.changed > 150, "Animation must contain moving parts");
    console.log("GIF", mode, loop.length, "bytes", decoded.count, "frames");
    await page.waitForFunction(() => document.querySelector("#frame").value === "000");
    await page.click("#studio summary");
    await page.selectOption("#format", "webm");
    await page.selectOption("#movieSize", "320");
    assert.match(await page.textContent("#imageSize"), /320 × 176 px · 48 frames · 12 fps/);
    await page.click("#export");
    await page.waitForSelector("#export.busy");
    await page.click("#export");
    await page.waitForSelector("#export:not(.busy)");
    const movie = page.waitForEvent("download", { timeout: 90000 });
    await page.click("#export");
    const clip = await movie;
    assert.equal(clip.suggestedFilename(), "bearing.webm");
    const video = await readFile(await clip.path());
    assert.equal(video.readUInt32BE(), 0x1a45dfa3);
    const decodeMovie = (bytes, time) =>
      page.evaluate(
        async ({ encoded, time }) => {
          const data = Uint8Array.from(atob(encoded), (c) => c.charCodeAt(0));
          const url = URL.createObjectURL(new Blob([data], { type: "video/webm" }));
          const video = document.createElement("video");
          // loadeddata and seeked can fire before the decoded frame reaches
          // the compositor. Read back only after the actual frame is presented.
          const presented = () =>
            new Promise((resolve, reject) => {
              const timer = setTimeout(() => reject(Error("Timed out decoding WebM")), 8000);
              video.onerror = () => reject(Error(video.error.message));
              video.requestVideoFrameCallback((_, metadata) => {
                clearTimeout(timer);
                resolve(metadata.mediaTime);
              });
            });
          try {
            const ready = presented();
            video.src = url;
            const start = await ready;
            const canvas = document.createElement("canvas");
            const ctx = canvas.getContext("2d", { willReadFrequently: true });
            const capture = () => {
              ctx.drawImage(video, 0, 0, 64, 40);
              return ctx.getImageData(0, 0, 64, 40).data;
            };
            const first = capture();
            const seeking = presented();
            video.currentTime = time;
            const sought = await seeking;
            const middle = capture();
            return {
              size: [video.videoWidth, video.videoHeight],
              duration: video.duration,
              start,
              sought,
              lit: [first, middle].map(
                (data) => data.filter((v, i) => i % 4 === 0 && v > 105).length,
              ),
              changed: first.filter((v, i) => Math.abs(v - middle[i]) > 45).length,
            };
          } finally {
            URL.revokeObjectURL(url);
          }
        },
        { encoded: bytes.toString("base64"), time },
      );
    const playback = await decodeMovie(video, 2.1);
    assert.deepEqual(playback.size, [320, 176]);
    assert.equal(playback.start, 0);
    assert.ok(Math.abs(playback.sought - 25 / 12) < 0.001, "Expected the frame containing 2.1 s");
    assert.ok(
      playback.lit.every((n) => n > 50),
      "Both frames should show a lit assembly",
    );
    assert.ok(Math.abs(playback.duration - 4) < 0.001);
    assert.ok(playback.changed > 150, "Decoded WebM must contain moving parts");
    console.log("WebM", mode, video.length, "bytes", playback.duration, "seconds");
    await page.waitForFunction(() => document.querySelector("#frame").value === "000");
    await page.click("#studio summary");
    await page.selectOption("#format", "png");
    await page.click("#clearParts");
    assert.equal(await page.inputValue("#part"), "0");
    await page.keyboard.press("Escape");
    await page.click("#play");
    await page.waitForFunction(() => Number(document.querySelector("#frame").value) > 2);
    await page.click("#play");
    await page.locator("#seek").fill("48");
    await page.waitForFunction(() => document.querySelector("#frame").value === "048");
    await page.click("#prev");
    await page.waitForFunction(() => document.querySelector("#frame").value === "047");
    await page.click("#nextFrame");
    await page.selectOption("#speed", ".5");
    await page.selectOption("#projection", { index: 1 });
    await page.mouse.move(480, 300);
    await page.mouse.down();
    await page.mouse.move(520, 320, { steps: 5 });
    await page.mouse.up();
    await page.click("#fitView");
    await page.selectOption("#scene", "planetary");
    await page.waitForFunction(() => document.querySelector("#frame").value === "000");
    assert.equal(await page.textContent("#parts"), "41 parts");
    const png = page.waitForEvent("download");
    await page.click("#export");
    const file = await png;
    assert.equal(file.suggestedFilename(), "planetary-000.png");
    const bytes = await readFile(await file.path());
    assert.ok(bytes.length > 10000, "PNG should contain actual geometry");
    assert.equal(bytes.toString("hex", 0, 8), "89504e470d0a1a0a");
    const pixels = await page.evaluate(async (b64) => {
      const im = new Image();
      im.src = "data:image/png;base64," + b64;
      await im.decode();
      const c = document.createElement("canvas");
      c.width = 64;
      c.height = 32;
      const ctx = c.getContext("2d");
      ctx.drawImage(im, 0, 0, 64, 32);
      const data = ctx.getImageData(0, 0, 64, 32).data;
      return data.filter((v, i) => i % 4 === 0 && v > 105).length;
    }, bytes.toString("base64"));
    assert.ok(pixels > 50, "Expected a lit model in PNG");
    console.log("PNG", bytes.length, "bytes,", pixels, "bright samples");
    const model = (name, text) =>
      page.setInputFiles("#file", {
        name,
        mimeType: "application/octet-stream",
        buffer: Buffer.from(text),
      });
    await model("bad.stl", "oops");
    await page.waitForSelector("#notice");
    assert.equal(await page.inputValue("#scene"), "planetary");
    await model("triangle.obj", "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n");
    await page.waitForFunction(() => document.querySelector("#scene").value === "local");
    assert.equal(await page.textContent("#parts"), "1 part");
    assert.ok(await page.isHidden("#clipControls"));
    await page.click("#studio summary");
    await page.click("#motion");
    await page.uncheck("#turntable");
    await page.click("#recordKey");
    await page.locator("#seek").fill("96");
    await page.waitForFunction(() => document.querySelector("#frame").value === "096");
    await page.locator("#scale").fill("144");
    await page.locator("#panX").fill("40");
    await page.locator("#roll").fill("30");
    await page.keyboard.press("k");
    assert.equal(await page.textContent("#keyCount"), "2 keys");
    const cameraDownload = page.waitForEvent("download");
    await page.click("#saveKeys");
    const cameraFile = await cameraDownload;
    assert.equal(cameraFile.suggestedFilename(), "triangle-camera.json");
    const cameraBytes = await readFile(await cameraFile.path());
    const track = JSON.parse(cameraBytes);
    assert.equal(track.turntable, false);
    assert.deepEqual(
      track.keys.map((k) => k.frame),
      [0, 96],
    );
    assert.equal(track.keys[1].zoom, 1.44);
    await page.fill("#moveFrame", "80");
    await page.click("#moveKey");
    await page.waitForSelector("#key-80");
    await page.click("#undoKey");
    await page.selectOption("#keyList", "96");
    await page.waitForFunction(() => document.querySelector("#frame").value === "096");
    await page.click("#removeKey");
    assert.equal(await page.locator("#keyMarkers button").count(), 1);
    await page.click("#undoKey");
    assert.equal(await page.locator("#keyMarkers button").count(), 2);
    await page.click("#clearKeys");
    await page.setInputFiles("#keyFile", {
      name: "camera.json",
      mimeType: "application/json",
      buffer: cameraBytes,
    });
    await page.waitForSelector("#key-0");
    await page.click("#key-0");
    await page.waitForFunction(() => document.querySelector("#scale").value === "100");
    await page.locator("#seek").fill("48");
    await page.waitForFunction(() => document.querySelector("#scale").value === "120");
    assert.equal(await page.inputValue("#panX"), "20");
    assert.equal(await page.inputValue("#roll"), "15");
    if (mode === "cpu") {
      const preview = await page.evaluate(() => {
        const canvas = document.createElement("canvas");
        canvas.width = 80;
        canvas.height = 44;
        const ctx = canvas.getContext("2d");
        ctx.drawImage(document.getElementById("cpu"), 0, 0, 80, 44);
        return Array.from(ctx.getImageData(0, 0, 80, 44).data);
      });
      await page.click("#studio summary");
      await page.selectOption("#format", "gif");
      const cameraGif = page.waitForEvent("download");
      await page.click("#export");
      const encoded = (await readFile(await (await cameraGif).path())).toString("base64");
      const errors = await page.evaluate(
        async ({ encoded, preview }) => {
          const decoder = new ImageDecoder({
            type: "image/gif",
            data: Uint8Array.from(atob(encoded), (c) => c.charCodeAt(0)),
          });
          const canvas = document.createElement("canvas");
          canvas.width = 80;
          canvas.height = 44;
          const ctx = canvas.getContext("2d", { willReadFrequently: true });
          const distance = async (frameIndex) => {
            const { image } = await decoder.decode({ frameIndex });
            ctx.drawImage(image, 0, 0, 80, 44);
            image.close();
            const data = ctx.getImageData(0, 0, 80, 44).data;
            return data.reduce((sum, v, i) => sum + Math.abs(v - preview[i]), 0) / data.length;
          };
          const errors = [await distance(0), await distance(24)];
          decoder.close();
          return errors;
        },
        { encoded, preview },
      );
      assert.ok(
        errors[1] < 4 && errors[1] < errors[0] / 2,
        "Export should match the keyed preview",
      );
      await page.waitForFunction(() => document.querySelector("#frame").value === "048");
    }
    for (const glb of [false, true]) {
      await model(glb ? "clips.glb" : "clips.gltf", animationFixture(glb));
      await page.waitForFunction(() => document.querySelector("#duration").value === "1.000 s");
      assert.deepEqual(await page.locator("#clip option").allTextContents(), [
        "Slide",
        "Clip 2",
        "Hold",
      ]);
      await page.selectOption("#clip", "1");
      assert.equal(await page.textContent("#duration"), "2.500 s");
      assert.equal(await page.getAttribute("#seek", "max"), "60");
      await page.fill("#elapsed", "1.25");
      await page.press("#elapsed", "Enter");
      await page.waitForFunction(() => document.querySelector("#frame").value === "030");
      await page.locator("#seek").fill("59");
      await page.uncheck("#loop");
      await page.click("#play");
      await page.waitForFunction(() => document.querySelector("#elapsed").value === "2.500");
      assert.equal(await page.getAttribute("#play", "aria-label"), "Play");
      await page.selectOption("#clip", "2");
      assert.equal(await page.textContent("#duration"), "0.000 s");
      assert.ok(await page.isDisabled("#play"));
      await page.selectOption("#clip", "0");
      assert.ok(await page.isEnabled("#play"));
      assert.equal(await page.inputValue("#elapsed"), "0.000");
      await page.selectOption("#clip", "1");
    }
    await page.selectOption("#speed", "1");
    await page.click("#studio summary");
    await page.selectOption("#format", "gif");
    if (await page.isEnabled("#animationSamples"))
      await page.selectOption("#animationSamples", "0");
    assert.match(await page.textContent("#imageSize"), /30 frames · 12 fps/);
    const clipFile = page.waitForEvent("download");
    await page.click("#export");
    const selected = await clipFile;
    assert.equal(selected.suggestedFilename(), "clips.gif");
    const exported = await readFile(await selected.path());
    const poses = await page.evaluate(async (encoded) => {
      const decoder = new ImageDecoder({
        type: "image/gif",
        data: Uint8Array.from(atob(encoded), (c) => c.charCodeAt(0)),
      });
      await decoder.tracks.ready;
      const count = decoder.tracks.selectedTrack.frameCount;
      const { image } = await decoder.decode({ frameIndex: count - 1 });
      const end = image.timestamp + image.duration;
      image.close();
      decoder.close();
      return { count, end };
    }, exported.toString("base64"));
    assert.deepEqual(poses, { count: 30, end: 2500000 });
    // Verify the saved project is portable across scene changes without
    // referring back to either of the original files.
    await page.selectOption("#clip", "0");
    await page.click("#quickKey");
    await page.selectOption("#clip", "1");
    await page.click("#quickKey");
    await page.locator("#seek").fill("48");
    await page.waitForFunction(() => document.querySelector("#frame").value === "048");
    await page.click("#in");
    await page.click("#quickKey");
    await page.locator("#seek").fill("30");
    await page.waitForFunction(() => document.querySelector("#frame").value === "030");
    await page.selectOption("#speed", ".5");
    await page.click("#studio summary");
    await page.selectOption("#finish", "steel");
    if (mode === "cpu") {
      await page.click("#pickPart");
      const position = await page.evaluate(() => {
        const c = document.getElementById("cpu");
        const data = c.getContext("2d").getImageData(0, 0, c.width, c.height).data;
        let sumX = 0,
          sumY = 0,
          n = 0;
        for (let i = 0; i < data.length; i += 4) {
          if (data[i] < 75) continue;
          sumX += (i / 4) % c.width;
          sumY += Math.floor(i / 4 / c.width);
          n++;
        }
        return {
          x: ((sumX / n) * c.clientWidth) / c.width,
          y: ((sumY / n) * c.clientHeight) / c.height,
        };
      });
      await page.locator("#viewport").click({ position });
      await page.selectOption("#finish", "copper");
    }
    const panorama = Buffer.from(
      "#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 1\n\x80\x40\x20\x81",
      "latin1",
    );
    await page.setInputFiles("#hdrFile", {
      name: "project.hdr",
      mimeType: "image/vnd.radiance",
      buffer: panorama,
    });
    await page.waitForFunction(() => document.querySelector("#light").value === "hdri");
    await page.locator("#angle").fill("45");
    await page.locator("#strength").fill("1.25");
    await page.locator("#ev").fill("0.6");
    await page.check("#floor");
    const rasterSnapshot = () =>
      page.evaluate(async () => {
        await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
        return document.getElementById("cpu").toDataURL();
      });
    const before = mode === "cpu" ? await rasterSnapshot() : null;
    const projectDownload = page.waitForEvent("download");
    await page.click("#saveProject");
    const projectFile = await projectDownload;
    assert.equal(projectFile.suggestedFilename(), "clips.ironshot");
    const projectBytes = await readFile(await projectFile.path());
    assert.equal(projectBytes.toString("ascii", 0, 8), "IRONSHOT");
    assert.ok(projectBytes.includes(animationFixture(true)) && projectBytes.includes(panorama));
    await page.selectOption("#scene", "planetary");
    await page.waitForFunction(() => document.querySelector("#frame").value === "000");
    await page.setInputFiles("#projectFile", {
      name: "clips.ironshot",
      mimeType: "application/octet-stream",
      buffer: projectBytes,
    });
    await page.waitForFunction(() => document.querySelector("#frame").value === "030");
    assert.equal(await page.inputValue("#scene"), "local");
    assert.equal(await page.inputValue("#clip"), "1");
    assert.equal(await page.inputValue("#speed"), ".5");
    assert.equal(await page.textContent("#environment"), "project.hdr");
    assert.equal(await page.inputValue("#light"), "hdri");
    assert.equal(await page.inputValue("#angle"), "45");
    assert.equal(await page.inputValue("#strength"), "1.25");
    assert.equal(await page.inputValue("#ev"), "0.6");
    assert.ok(await page.isChecked("#floor"));
    assert.equal(await page.locator("#keyMarkers button").count(), 2);
    if (mode === "cpu") {
      assert.equal(await page.inputValue("#finish"), "copper");
      assert.ok(
        before === (await rasterSnapshot()),
        "Restored project must reproduce all CPU pixels",
      );
    }
    await model("cut.ironshot", projectBytes.subarray(0, -1));
    await page.waitForFunction(() =>
      document.querySelector("#notice").textContent.includes("truncated"),
    );
    assert.equal(await page.inputValue("#clip"), "1");
    if (mode === "cpu")
      assert.ok(
        before === (await rasterSnapshot()),
        "Opening a corrupt project must preserve the view",
      );
    await page.selectOption("#clip", "0");
    assert.equal(await page.locator("#keyMarkers button").count(), 1);
    console.log("Viewer project", mode, projectBytes.length, "bytes");
    await page.setViewportSize({ width: 390, height: 844 });
    const controls = await page.locator("#clipControls").boundingBox();
    assert.ok(controls.x >= 0 && controls.x + controls.width <= 390);
    await page.selectOption("#scene", "bearing");
    assert.ok(await page.isHidden("#clipControls"));
    await page.click("#studio summary");
    await page.selectOption("#light", "focus");
    assert.equal(await page.textContent("#light option:checked"), "Focus");
    assert.equal(await page.inputValue("#spread"), "");
    assert.equal(await page.inputValue("#lightShape"), "");
    const defaultFocus = mode === "cpu" ? await rasterSnapshot() : null;
    await page.selectOption("#lightShape", "ellipse");
    await page.fill("#spread", "82.5");
    await page.locator("#spread").blur();
    const customFocus = mode === "cpu" ? await rasterSnapshot() : null;
    if (mode === "cpu")
      assert.ok(customFocus !== defaultFocus, "Beam controls change the render");
    const builtInDownload = page.waitForEvent("download");
    await page.click("#saveProject");
    const builtIn = await readFile(await (await builtInDownload).path());
    assert.equal(builtIn.readUInt32LE(16), 0, "Unrelated local models stay out of the project");
    assert.equal(builtIn.readUInt32LE(20), 0, "A prior scene's HDR stays out of the project");
    await page.selectOption("#scene", "planetary");
    await model("bearing.ironshot", builtIn);
    await page.waitForFunction(() => document.querySelector("#scene").value === "bearing");
    assert.equal(await page.textContent("#parts"), "56 parts");
    assert.equal(await page.inputValue("#light"), "focus");
    assert.equal(await page.inputValue("#spread"), "82.5");
    assert.equal(await page.inputValue("#lightShape"), "ellipse");
    if (mode === "cpu")
      assert.ok(
        customFocus === (await rasterSnapshot()),
        "The saved panel lighting must reproduce the scene",
      );
    await page.waitForTimeout(200);
    assert.equal(await active(), mode);
    if (mode === "gpu") {
      await page.selectOption("#backend", "cpu");
      await page.waitForFunction(() => document.querySelector("#cpu").width === 390);
      await page.selectOption("#backend", "gpu");
      assert.equal(await active(), "gpu");
    }
    assert.equal(await page.evaluate(() => document.body.scrollWidth), 390);
    // Two separately decoded sources, with a reversed and trimmed shot, a
    // scene transition, and one local model shared by two saved snapshots.
    await model("clips.ironshot", projectBytes);
    await page.waitForFunction(() => document.querySelector("#scene").value === "local");
    await page.click("#editSequence");
    await page.click("#addShot");
    const setField = async (id, value) => {
      await page.locator(id).fill(String(value));
      await page.locator(id).press("Enter");
    };
    await setField("#shotOut", 15);
    await page.selectOption("#rate", "-2");
    assert.equal(await page.evaluate(() => document.body.scrollWidth), 390);
    await page.setViewportSize({ width: 1024, height: 720 });
    await page.click("#copyShot");
    await page.click("#leftShot");
    await page.click("#programMode");
    await page.click("#loadShot");
    await page.selectOption("#clip", "0");
    await page.click("#updateShot");
    await setField("#shotName", "Slide");
    await setField("#shotOut", 15);
    await page.selectOption("#scene", "bearing");
    await page.click("#addShot");
    await setField("#shotOut", 7);
    await page.selectOption("#transition", "dissolve");
    await setField("#overlap", 3);
    await page.click("#deleteShot");
    await page.click("#undoShot");
    assert.equal(await page.locator("#strip button").count(), 3);
    await page.click("#programMode");
    assert.equal(await page.textContent("#total"), " / 020");
    await page.click("#play");
    await page.waitForFunction(() => document.querySelector("#frame").value !== "013");
    await page.click("#play");
    await page.locator("#seek").fill("14");
    await page.waitForFunction(() => document.querySelector("#frame").value === "014");
    assert.equal(await page.locator("#strip [data-live]").count(), 2);
    assert.match(await page.textContent("#programName"), /→/);
    const programPixels = () =>
      page.evaluate(async () => {
        await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
        return document.getElementById("program").toDataURL();
      });
    const original = mode === "cpu" ? await programPixels() : null;
    await page.click("#studio summary");
    await page.selectOption("#format", "gif");
    await page.selectOption("#frameStep", "1");
    await page.selectOption("#gifSize", "320");
    assert.match(await page.textContent("#imageSize"), /21 frames · 24 fps/);
    const projectEvent = page.waitForEvent("download");
    await page.click("#saveProject");
    const editFile = await projectEvent;
    assert.equal(editFile.suggestedFilename(), "sequence.ironshot");
    const editBytes = await readFile(await editFile.path());
    assert.equal(editBytes.readUInt32LE(8), 2);
    assert.equal(editBytes.readUInt32LE(16), animationFixture(true).length);
    assert.equal(editBytes.readUInt32LE(20), panorama.length);
    await page.click("#deleteShot");
    await model("sequence.ironshot", editBytes);
    await page.waitForFunction(
      () =>
        document.querySelectorAll("#strip button").length === 3 &&
        document.querySelector("#frame").value === "014",
    );
    assert.equal(await page.inputValue("#transition"), "dissolve");
    assert.equal(await page.inputValue("#overlap"), "3");
    if (mode === "cpu")
      assert.ok(
        original === (await programPixels()),
        "Sequence round trip must reproduce the mixed frame",
      );
    const animationEvent = page.waitForEvent("download", { timeout: 90000 });
    await page.click("#export");
    const movieFile = await animationEvent;
    assert.equal(movieFile.suggestedFilename(), "sequence.gif");
    const cut = await readFile(await movieFile.path());
    const info = await page.evaluate(async (bytes) => {
      const decoder = new ImageDecoder({
        type: "image/gif",
        data: Uint8Array.from(atob(bytes), (c) => c.charCodeAt(0)),
      });
      await decoder.tracks.ready;
      const count = decoder.tracks.selectedTrack.frameCount;
      const canvas = new OffscreenCanvas(80, 40);
      const ctx = canvas.getContext("2d", { willReadFrequently: true });
      const frames = [];
      for (const frameIndex of [0, 14, 20]) {
        const { image } = await decoder.decode({ frameIndex });
        ctx.drawImage(image, 0, 0, 80, 40);
        image.close();
        frames.push(ctx.getImageData(0, 0, 80, 40).data);
      }
      decoder.close();
      return {
        count,
        distinct: frames
          .slice(0, 2)
          .every((rgba, i) => rgba.some((v, j) => Math.abs(v - frames[i + 1][j]) > 15)),
      };
    }, cut.toString("base64"));
    assert.deepEqual(info, { count: 21, distinct: true });
    await page.click("#strip button:first-child");
    assert.equal(await page.inputValue("#rate"), "-2");
    await page.click("#loadShot");
    assert.equal(await page.inputValue("#clip"), "0");
    assert.equal(await page.textContent("#environment"), "project.hdr");
    console.log("Sequence", mode, editBytes.length, "bytes", info.count, "decoded frames");
    await page.click("#editSequence");
    const rig = JSON.parse(animationFixture(false));
    rig.scenes.push({ name: "Detail", nodes: [0] });
    rig.nodes[0].children = [1];
    rig.nodes.push({ camera: 0, translation: [0, 0, 4] });
    rig.cameras = [
      { name: "Dolly", type: "perspective", perspective: { yfov: 1, znear: 0.1, zfar: 100 } },
    ];
    await model("rig.gltf", JSON.stringify(rig));
    await page.waitForFunction(() => document.getElementById("gltfScene").options.length === 2);
    await page.click("#studio summary");
    await page.selectOption("#gltfScene", "1");
    assert.equal(await page.textContent("#gltfScene option:checked"), "Detail");
    await page.selectOption("#gltfCamera", "0");
    assert.equal(await page.textContent("#gltfCamera option:checked"), "Dolly");
    const rigDownload = page.waitForEvent("download");
    await page.click("#saveProject");
    const rigProject = await readFile(await (await rigDownload).path());
    await page.selectOption("#scene", "bearing");
    await model("rig.ironshot", rigProject);
    await page.waitForFunction(() => document.getElementById("gltfCamera").value === "0");
    assert.equal(await page.inputValue("#gltfScene"), "1");
    await page.selectOption("#scene", "bearing");
    await page.selectOption("#scene", "local");
    assert.equal(await page.inputValue("#gltfScene"), "1");
    const film = {
      fps: 30,
      tracks: [
        [
          {
            start: 0,
            end: 16,
            orbit: [-20, 20],
            pitch: [8, -12],
            zoom: [1, 1.2],
            studio: "focus",
            spread: 95,
            light_shape: "rectangle",
            keys: [
              [0, 0],
              [8, 0.6],
              [16, 1],
            ],
          },
          {
            start: 12,
            end: 28,
            input: "gear.glb",
            clip: 1,
            material: "steel",
            ground: true,
            studio: "catalog",
            transition: "wipe",
            keys: [
              [0, 1],
              [16, 0],
            ],
            camera_keys: [
              { frame: 0, zoom: 1, pan_x: -0.15 },
              { frame: 15, zoom: 1.5, roll: 15 },
            ],
          },
        ],
      ],
    };
    const asset = {
      name: "gear.glb",
      mimeType: "model/gltf-binary",
      buffer: animationFixture(true),
    };
    const filmInput = (buffer) => ({ name: "film.json", mimeType: "application/json", buffer });
    const sourceFilm = filmInput(Buffer.from(JSON.stringify(film)));
    await page.setInputFiles("#filmFiles", sourceFilm);
    await page.waitForFunction(() =>
      document.getElementById("notice").textContent.includes("Missing model gear.glb"),
    );
    assert.equal(await page.inputValue("#gltfScene"), "1");
    await page.setInputFiles("#filmFiles", [sourceFilm, asset]);
    await page.waitForFunction(() => document.getElementById("total").textContent === " / 027");
    assert.equal(await page.locator("#strip button").count(), 2);
    await page.locator("#seek").fill("14");
    await page.waitForFunction(() => document.getElementById("frame").value === "014");
    assert.equal(await page.locator("#strip [data-live]").count(), 2);
    const cutFrame = mode === "cpu" ? await programPixels() : null;
    await page.click("#studio summary");
    await page.click("#filmToggle");
    assert.equal(await page.inputValue("#filmFps"), "30");
    await setField("#filmFps", 24);
    assert.match(await page.textContent("#imageSize"), /24 fps/);
    await setField("#filmFps", 30);
    const portable = page.waitForEvent("download");
    await page.click("#saveProject");
    const restoredBytes = await readFile(await (await portable).path());
    assert.ok(restoredBytes.includes(asset.buffer));
    const nativeDownload = page.waitForEvent("download");
    await page.click("#saveFilm");
    const nativeBytes = await readFile(await (await nativeDownload).path());
    const nativeDoc = JSON.parse(nativeBytes);
    assert.equal(nativeDoc.fps, 30);
    assert.equal(nativeDoc.tracks[0][0].studio, "focus");
    assert.equal(nativeDoc.tracks[0][0].spread, 95);
    assert.equal(nativeDoc.tracks[0][0].light_shape, "rectangle");
    assert.equal(nativeDoc.tracks[0][1].spread, undefined);
    assert.equal(nativeDoc.tracks[0][1].light_shape, undefined);
    assert.equal(nativeDoc.tracks[0][1].input, asset.name);
    assert.equal(nativeDoc.tracks[0][1].transition, "wipe");
    assert.equal(nativeDoc.tracks[0][1].clip, 1);
    assert.equal(nativeDoc.tracks[0][0].camera_space, "world");
    await page.setInputFiles("#file", [filmInput(nativeBytes), asset]);
    await page.waitForFunction(() => document.getElementById("frame").value === "000");
    await page.locator("#seek").fill("14");
    await page.waitForFunction(() => document.getElementById("frame").value === "014");
    if (mode === "cpu")
      assert.ok(cutFrame === (await programPixels()), "Film JSON must reproduce the imported wipe");
    await page.click("#studio summary");
    const zipDownload = page.waitForEvent("download");
    await page.click("#saveBundle");
    const zip = await readFile(await (await zipDownload).path());
    assert.equal(zip.readUInt32LE(0), 0x04034b50);
    assert.ok(zip.includes(asset.buffer));
    await page.click("#deleteShot");
    await model("portable.ironshot", restoredBytes);
    await page.waitForFunction(() => document.getElementById("frame").value === "014");
    if (mode === "cpu")
      assert.ok(cutFrame === (await programPixels()), "Portable film must restore the entire edit");
    await page.click("#strip button:last-child");
    await page.click("#loadShot");
    assert.equal(await page.inputValue("#clip"), "1");
    assert.equal(await page.inputValue("#light"), "catalog");
    assert.equal(await page.getAttribute("#seek", "max"), "15");
    console.log("Native film", mode, nativeBytes.length, "JSON bytes", zip.length, "ZIP bytes");
    if (mode === "cpu") {
      // Same geometry and time. Only the selected material variant changes.
      const model = JSON.parse(animationFixture(false));
      model.extensionsUsed = ["KHR_materials_variants"];
      model.extensions = {
        KHR_materials_variants: { variants: [{ name: "Red" }, { name: "Blue" }] },
      };
      model.materials = [
        [1, 0, 0],
        [0, 0, 1],
      ].map((color) => ({
        emissiveFactor: color,
        doubleSided: true,
        pbrMetallicRoughness: { baseColorFactor: [...color, 1], metallicFactor: 0 },
      }));
      model.meshes[0].primitives[0].extensions = {
        KHR_materials_variants: {
          mappings: [
            { material: 0, variants: [0] },
            { material: 1, variants: [1] },
          ],
        },
      };
      const variantFilm = {
        tracks: [
          [0, 1].map((index) => ({
            input: "paint.gltf",
            gltf_variant: index,
            start: index * 2,
            end: index * 2 + 2,
            clip: 0,
            keys: [
              [0, 0],
              [2, 0],
            ],
            zoom: [1.5, 1.5],
          })),
        ],
      };
      await page.setInputFiles("#filmFiles", [
        filmInput(Buffer.from(JSON.stringify(variantFilm))),
        {
          name: "paint.gltf",
          mimeType: "model/gltf+json",
          buffer: Buffer.from(JSON.stringify(model)),
        },
      ]);
      await page.waitForFunction(() => document.getElementById("total").textContent === " / 003");
      const dominant = async (frame) => {
        await page.locator("#seek").fill(String(frame));
        await page.waitForFunction(
          (f) => Number(document.getElementById("frame").value) === f,
          frame,
        );
        return page.evaluate(async () => {
          await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
          const canvas = document.getElementById("program");
          const data = canvas.getContext("2d").getImageData(0, 0, canvas.width, canvas.height).data;
          let balance = 0;
          for (let i = 0; i < data.length; i += 16) {
            const delta = data[i] - data[i + 2];
            if (Math.abs(delta) > 60) balance += Math.sign(delta);
          }
          return balance;
        });
      };
      assert.ok((await dominant(0)) > 50, "First shot uses the red variant");
      assert.ok((await dominant(2)) < -50, "Second shot uses the blue variant");
      await page.click("#studio summary");
      if (await page.isHidden("#filmIO")) await page.click("#filmToggle");
      const saveVariants = page.waitForEvent("download");
      await page.click("#saveFilm");
      const exported = JSON.parse(await readFile(await (await saveVariants).path()));
      assert.deepEqual(
        exported.tracks[0].map((shot) => shot.gltf_variant),
        [0, 1],
      );
      console.log("Variant colors and native indices restored");
    }
    // A gap, a fully covered interval, then only a fading transparent layer.
    const stack = {
      tracks: [
        [{ start: 2, end: 6 }],
        [
          {
            start: 4,
            end: 8,
            demo: "planetary",
            opacity: 0.6,
            transparent: true,
            fade_in: 2,
            fade_out: 2,
          },
        ],
      ],
    };
    await page.setInputFiles("#filmFiles", [filmInput(Buffer.from(JSON.stringify(stack)))]);
    await page.waitForFunction(() => document.getElementById("total").textContent === " / 007");
    const stackFrame = async (frame) => {
      await page.locator("#seek").fill(String(frame));
      await page.waitForFunction(
        (f) => Number(document.getElementById("frame").value) === f,
        frame,
      );
      return page.evaluate(async () => {
        await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
        const canvas = document.getElementById("program");
        const rgba = canvas.getContext("2d").getImageData(0, 0, canvas.width, canvas.height).data;
        let min = 255,
          max = 0;
        for (let i = 3; i < rgba.length; i += 4) {
          min = Math.min(min, rgba[i]);
          max = Math.max(max, rgba[i]);
        }
        return [min, max];
      });
    };
    assert.deepEqual(await stackFrame(0), [0, 0]);
    assert.deepEqual(await stackFrame(5), [255, 255]);
    assert.deepEqual(await stackFrame(6), [0, 153]);
    const tail = await stackFrame(7);
    assert.ok(tail[0] === 0 && Math.abs(tail[1] - 76.5) <= 0.5);
    await page.click("#strip button:last-child");
    assert.equal(await page.inputValue("#opacity"), "60");
    assert.equal(await page.inputValue("#gap"), "4");
    assert.ok(await page.isChecked("#transparent"));
    await setField("#opacity", 40);
    assert.deepEqual(await stackFrame(6), [0, 102]);
    await page.click("#trackDown");
    assert.equal(await page.textContent("#trackNumber"), "V1");
    await page.click("#trackUp");
    assert.equal(await page.textContent("#trackNumber"), "V2");
    await page.click("#overlayShot");
    assert.equal(await page.locator("#strip button").count(), 3);
    await page.click("#undoShot");
    assert.equal(await page.locator("#strip button").count(), 2);
    await stackFrame(6);
    const beforeLayers = mode === "cpu" ? await programPixels() : null;
    await page.click("#studio summary");
    await page.selectOption("#format", "png");
    await page.selectOption("#resolution", "0");
    const layersEvent = page.waitForEvent("download");
    await page.click("#saveProject");
    const layerBytes = await readFile(await (await layersEvent).path());
    await page.click("#deleteShot");
    await model("layers.ironshot", layerBytes);
    // Observe the restored seek without issuing another seek.
    await page.waitForFunction(() => {
      const canvas = document.getElementById("program");
      return document.querySelectorAll("#strip button").length === 2 &&
        document.getElementById("frame").value === "006" &&
        document.getElementById("opacity").value === "40" &&
        canvas.width > 1;
    });
    if (mode === "cpu")
      assert.ok(beforeLayers === (await programPixels()), "Layered project restores all pixels");
    const pngEvent = page.waitForEvent("download");
    await page.click("#export");
    const pngBytes = await readFile(await (await pngEvent).path());
    const pngAlpha = await page.evaluate(async (bytes) => {
      const bitmap = await createImageBitmap(
        new Blob([Uint8Array.from(atob(bytes), (c) => c.charCodeAt(0))], { type: "image/png" }),
      );
      const ctx = new OffscreenCanvas(bitmap.width, bitmap.height).getContext("2d");
      ctx.drawImage(bitmap, 0, 0);
      const rgba = ctx.getImageData(0, 0, bitmap.width, bitmap.height).data;
      let max = 0;
      for (let i = 3; i < rgba.length; i += 4) max = Math.max(max, rgba[i]);
      bitmap.close();
      return [rgba[3], max];
    }, pngBytes.toString("base64"));
    assert.deepEqual(pngAlpha, [0, 102]);
    await page.click("#studio summary");
    await page.selectOption("#format", "webm");
    await page.selectOption("#frameStep", "1");
    await page.selectOption("#movieSize", "320");
    const stackMovie = page.waitForEvent("download", { timeout: 90000 });
    await page.click("#export");
    const movieBytes = await readFile(await (await stackMovie).path());
    const layered = await decodeMovie(movieBytes, 5.1 / 24);
    assert.ok(Math.abs(layered.duration - 8 / 24) < 0.001);
    assert.equal(layered.lit[0], 0, "A gap in a video must be black");
    assert.ok(
      layered.lit[1] > 20 && layered.changed > 50,
      "The layered frame is visible in the movie",
    );
    await page.setViewportSize({ width: 390, height: 844 });
    assert.equal(await page.evaluate(() => document.body.scrollWidth), 390);
    console.log("Picture layers", mode, layerBytes.length, "bytes, transparent PNG alpha verified");
    assert.deepEqual(errors, []);
    await page.close();
  }
} finally {
  await browser.close();
}
