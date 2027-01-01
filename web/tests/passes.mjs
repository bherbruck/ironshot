// node web/tests/passes.mjs path/to/viewer/index.html
// Use --unit to check job sequencing and cleanup without a GPU or Playwright.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import vm from "node:vm";

const source = await readFile(new URL("../passes.js", import.meta.url), "utf8");
const lightPassFile = vm.runInNewContext(source + "\nlightPassFile", { Blob });
for (const mode of ["success", "cancel", "error", "short"]) {
  let alive = true, freed = 0, row = 0;
  const progress = [];
  const result = lightPassFile({
    async next_band() {
      if (mode === "error") throw Error("device lost");
      if (mode === "cancel") alive = false;
      if (mode !== "short") row += 2;
      return Uint8Array.of(row);
    },
    rows_written: () => row,
    free: () => freed++,
  }, 4, () => alive, (count) => progress.push(count));
  if (mode === "success") {
    const blob = await result;
    assert.equal(blob.type, "image/x-exr");
    assert.deepEqual([...new Uint8Array(await blob.arrayBuffer())], [2, 4]);
    assert.deepEqual(progress, [0, 2, 4]);
  } else if (mode === "cancel") {
    assert.equal(await result, undefined);
    assert.deepEqual(progress, [0]);
  } else {
    await assert.rejects(result, mode === "error" ? /device lost/ : /Incomplete lighting band/);
  }
  assert.equal(freed, 1);
}
console.log("Lighting export sequencing, cancellation and failure cleanup passed.");

// Read the actual downloaded scanline file without relying on renderer code.
function inspect(file, transparent) {
  assert.equal(file.readUInt32LE(0), 20000630);
  assert.equal(file.readUInt32LE(4), 2);
  let p = 8;
  const text = () => {
    const start = p;
    p = file.indexOf(0, start) + 1;
    assert.ok(p > start);
    return file.toString("ascii", start, p - 1);
  };
  const channels = new Map();
  let width, height;
  for (let name; (name = text());) {
    const type = text();
    const end = p + 4 + file.readUInt32LE(p);
    p += 4;
    if (type === "chlist") {
      for (let channel; (channel = text());) {
        assert.equal(file.readUInt32LE(p), 2);
        channels.set(channel, channels.size);
        p += 16;
      }
    }
    if (name === "dataWindow") {
      width = file.readUInt32LE(p + 8) + 1;
      height = file.readUInt32LE(p + 12) + 1;
    }
    if (name === "compression") assert.equal(file[p], 0);
    p = end;
  }
  assert.equal(width, 320);
  assert.ok(height > 144);
  assert.equal(channels.size, 34);
  const passes = [
    "DiffDir", "DiffInd", "GlossDir", "GlossInd", "TransDir",
    "TransInd", "VolumeDir", "VolumeInd", "Emit", "Env",
  ];
  const alpha = channels.get("ViewLayer.Combined.A");
  const rgb = [..."RGB"].map((c) =>
    ["Combined", ...passes].map((layer) => channels.get(`ViewLayer.${layer}.${c}`))
  );
  assert.ok([alpha, ...rgb.flat()].every(Number.isInteger));
  let error = 0, peak = 0, clear = 0, fractional = 0;
  for (let y = 0; y < height; y++) {
    const line = Number(file.readBigUInt64LE(p + 8 * y));
    assert.equal(file.readUInt32LE(line), y);
    assert.equal(file.readUInt32LE(line + 4), 136 * width);
    for (let x = 0; x < width; x++) {
      const read = (channel) => file.readFloatLE(line + 8 + 4 * (channel * width + x));
      const a = read(alpha);
      assert.ok(a >= 0 && a <= 1);
      if (!transparent) assert.equal(a, 1);
      if (a === 0) clear++;
      if (a > 0 && a < 1) fractional++;
      for (const indices of rgb) {
        const beauty = read(indices[0]);
        if (a === 0) assert.equal(beauty, 0);
        let sum = 0;
        for (let i = 1; i < indices.length; i++) sum += read(indices[i]);
        error = Math.max(error, Math.abs(sum - beauty) / Math.max(1, beauty));
        peak = Math.max(peak, beauty);
      }
    }
  }
  assert.ok(peak > 0 && Number.isFinite(peak));
  assert.ok(error < 0.0001, `pass sum error ${error}`);
  if (transparent) assert.ok(clear > 0 && fractional > 0);
  console.log({ transparent, width, height, peak, clear, fractional, error });
}

if (process.argv[2] !== "--unit") {
  const { chromium } = await import("playwright-core");
  const path = process.argv[2] ?? "target/viewer/index.html";
  const url = /^https?:/.test(path) ? path : pathToFileURL(resolve(path)).href;
  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM, headless: true });
  try {
    const page = await browser.newPage({ viewport: { width: 980, height: 690 } });
    const errors = [], downloads = [];
    page.on("pageerror", (error) => errors.push(error));
    page.on("download", (d) => downloads.push(d.suggestedFilename()));
    await page.goto(url);
    await page.waitForSelector("body[data-ready=true]");
    assert.equal(await page.getAttribute("body", "data-backend"), "gpu");
    await page.click("#studio summary");
    await page.selectOption("#quality", "0");
    assert.ok(await page.isHidden("#lightOptions"));
    await page.selectOption("#quality", "32");
    await page.selectOption("#passSize", "320");
    await page.evaluate(() => {
      document.getElementById("exportPasses").click();
      if (!document.body.hasAttribute("data-exporting")) throw Error("No job started");
      document.getElementById("export").click();
    });
    await page.waitForSelector("#export:not(.busy)");
    for (const alpha of [false, true]) {
      await page.setChecked("#passAlpha", alpha);
      const pending = page.waitForEvent("download", { timeout: 90000 });
      await page.click("#exportPasses");
      const file = await pending;
      assert.ok(file.suggestedFilename().endsWith(".exr"));
      inspect(await readFile(await file.path()), alpha);
      await page.waitForSelector("#exportPasses:enabled");
      assert.equal(await page.getAttribute("body", "data-backend"), "gpu");
    }
    assert.equal(downloads.length, 2);
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
  }
}
