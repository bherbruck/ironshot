// Generate local still/video fixtures in the viewer itself. Playback and
// exported colors are checked using independent browser media decoders.
import { chromium } from "playwright-core";
import assert from "node:assert/strict";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { readFile } from "node:fs/promises";
import { existsSync } from "node:fs";

// One uncompressed FLOAT scanline. Distinct channels let us verify group
// selection, associated alpha and values above display white independently.
function floatExr(values) {
  const u32 = (n) => {
    const b = Buffer.alloc(4);
    b.writeUInt32LE(n);
    return b;
  };
  const f32 = (n) => {
    const b = Buffer.alloc(4);
    b.writeFloatLE(n);
    return b;
  };
  const text = (s) => Buffer.from(s + "\0");
  const attr = (name, type, bytes) =>
    Buffer.concat([text(name), text(type), u32(bytes.length), bytes]);
  const names = Object.keys(values).sort();
  const channels = Buffer.concat([
    ...names.flatMap((name) => [text(name), u32(2), u32(0), u32(1), u32(1)]),
    Buffer.alloc(1),
  ]);
  const header = Buffer.concat([
    u32(20000630),
    u32(2),
    attr("channels", "chlist", channels),
    attr("compression", "compression", Buffer.alloc(1)),
    attr("dataWindow", "box2i", Buffer.alloc(16)),
    attr("displayWindow", "box2i", Buffer.alloc(16)),
    attr("lineOrder", "lineOrder", Buffer.alloc(1)),
    attr("pixelAspectRatio", "float", f32(1)),
    attr("screenWindowCenter", "v2f", Buffer.alloc(8)),
    attr("screenWindowWidth", "float", f32(1)),
    Buffer.alloc(1),
  ]);
  return Buffer.concat([
    header,
    u32(header.length + 8),
    u32(0),
    u32(0),
    u32(names.length * 4),
    ...names.map((name) => f32(values[name])),
  ]);
}

