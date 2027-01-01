// Run with a local standalone viewer or a deployed Pages URL.
import { chromium } from "playwright-core";
import assert from "node:assert/strict";
import { pathToFileURL } from "node:url";
import { resolve, join } from "node:path";
import { readFile, mkdir } from "node:fs/promises";
const viewer = process.argv[2] ?? "dist/ironshot.html";
const url = /^https?:/.test(viewer) ? viewer : pathToFileURL(resolve(viewer)).href;
const out = resolve(process.argv[3] ?? "target/pin-tests");
await mkdir(out, { recursive: true });
const browser = await chromium.launch({ executablePath: process.env.CHROMIUM });
const errors = [];
try {
  for (const [id, frame, count, track] of [
    ["pin", 36, 144, "deck.track"],
    ["weave", 24, 96, "weave.track"],
  ]) {
    const page = await browser.newPage({ viewport: { width: 1360, height: 976 } });
    page.on("pageerror", (error) => errors.push(error.message));
    page.setDefaultTimeout(20000);
    async function save(selector, suffix) {
      const [file] = await Promise.all([page.waitForEvent("download"), page.click(selector)]);
      const output = join(out, id + suffix);
      await file.saveAs(output);
      return output;
    }
    async function render(suffix) {
      if (!(await page.isVisible("#saveProject"))) await page.click("#studio summary");
      await page.selectOption("#format", "png");
      await page.selectOption("#resolution", "0");
      const png = await readFile(await save("#export", suffix));
      assert.equal(png.subarray(1, 4).toString(), "PNG");
      console.log(id, suffix, png.readUInt32BE(16), png.readUInt32BE(20), png.length);
      assert.ok(png.length > 20000);
      return png;
    }
    try {
      await page.goto(url + "#" + id);
      await page.waitForSelector("body[data-ready=true]");
      if (process.env.REQUIRE_GPU)
        assert.equal(await page.getAttribute("body", "data-backend"), "gpu");
      await page.waitForSelector("#strip button");
      assert.equal(Number(await page.inputValue("#seek")), frame);
      assert.equal(Number(await page.getAttribute("#seek", "max")), count - 1);
      const first = await render(".png");
      if (!(await page.isVisible("#saveProject"))) await page.click("#studio summary");
      const stored = await save("#saveProject", ".ironshot");
      if (!(await page.isVisible("#saveBundle"))) await page.click("#filmToggle");
      await save("#saveBundle", "-film.zip");
      await page.goto("about:blank");
      await page.goto(url);
      await page.waitForSelector("body[data-ready=true]");
      await page.setInputFiles("#file", stored);
      await page.waitForSelector("#strip button");
      assert.equal(Number(await page.inputValue("#seek")), frame);
      assert.ok(first.equals(await render("-restored.png")));
      await page.setInputFiles(
        "#filmFiles",
        [track, id + ".json"].map((name) => resolve("examples/bloodshot", name)),
      );
      await page.waitForFunction(() => document.querySelector("#seek").value === "0");
      assert.ok(!first.equals(await render("-start.png")));
      assert.deepEqual(errors, []);
    } finally {
      console.log(id, await page.textContent("#notice"), errors);
      await page.screenshot({ path: join(out, id + "-viewer.png") });
      await page.close();
    }
  }
} finally {
  await browser.close();
}
