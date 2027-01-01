// node web/tests/denoise.mjs target/viewer/index.html
// Set CHROMIUM to a WebGPU-capable executable. CPU_ONLY=1 tests fallback alone.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { chromium } from "playwright-core";

const path = process.argv[2] ?? "target/viewer/index.html";
const viewer = /^https?:/.test(path) ? path : pathToFileURL(resolve(path)).href;
const cpuOnly = process.env.CPU_ONLY === "1";
const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM,
  headless: true,
  args: cpuOnly ? ["--disable-gpu"] : [],
});
const timeout = 90000;

// Measure high-frequency variation inside the target, away from silhouettes
// and the diagonal seam between triangles. Preserve both exposure and alpha.
async function compare(page, raw, filtered) {
  return page.evaluate(async ([a, b]) => {
    const decode = async (base64) => {
      const bytes = Uint8Array.from(atob(base64), (char) => char.charCodeAt(0));
      const image = await createImageBitmap(new Blob([bytes], { type: "image/png" }));
      const { width, height } = image;
      const context = new OffscreenCanvas(width, height).getContext("2d");
      context.drawImage(image, 0, 0);
      image.close();
      return context.getImageData(0, 0, width, height);
    };
    const [left, right] = await Promise.all([decode(a), decode(b)]);
    const { width, height } = left;
    if (width !== right.width || height !== right.height) throw Error("Canvas changed size");
    let peak = 0, count = 0, delta = 0, rawNoise = 0, cleanNoise = 0, bias = 0;
    for (let y = 0; y < height; y++) {
      for (let x = 0; x < width; x++) {
        const i = 4 * (y * width + x);
        if (left.data[i + 3] !== right.data[i + 3]) throw Error("Denoise changed coverage");
        const inside = Math.abs(x - width / 2) < height * 0.1 &&
          Math.abs(y - height / 2) < height * 0.1;
        for (let k = i; k < i + 3; k++) {
          const change = right.data[k] - left.data[k];
          peak = Math.max(peak, Math.abs(change));
          if (!inside) continue;
          count++;
          delta += Math.abs(change);
          bias += change;
          rawNoise += Math.abs(left.data[k] - left.data[k + 4]);
          cleanNoise += Math.abs(right.data[k] - right.data[k + 4]);
        }
      }
    }
    return { width, height, peak, mae: delta / count, bias: bias / count,
      rawNoise: rawNoise / count, cleanNoise: cleanNoise / count };
  }, [raw.toString("base64"), filtered.toString("base64")]);
}