const input = process.argv[2] ?? "target/viewer/index.html";
const source = /^https?:/.test(input) ? new URL(input).href : pathToFileURL(resolve(input)).href;
const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM,
  headless: true,
  args: ["--disable-gpu"],
});
try {
  const page = await browser.newPage({ viewport: { width: 1140, height: 760 } });
  page.setDefaultTimeout(12000);
  const errors = [];
  page.on("pageerror", (e) => {
    console.error(e);
    errors.push(e.message);
  });
  page.on("console", (event) => {
    if (event.type() === "error") errors.push(event.text());
  });
  await page.addInitScript(() => Object.defineProperty(navigator, "gpu", { value: undefined }));
  await page.goto(source);
  await page.waitForSelector("body[data-ready=true]");
  const { movie, still, jpeg } = await page.evaluate(async () => {
    const canvas = document.createElement("canvas");
    canvas.width = 160;
    canvas.height = 80;
    const ctx = canvas.getContext("2d");
    const encoder = new WebMovie(160, 80, 4);
    for (const [i, color] of ["#ff0000", "#00ff00", "#0000ff", "#ffff00"].entries()) {
      ctx.fillStyle = color;
      ctx.fillRect(0, 0, 160, 80);
      encoder.push(canvas, i);
    }
    const movie = Array.from(new Uint8Array(await (await encoder.finish(4)).arrayBuffer()));
    encoder.free();
    ctx.fillStyle = "#0000ff";
    ctx.fillRect(0, 0, 160, 80);
    const still = canvas.toDataURL().split(",")[1];
    ctx.fillStyle = "#00ff00";
    ctx.fillRect(0, 0, 160, 80);
    return { movie, still, jpeg: canvas.toDataURL("image/jpeg").split(",")[1] };
  });
  const video = { name: "sample.webm", mimeType: "video/webm", buffer: Buffer.from(movie) };
  const image = {
    name: "overlay.png",
    mimeType: "image/png",
    buffer: Buffer.from(still, "base64"),
  };
  const film = (spec) => ({
    name: "film.json",
    mimeType: "application/json",
    buffer: Buffer.from(JSON.stringify(spec)),
  });
  const upload = (spec, assets) => page.setInputFiles("#filmFiles", [film(spec), ...assets]);
  const set = async (id, value) => {
    await page.locator(id).fill(String(value));
    await page.locator(id).press("Enter");
  };
  const download = async (id) => {
    const event = page.waitForEvent("download", { timeout: 30000 });
    await page.click(id);
    return readFile(await (await event).path());
  };
  const seek = async (frame) => {
    await page.locator("#seek").fill(String(frame));
    await page.waitForFunction((n) => Number(document.getElementById("frame").value) === n, frame);
  };
  const color = async (r, g, b, a, x = 0.5, y = 0.5) => {
    try {
      await page.waitForFunction(
        ({ r, g, b, a, x, y }) => {
          const c = document.getElementById("program");
          if (c.width <= 1) return false;
          const values = c.getContext("2d").getImageData(c.width * x, c.height * y, 1, 1).data;
          // Browser VP8 encoders may map chroma through the limited video range.
          return [r, g, b, a].every((v, i) => Math.abs(values[i] - v) < (i === 3 ? 2 : 17));
        },
        { r, g, b, a, x, y },
        { timeout: 5000 },
      );
    } catch (error) {
      const info = await page.evaluate(
        ({ x, y }) => {
          const c = document.getElementById("program");
          return {
            color: [...c.getContext("2d").getImageData(c.width * x, c.height * y, 1, 1).data],
            notice: document.getElementById("notice").textContent,
            frame: document.getElementById("frame").value,
          };
        },
        { x, y },
      );
      throw Error(JSON.stringify({ expected: [r, g, b, a], info }), { cause: error });
    }
  };
  const doc = { fps: 4, tracks: [[{ plate: video.name, start: 0, end: 4, fit: "stretch" }]] };
  await upload(doc, [video]);
  await page.waitForSelector("#plateFit");
  await color(255, 0, 0, 255);
  await seek(2);
  await color(0, 0, 255, 255);
  await seek(1);
  await color(0, 255, 0, 255);
  await seek(3);
  await color(255, 255, 0, 255);
  await page.click("#play");
  await page.waitForFunction(() => document.getElementById("frame").value !== "003");
  await page.click("#play");
  await seek(0);
  await set("#plateOffset", 0.25);
  await color(0, 255, 0, 255);
  assert.equal(await page.inputValue("#shotOut"), "2");
  await page.selectOption("#rate", "-1");
  await color(255, 255, 0, 255);
  await set("#plateScale", 50);
  const bounds = await page.locator("#program").boundingBox();
  await page.mouse.move(bounds.x + bounds.width * 0.5, bounds.y + bounds.height * 0.5);
  await page.mouse.down();
  await page.mouse.move(bounds.x + bounds.width * 0.25, bounds.y + bounds.height * 0.25);
  await page.waitForSelector("#plateBounds");
  await page.mouse.up();
  assert.ok(Math.abs((await page.inputValue("#plateX")) - 25) < 1);
  assert.ok(Math.abs((await page.inputValue("#plateY")) - 25) < 1);
  await set("#plateX", 25);
  await set("#plateY", 25);
  await color(255, 255, 0, 255, 0.25, 0.25);
  await color(0, 0, 0, 0, 0.8, 0.8);
  await page.click("#layersToggle");
  const chooser = page.waitForEvent("filechooser");
  await page.click("#overlayPlate");
  await (await chooser).setFiles(image);
  await page.waitForFunction(() => document.querySelectorAll("#strip button").length === 2);
  await page.selectOption("#plateFit", "stretch");
  await set("#opacity", 50);
  await color(188, 188, 188, 255, 0.25, 0.25);
  await color(0, 0, 255, 128, 0.8, 0.8);
  await page.click("#studio summary");
  await page.selectOption("#format", "webm");
  await page.selectOption("#movieSize", "320");
  await page.selectOption("#frameStep", "1");
  const project = await download("#saveProject");
  assert.equal(project.readUInt32LE(8), 4);
  assert.equal(project.readUInt32LE(32), image.buffer.length + video.buffer.length);
  await page.click("#filmToggle");
  const exported = JSON.parse(await download("#saveFilm"));
  assert.equal(exported.tracks.length, 2);
  assert.equal(exported.tracks[0][0].plate, "sample.webm");
  assert.equal(exported.tracks[0][0].offset, 0.25);
  assert.equal(exported.tracks[1][0].opacity, 0.5);
  assert.deepEqual(exported.tracks[0][0].position, [0.25, 0.25]);
  await page.click("#deleteShot");
  await page.setInputFiles("#projectFile", {
    name: "plates.ironshot",
    mimeType: "application/octet-stream",
    buffer: project,
  });
  await page.waitForFunction(() => document.querySelectorAll("#strip button").length === 2);
  await color(188, 188, 188, 255, 0.25, 0.25);
  await seek(2);
  await color(0, 188, 188, 255, 0.25, 0.25);
  await upload(exported, [video, image]);
  await page.waitForFunction(() => document.getElementById("frame").value === "000");
  await color(188, 188, 188, 255, 0.25, 0.25);
  await seek(2);
  await color(0, 188, 188, 255, 0.25, 0.25);
  await page.click("#studio summary");
  await page.selectOption("#format", "png");
  await page.selectOption("#resolution", "0");
  const png = await download("#export");
  assert.equal(png.subarray(1, 4).toString(), "PNG");
  const pixels = await page.evaluate(async (text) => {
    const bitmap = await createImageBitmap(
      new Blob([Uint8Array.from(atob(text), (c) => c.charCodeAt(0))], { type: "image/png" }),
    );
    const ctx = new OffscreenCanvas(100, 100).getContext("2d", { willReadFrequently: true });
    ctx.drawImage(bitmap, 0, 0, 100, 100);
    bitmap.close();
    return [25, 80].map((n) => [...ctx.getImageData(n, n, 1, 1).data]);
  }, png.toString("base64"));
  assert.ok(pixels[0][0] < 15 && pixels[0][1] > 170 && pixels[0][2] > 170 && pixels[0][3] === 255);
  assert.deepEqual(pixels[1], [0, 0, 255, 128]);
  await page.click("#studio summary");
  await page.selectOption("#format", "webm");
  await page.selectOption("#movieSize", "320");
  const bytes = await download("#export");
  const readFrames = (bytes) =>
    page.evaluate(async (text) => {
      const url = URL.createObjectURL(
        new Blob([Uint8Array.from(atob(text), (c) => c.charCodeAt(0))], { type: "video/webm" }),
      );
      const movie = document.createElement("video");
      const canvas = new OffscreenCanvas(80, 40);
      const ctx = canvas.getContext("2d", { willReadFrequently: true });
      const frame = () =>
        new Promise((resolve, reject) => {
          const timer = setTimeout(() => reject(Error("Video decode timed out")), 6000);
          movie.onerror = () => reject(Error(movie.error.message));
          movie.requestVideoFrameCallback(() => {
            clearTimeout(timer);
            ctx.drawImage(movie, 0, 0, 80, 40);
            resolve([...ctx.getImageData(20, 10, 1, 1).data]);
          });
        });
      try {
        const first = frame();
        movie.src = url;
        const start = await first;
        const next = frame();
        movie.currentTime = 0.55;
        return { duration: movie.duration, start, end: await next };
      } finally {
        URL.revokeObjectURL(url);
      }
    }, bytes.toString("base64"));
  const frames = await readFrames(bytes);
  assert.ok(Math.abs(frames.duration - 0.75) < 0.001);
  assert.ok(frames.start.slice(0, 3).every((v) => Math.abs(v - 188) < 15));
  assert.ok(frames.end[0] < 20 && frames.end[1] > 170 && frames.end[2] > 170);
  // A rejected model/plate combination must leave the edit and selection intact.
  await upload({ tracks: [[{ start: 0, end: 2, plate: image.name, orbit: [2, 3] }]] }, [image]);
  await page.waitForFunction(() => document.getElementById("notice").textContent.includes("orbit"));
  assert.equal(await page.locator("#strip button").count(), 2);
  await upload(
    {
      fps: 4,
      tracks: [doc.tracks[0], [{ start: 0, end: 4, transparent: true, zoom: [0.65, 0.65] }]],
    },
    [video],
  );
  await page.waitForFunction(
    () => document.querySelectorAll("#strip button[data-plate]").length === 1,
  );
  await color(255, 0, 0, 255, 0.02, 0.02);
  await page.waitForFunction(() => {
    const canvas = new OffscreenCanvas(40, 40);
    const ctx = canvas.getContext("2d");
    ctx.drawImage(document.getElementById("program"), 0, 0, 40, 40);
    const pixels = ctx.getImageData(0, 0, 40, 40).data;
    return pixels.filter((n, i) => i % 4 === 1 && n > 40).length > 30;
  });
  await seek(1);
  await color(0, 255, 0, 255, 0.02, 0.02);
  const file = page.waitForEvent("filechooser");
  await page.click("#addPlate");
  await (await file).setFiles(image);
  await page.waitForFunction(() => document.querySelectorAll("#strip button").length === 3);
  await color(0, 0, 255, 255);
  const replacement = page.waitForEvent("filechooser");
  await page.click("#replacePlate");
  await (
    await replacement
  ).setFiles({ name: "green.jpg", mimeType: "image/jpeg", buffer: Buffer.from(jpeg, "base64") });
  await color(0, 255, 0, 255);
  await page.click("#undoShot");
  await color(0, 0, 255, 255);
  const hdr = {
    name: "base.hdr",
    mimeType: "image/vnd.radiance",
    buffer: Buffer.concat([
      Buffer.from("#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 1\n"),
      Buffer.from([128, 64, 0, 131]),
    ]),
  };
  const exr = {
    name: "pass.exr",
    mimeType: "image/x-exr",
    buffer: floatExr({
      "View.Combined.R": 0,
      "View.Combined.G": 0,
      "View.Combined.B": 1,
      "View.Combined.A": 0.5,
      "Normal.X": 0.25,
      "Normal.Y": 0.5,
      "Normal.Z": 1,
      "Depth.Z": 8,
    }),
  };
  const high = {
    fps: 4,
    tracks: [
      [{ start: 0, end: 4, plate: hdr.name, plate_exposure: -2, fit: "stretch" }],
      [{ start: 1, end: 3, plate: exr.name, fit: "stretch" }],
    ],
  };
  await upload(high, [hdr, exr]);
  await color(255, 188, 0, 255);
  await seek(1);
  await color(188, 137, 255, 255);
  await seek(3);
  await color(255, 188, 0, 255);
  await seek(2);
  await color(188, 137, 255, 255);
  await page.click("#studio summary");
  await page.selectOption("#format", "webm");
  await page.selectOption("#movieSize", "320");
  await page.selectOption("#frameStep", "1");
  const linearFrames = await readFrames(await download("#export"));
  assert.ok(Math.abs(linearFrames.duration - 1) < 0.001);
  assert.ok(
    linearFrames.start[0] > 230 && linearFrames.start[1] > 155 && linearFrames.start[2] < 30,
  );
  assert.ok(linearFrames.end[0] > 155 && linearFrames.end[1] > 104 && linearFrames.end[2] > 225);
  await page.locator("#strip button[data-plate]").last().click();
  await page.selectOption("#platePass", "Normal");
  await color(137, 188, 255, 255);
  await page.selectOption("#platePass", "Depth.Z");
  await set("#plateExposure", -4);
  await color(188, 188, 188, 255);
  await page.selectOption("#plateGrade", "agx");
  const sample = () =>
    page.evaluate(() => {
      const c = document.getElementById("program");
      return [...c.getContext("2d").getImageData(c.width / 2, c.height / 2, 1, 1).data];
    });
  await page.waitForFunction(() => {
    const c = document.getElementById("program");
    return c.getContext("2d").getImageData(c.width / 2, c.height / 2, 1, 1).data[0] !== 188;
  });
  const graded = await sample();
  await page.click("#studio summary");
  const edit = await download("#saveProject");
  if (!(await page.isVisible("#saveFilm"))) await page.click("#filmToggle");
  const native = JSON.parse(await download("#saveFilm"));
  assert.equal(native.tone_map, "agx");
  assert.equal(native.tracks[1][0].exr_pass, "Depth.Z");
  assert.equal(native.tracks[1][0].plate_exposure, -4);
  await page.click("#deleteShot");
  await page.setInputFiles("#projectFile", {
    name: "high.ironshot",
    mimeType: "application/octet-stream",
    buffer: edit,
  });
  await page.waitForFunction(() => document.getElementById("platePass").value === "Depth.Z");
  await color(...graded);
  assert.deepEqual(await sample(), graded);
  await upload(native, [hdr, exr]);
  await page.waitForFunction(() => document.getElementById("frame").value === "000");
  await seek(1);
  assert.deepEqual(await sample(), graded);
  native.tracks[1][0].exr_pass = "Missing.Layer";
  await upload(native, [hdr, exr]);
  await page.waitForFunction(() =>
    document.getElementById("notice").textContent.includes("Missing.Layer"),
  );
  assert.deepEqual(await sample(), graded);
  await page.locator("#strip button[data-plate]").last().click();
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(await page.evaluate(() => document.body.scrollWidth), 390);
  await page.setViewportSize({ width: 1140, height: 760 });
  await upload(
    {
      rate: [30000, 1001],
      tracks: [
        [{ start: 0, end: 30, plate: video.name, plate_rate: [24000, 1001], fit: "stretch" }],
      ],
    },
    [video],
  );
  await color(255, 0, 0, 255);
  assert.equal(await page.inputValue("#plateFps"), "24000/1001");
  await set("#plateFps", "29.97");
  assert.equal(await page.inputValue("#plateFps"), "30000/1001");
  await page.click("#studio summary");
  if (!(await page.isVisible("#filmFps"))) await page.click("#filmToggle");
  assert.equal(await page.inputValue("#filmFps"), "30000/1001");
  await set("#filmFps", "59.94");
  assert.equal(await page.inputValue("#filmFps"), "60000/1001");
  await set("#filmFps", "30000/1001");
  const exact = JSON.parse(await download("#saveFilm"));
  assert.deepEqual(exact.rate, [30000, 1001]);
  assert.deepEqual(exact.tracks[0][0].plate_rate, [30000, 1001]);
  if (!(await page.isVisible("#format"))) await page.click("#studio summary");
  await page.selectOption("#format", "webm");
  await page.selectOption("#movieSize", "320");
  await page.selectOption("#frameStep", "1");
  const ntsc = await readFrames(await download("#export"));
  assert.ok(Math.abs(ntsc.duration - 1.001) < 0.0001);
  assert.ok(ntsc.start[0] > 215 && ntsc.end[2] > 215);
  if (!(await page.isVisible("#format"))) await page.click("#studio summary");
  await page.selectOption("#format", "gif");
  await page.selectOption("#gifSize", "320");
  const gif = await download("#export");
  assert.equal(gif.subarray(0, 3).toString(), "GIF");
  const v1 = {
    version: 1,
    rate: "30000/1001",
    size: [640, 360],
    media: { blue: { type: "solid", color: "#0000ff" }, movie: video.name },
    markers: { green: { clip: "reverse", offset: 4 } },
    clips: [
      { id: "background", src: "blue", at: 0, in: 0, duration: 20, track: 0 },
      {
        id: "reverse",
        src: "movie",
        at: 2,
        in: 18,
        duration: 9,
        track: 1,
        speed: "-3/2",
        audio: false,
        rect: [0, 0, 320, 360],
        fit: "cover",
      },
    ],
  };
  await upload(v1, [video]);
  await page.waitForSelector("#solidColor");
  await color(0, 0, 255, 255);
  assert.equal(await page.inputValue("#solidColor"), "#0000ff");
  await page.locator("#solidColor").fill("#ff00ff");
  await color(255, 0, 255, 255);
  await page.selectOption("#markers", "6");
  await color(0, 255, 0, 255, 0.25, 0.5);
  await color(255, 0, 255, 255, 0.75, 0.5);
  await page.locator("#strip button").last().click();
  assert.equal(await page.inputValue("#sourceSpeed"), "-3/2");
  await color(0, 0, 255, 255, 0.25, 0.5);
  await set("#sourceFirst", 12);
  await color(0, 255, 0, 255, 0.25, 0.5);
  await page.click("#studio summary");
  await page.selectOption("#format", "png");
  await page.selectOption("#resolution", "0");
  const picture = await download("#export");
  assert.equal(picture.readUInt32BE(16), 640);
  assert.equal(picture.readUInt32BE(20), 360);
  // Some Chromium builds omit H.264. Always test the synthetic VP8 edit above.
  if (
    await page.evaluate(
      () => !!document.createElement("video").canPlayType('video/mp4; codecs="avc1.42E01E"'),
    )
  ) {
    const examples = [
      new URL("../../examples/bloodshot/", import.meta.url),
      pathToFileURL(resolve("examples", "bloodshot") + "/"),
      pathToFileURL(resolve("outputs", "ironshot", "examples", "bloodshot") + "/"),
    ].find((url) => existsSync(new URL("edit.json", url)));
    assert.ok(examples, "Run the Chromium test from the repository with examples/bloodshot.");
    const example = async (name, mimeType) => ({
      name,
      mimeType,
      buffer: await readFile(new URL(name, examples)),
    });
    const assets = await Promise.all([
      example("coupling.mp4", "video/mp4"),
      example("airflow.mp4", "video/mp4"),
      example("openpbr.png", "image/png"),
    ]);
    const edit = JSON.parse((await example("edit.json", "application/json")).buffer);
    await upload(edit, assets);
    await page.waitForFunction(() => document.querySelectorAll("#strip button").length === 4);
    await page.selectOption("#markers", "144");
    await page.waitForFunction(() => Number(document.getElementById("frame").value) === 144);
    assert.equal(await page.inputValue("#filmFps"), "30000/1001");
    assert.equal(await page.locator("#strip [data-live]").count(), 2);
  }
  assert.deepEqual(errors, []);
  console.log(
    "Frame-accurate video, PNG, Radiance HDR, EXR passes and AgX",
    project.length,
    "portable bytes",
    frames,
    linearFrames,
  );
} finally {
  await browser.close();
}
