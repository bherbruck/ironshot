// Verify the public PNG pairs, chart, and keyboard navigation.
import { chromium } from "playwright-core";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

const url = process.argv[2] ?? pathToFileURL(resolve("docs/compare/focus/index.html")).href;
const rows = (await readFile("docs/compare/focus-frames.csv", "utf8")).trim().split(/\r?\n/).slice(1);
const browser = await chromium.launch({ executablePath: process.env.CHROMIUM });
try {
  const p = await browser.newPage({ viewport: { width: 1360, height: 900 } });
  const errors = [];
  p.on("pageerror", (error) => errors.push(error.message));
  async function frame(id) {
    await p.waitForSelector('#images img[alt="query frame ' + id + '"]');
    const [, mean, change, , peak, x, y, ssim] = rows[id].split(",").map(Number);
    assert.equal(await p.textContent("#mean"), mean.toFixed(3));
    assert.equal(await p.textContent("#temporal"), id ? change.toFixed(3) : "0.556");
    assert.equal(await p.textContent("#ssim"), ssim.toFixed(5));
    assert.equal(await p.textContent("#worst"), peak + " at (" + x + ", " + y + ")");
    assert.ok(await p.evaluate(() => document.documentElement.scrollWidth <= innerWidth &&
      [...document.images].every((i) => i.naturalWidth === 960 && i.naturalHeight === 540)));
  }
  await p.goto(url + "#19");
  await frame(19);
  await p.click("#peak");
  await frame(82);
  if (process.argv[3]) await p.screenshot({ path: process.argv[3] + "-wide.png" });
  await p.click("#step");
  await frame(17);
  await p.click("#diff");
  assert.ok(await p.isHidden("#split"));
  await p.click("#diff");
  await p.locator("#split").press("ArrowRight");
  assert.equal(await p.inputValue("#split"), "51");
  await p.setViewportSize({ width: 390, height: 845 });
  await p.locator("#frame").press("Home");
  await frame(0);
  if (process.argv[3]) await p.screenshot({ path: process.argv[3] + "-mobile.png", fullPage: true });
  await p.click("#prev");
  await frame(95);
  for (let i = 0; i < 96; i++) {
    await p.locator("#frame").fill(String(i));
    await frame(i);
  }
  assert.deepEqual(errors, []);
  console.log("Verified all 96 frames, PNG dimensions, timing chart and keyboard controls");
} finally {
  await browser.close();
}
