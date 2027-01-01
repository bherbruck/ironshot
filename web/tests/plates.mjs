// Generate local still/video fixtures in the viewer itself. Playback and
// exported colors are checked using independent browser media decoders.
import { chromium } from "playwright-core";
import assert from "node:assert/strict";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { readFile } from "node:fs/promises";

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
  const frames = await page.evaluate(async (text) => {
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
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(await page.evaluate(() => document.body.scrollWidth), 390);
  assert.deepEqual(errors, []);
  console.log(
    "Frame-accurate WebM plate and PNG overlay",
    project.length,
    "portable bytes",
    frames,
  );
} finally {
  await browser.close();
}
