// Deterministic CPU-only offline preview and real Opus decode.
import { chromium } from "playwright-core";
import assert from "node:assert/strict";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { readFile } from "node:fs/promises";

function fixture() {
  const samples = 48000;
  const data = Buffer.alloc(44 + samples * 2);
  data.write("RIFF", 0);
  data.writeUInt32LE(data.length - 8, 4);
  data.write("WAVEfmt ", 8);
  data.writeUInt32LE(16, 16);
  data.writeUInt16LE(1, 20);
  data.writeUInt16LE(1, 22);
  data.writeUInt32LE(48000, 24);
  data.writeUInt32LE(96000, 28);
  data.writeUInt16LE(2, 32);
  data.writeUInt16LE(16, 34);
  data.write("data", 36);
  data.writeUInt32LE(data.length - 44, 40);
  // The first quarter second is silent. Offset trimming should remove it.
  let seed = 41;
  for (let i = 12000; i < samples; i++) {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    data.writeInt16LE((seed >>> 18) - 8192, 44 + i * 2);
  }
  return { name: "fixture.wav", mimeType: "audio/wav", buffer: data };
}

const input = process.argv[2] ?? "target/viewer/index.html";
const source = /^https?:/.test(input) ? new URL(input).href : pathToFileURL(resolve(input)).href;
const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM,
  headless: true,
  args: ["--disable-gpu"],
});
try {
  const page = await browser.newPage({ viewport: { width: 1180, height: 760 } });
  page.setDefaultTimeout(10000);
  const errors = [];
  page.on("pageerror", (e) => {
    console.error(e);
    errors.push(e.message);
  });
  page.on("console", (event) => {
    if (event.type() === "error") errors.push(event.text());
  });
  await page.addInitScript(() => {
    Object.defineProperty(navigator, "gpu", { value: undefined });
    window.preview = [];
    const start = AudioBufferSourceNode.prototype.start;
    AudioBufferSourceNode.prototype.start = function (...args) {
      const samples = this.buffer.getChannelData(0);
      window.preview.push({
        when: args[0],
        peak: samples.reduce((m, s) => Math.max(m, Math.abs(s)), 0),
      });
      return start.apply(this, args);
    };
  });
  await page.goto(source);
  await page.waitForSelector("body[data-ready=true]");
  const set = async (id, value) => {
    await page.locator(id).fill(String(value));
    await page.locator(id).press("Enter");
  };
  const download = async (id) => {
    const event = page.waitForEvent("download", { timeout: 30000 });
    await page.click(id);
    return readFile(await (await event).path());
  };
  await page.click("#editSequence");
  await page.click("#addShot");
  await set("#shotOut", 23);
  await page.click("#programMode");
  await page.click("#audioToggle");
  await page.setInputFiles("#wavFile", fixture());
  await page.waitForSelector("#soundClip");
  await set("#soundOffset", 0.25);
  await set("#soundStart", 6);
  await set("#soundEnd", 18);
  await set("#soundGain", -6);
  await set("#soundFadeIn", 1);
  await set("#soundFadeOut", 1);
  const wave = await page.locator("#soundWave").boundingBox();
  const point = (frame) => wave.x + (wave.width * (frame + 0.5)) / 24;
  await page.mouse.move(point(10), wave.y + wave.height / 2);
  await page.mouse.down();
  await page.mouse.move(point(13), wave.y + wave.height / 2, { steps: 4 });
  await page.mouse.up();
  assert.equal(await page.inputValue("#soundStart"), "9");
  assert.equal(await page.inputValue("#soundEnd"), "21");
  await page.click("#soundUndo");
  assert.equal(await page.inputValue("#soundStart"), "6");
  await page.click("#soundCopy");
  assert.equal(await page.inputValue("#soundRow"), "1");
  await page.click("#soundRemove");
  await page.click("#soundUndo");
  assert.equal(await page.locator("#soundClip option").count(), 2);
  await page.locator("#seek").fill("0");
  await page.waitForFunction(() => document.getElementById("frame").value === "000");
  await page.click("#play");
  await page.waitForFunction(
    () => window.preview.length >= 4 && Number(document.getElementById("frame").value) >= 1,
  );
  await page.click("#play");
  const preview = await page.evaluate(() => window.preview);
  assert.equal(preview[0].peak, 0);
  assert.ok(preview[1].peak > 0.1 && preview[1].peak < 0.19);
  assert.ok(Math.abs(preview[2].when - preview[1].when - 0.25) < 1e-5);
  await page.locator("#seek").fill("8");
  await page.waitForFunction(() => document.getElementById("frame").value === "008");
  await page.click("#soundAutomate");
  await set("#keyGain", -3);
  await set("#keyBalance", -0.1);
  await page.click("#gainKeyAdd");
  assert.equal(await page.locator("#soundJump option").count(), 2);
  await page.click("#gainKeyRemove");
  await page.click("#soundUndo");
  assert.equal(await page.inputValue("#keyGain"), "-3");
  await page.click("#soundAutomate");
  await page.click("#studio summary");
  await page.selectOption("#format", "webm");
  await page.selectOption("#frameStep", "1");
  await page.selectOption("#movieSize", "320");
  const portable = await download("#saveProject");
  assert.equal(portable.readUInt32LE(8), 3);
  assert.equal(portable.readUInt32LE(28), fixture().buffer.length);
  await page.click("#filmToggle");
  const native = await download("#saveFilm");
  const doc = JSON.parse(native);
  assert.equal(doc.sound.length, 2);
  assert.deepEqual(doc.sound[1][0].gain_keys, [[2, -3]]);
  assert.deepEqual(doc.sound[1][0].pan_keys, [[2, -0.1]]);
  assert.deepEqual(doc.sound[0][0], {
    input: "fixture.wav",
    start: 6,
    end: 18,
    offset: 0.25,
    gain_db: -6,
    fade_in: 1,
    fade_out: 1,
  });
  await page.click("#studio summary");
  const bundle = await download("#saveBundle");
  assert.ok(bundle.includes(fixture().buffer));
  assert.equal(bundle.indexOf(fixture().buffer), bundle.lastIndexOf(fixture().buffer));
  await page.setInputFiles("#filmFiles", [
    { name: "film.json", mimeType: "application/json", buffer: native },
    fixture(),
  ]);
  await page.waitForFunction(() => document.getElementById("frame").value === "000");
  assert.equal(await page.inputValue("#soundStart"), "6");
  await page.click("#soundRemove");
  await page.setInputFiles("#projectFile", {
    name: "av.ironshot",
    mimeType: "application/octet-stream",
    buffer: portable,
  });
  await page.waitForFunction(() => document.getElementById("frame").value === "008");
  assert.equal(await page.locator("#soundClip option").count(), 2);
  assert.equal(await page.inputValue("#soundGain"), "-6");
  const canceled = [];
  const onCancel = () => canceled.push(true);
  page.on("download", onCancel);
  await page.click("#export");
  await page.waitForSelector("body[data-exporting]");
  await page.keyboard.press("Escape");
  await page.waitForSelector("body[data-exporting]", { state: "detached" });
  await page.waitForTimeout(150);
  page.off("download", onCancel);
  assert.deepEqual(canceled, []);
  const movie = await download("#export");
  assert.ok(movie.includes("A_OPUS") && movie.includes("OpusHead"));
  const decoded = await page.evaluate(async (base64) => {
    const bytes = Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
    const video = document.createElement("video");
    const url = URL.createObjectURL(new Blob([bytes], { type: "video/webm" }));
    try {
      await new Promise((resolve, reject) => {
        const timer = setTimeout(() => reject(Error("Video decode timed out")), 10000);
        video.onerror = () => reject(Error(video.error.message));
        video.onloadeddata = () => {
          video.currentTime = 0.52;
        };
        video.onseeked = () => {
          clearTimeout(timer);
          resolve();
        };
        video.src = url;
      });
    } finally {
      URL.revokeObjectURL(url);
    }
    const audio = new OfflineAudioContext(2, 48000, 48000);
    const buffer = await audio.decodeAudioData(bytes.buffer);
    const pcm = buffer.getChannelData(0);
    const mean = (start, end) =>
      pcm.slice(start, end).reduce((sum, v) => sum + Math.abs(v), 0) / (end - start);
    return {
      videoDuration: video.duration,
      width: video.videoWidth,
      channels: buffer.numberOfChannels,
      length: buffer.length,
      before: mean(0, 9500),
      during: mean(15200, 30000),
      after: mean(39600, 46000),
    };
  }, movie.toString("base64"));
  console.log("Decoded", movie.length, "WebM bytes", decoded);
  assert.equal(decoded.channels, 2);
  assert.equal(decoded.width, 320);
  assert.ok(Math.abs(decoded.videoDuration - 1) < 0.001);
  assert.ok(Math.abs(decoded.length - 48000) <= 2);
  // Lossy Opus can have residual energy immediately after a fade.
  assert.ok(decoded.before < 0.001 && decoded.during > 0.025 && decoded.after < 0.001);
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(await page.evaluate(() => document.body.scrollWidth), 390);
  assert.deepEqual(errors, []);
} finally {
  await browser.close();
}