try {
  const page = await browser.newPage({
    viewport: { width: 960, height: 680 },
    deviceScaleFactor: 0.4,
  });
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("console", (message) => {
    if (message.type() === "error") errors.push(message.text());
  });
  if (cpuOnly) {
    await page.addInitScript(() => Object.defineProperty(navigator, "gpu", { value: undefined }));
  }
  const studio = async () => {
    if (!(await page.locator("#studio").evaluate((element) => element.open)))
      await page.click("#studio summary");
    if (await page.isVisible("#tune") && !(await page.isVisible("#denoise"))) await page.click("#tune");
  };
  const download = async (selector, extension) => {
    const pending = page.waitForEvent("download", { timeout });
    await page.click(selector);
    const file = await pending;
    assert.ok(file.suggestedFilename().endsWith(extension));
    return readFile(await file.path());
  };
  const finished = "Path traced · 32 spp";
  const converged = () =>
    page.waitForFunction((label) => {
      const progress = document.querySelector("#progress");
      return !progress.hidden && progress.value === label;
    }, finished, { timeout });
  const frame = async () => {
    assert.equal(await page.getAttribute("body", "data-backend"), "gpu");
    assert.ok(await page.isVisible("#progress"));
    assert.equal(await page.textContent("#progress"), finished);
    return download("#export", ".png");
  };
  await page.goto(viewer);
  await page.waitForSelector("body[data-ready=true]");
  assert.equal(await page.getAttribute("body", "data-backend"), cpuOnly ? "cpu" : "gpu");
  assert.equal(await page.isChecked("#denoise"), false);

  if (!cpuOnly) {
    // A smooth patch under a finite light exposes Monte Carlo noise without
    // relying on any bundled models, remote fixtures or synthetic renderer.
    await page.setInputFiles("#file", {
      name: "target.obj", mimeType: "text/plain",
      buffer: Buffer.from("v -1 -1 0\nv 1 -1 0\nv 1 1 0\nv -1 1 0\nf 1 2 3\nf 1 3 4\n"),
    });
    await page.waitForFunction(() => document.querySelector("#scene").value === "local");
    await studio();
    await page.selectOption("#quality", "0");
    assert.ok(await page.isDisabled("#denoise"));
    await page.selectOption("#finish", "plastic");
    await page.selectOption("#light", "softbox");

    // Observe actual sample reports, even if Chromium paints several before
    // Playwright can poll. Toggle on the same samples on fast and slow GPUs.
    await page.evaluate(() => {
      const progress = document.querySelector("#progress");
      const checkbox = document.querySelector("#denoise");
      const counts = [], toggles = [];
      globalThis.traceReports = { counts, toggles };
      const observer = new MutationObserver(() => {
        if (progress.hidden) return;
        const count = Number(progress.value.match(/\d+/)?.[0]);
        if (!count || counts.at(-1) === count) return;
        counts.push(count);
        if ((count === 4 && !toggles.length) || (count === 13 && toggles.length === 1)) {
          checkbox.click();
          toggles.push(checkbox.checked);
        }
        if (count === 32) observer.disconnect();
      });
      observer.observe(progress, { childList: true, subtree: true, characterData: true });
    });
    await page.selectOption("#quality", "32");
    await converged();
    const reports = await page.evaluate(() => globalThis.traceReports);
    assert.deepEqual(reports.toggles, [true, false]);
    assert.deepEqual(reports.counts, Array.from({ length: 32 }, (_, i) => i + 1));
    const raw = await frame();
    await studio();
    await page.check("#denoise");
    const filtered = await frame();
    const impact = await compare(page, raw, filtered);
    assert.ok(impact.mae > 0.15, JSON.stringify(impact));
    assert.ok(impact.cleanNoise < impact.rawNoise * 0.95, JSON.stringify(impact));
    assert.ok(Math.abs(impact.bias) < 4, JSON.stringify(impact));
    await studio();
    const portable = await download("#saveProject", ".ironshot");
    await page.uncheck("#denoise");
    const restored = await compare(page, raw, await frame());
    assert.equal(restored.peak, 0, "Turning denoise off must recover the original pixels");

    // An independently accumulated, fully filtered run must yield the same
    // raw pixels after disabling the display filter. No feedback into sums.
    await page.setInputFiles("#projectFile", {
      name: "test.ironshot", mimeType: "application/octet-stream", buffer: portable,
    });
    await page.waitForFunction(() => document.querySelector("#denoise").checked);
    await converged();
    const repeat = await compare(page, filtered, await frame());
    assert.equal(repeat.peak, 0, "Restored denoised PNG changed");
    await studio();
    await page.uncheck("#denoise");
    const unchanged = await compare(page, raw, await frame());
    assert.equal(unchanged.peak, 0, "Denoising modified progressive accumulation");
    console.log("WebGPU denoise, sample continuity and PNG restoration", impact);
    await page.selectOption("#backend", "cpu");
  }

  // A CPU-only client can open and resave a GPU project without silently
  // discarding the setting or attempting the unsupported computation.
  assert.ok(await page.isDisabled("#denoise"));
  const film = { fps: 60, tracks: [[{ start: 0, end: 120, demo: "celadon", denoise: true }]] };
  await page.setInputFiles("#filmFiles", {
    name: "test.json", mimeType: "application/json", buffer: Buffer.from(JSON.stringify(film)),
  });
  await page.waitForFunction(() => document.querySelector("#denoise").checked);
  assert.ok(await page.isDisabled("#denoise"));
  assert.equal(await page.getAttribute("body", "data-backend"), "cpu");
  await studio();
  if (!(await page.isVisible("#saveFilm"))) await page.click("#filmToggle");
  const roundTrip = JSON.parse(await download("#saveFilm", ".json"));
  assert.equal(roundTrip.tracks[0][0].denoise, true);
  assert.equal(roundTrip.tracks[0][0].demo, "celadon");
  assert.equal(roundTrip.tracks[0][0].end, 120);
  const sample = new URL(viewer);
  sample.hash = "celadon";
  await page.goto("about:blank");
  await page.goto(sample.href);
  await page.waitForSelector("body[data-ready=true]");
  assert.equal(await page.inputValue("#scene"), "celadon");
  assert.equal(await page.inputValue("#seek"), "57");
  assert.equal(await page.getAttribute("#seek", "max"), "119");
  assert.equal(await page.inputValue("#bounces"), "5");
  assert.ok(await page.isChecked("#denoise"));
  if (!cpuOnly) await converged();
  assert.deepEqual(errors, []);
  console.log("CPU fallback and native denoise project round-trip passed.");
} finally {
  await browser.close();
}
