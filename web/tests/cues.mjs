// node web/tests/cues.mjs [dist/ironshot.html] [examples/bloodshot]
// Requires playwright-core and Chromium (or set CHROMIUM).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { chromium } from "playwright-core";

const viewer = process.argv[2] ?? "dist/ironshot.html";
const url = /^https?:/.test(viewer) ? viewer : pathToFileURL(resolve(viewer)).href;
const folder = resolve(process.argv[3] ?? "examples/bloodshot");
const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM,
  args: ["--disable-gpu"],
});
const page = await browser.newPage({ viewport: { width: 1240, height: 880 } });
await page.addInitScript(() => Object.defineProperty(navigator, "gpu", { value: undefined }));
const errors = [];
page.on("pageerror", (error) => errors.push(error.message));
const field = (name) => page.textContent('#cueDetails [data-field="' + name + '"]');

async function open(selector, files) {
  await page.goto(selector ? url : url + "#events");
  await page.waitForSelector("body[data-ready=true]");
  if (selector) await page.setInputFiles(selector, files);
  await page.waitForSelector("#strip button");
  assert.equal(await page.isVisible("#cueToggle"), true, await page.textContent("#notice"));
  if (!(await page.isVisible("#cueList"))) await page.click("#cueToggle");
  assert.equal(await page.locator("#cueList option").count(), 8);
  assert.match(await page.textContent("#cueTrimmed"), /touch/);
  assert.equal(await page.getAttribute("#seek", "max"), "143");
}

async function check(id, frame, picture, sample) {
  await page.waitForFunction((n) => Number(document.getElementById("frame").value) === n, frame);
  assert.equal(
    await page.textContent("#cueNow"),
    "F" + String(frame).padStart(3, "0") + " · " + id,
  );
  assert.equal(await page.locator("#cueNow").getAttribute("data-active"), "");
  assert.equal(await field("clip"), "assembly");
  assert.equal(await field("media"), "assembly");
  assert.equal(await field("picture"), String(picture));
  assert.equal(await field("sample_48k"), String(sample));
}

try {
  await open();
  await check("align", 48, 31, 96096);
  // Include the original MP4 on Chrome. Chromium builds without H.264
  // run the same edit and portable roundtrip using the embedded VP9 study.
  if (
    await page.evaluate(() =>
      document.createElement("video").canPlayType('video/mp4; codecs="avc1.64001f"'),
    )
  )
    await open(
      "#filmFiles",
      ["events.json", "coupling.mp4"].map((name) => join(folder, name)),
    );
  else await page.locator("#seek").fill("0");
  // Bloodshot project sample --clip assembly. Picture 6 is held twice,
  // picture 59 is skipped and the explicit -48 at 60 wins over its ppm.
  await page.fill("#cueSearch", "EXPLODED");
  assert.equal(await page.locator("#cueList option").count(), 2);
  await page.press("#cueSearch", "Enter");
  await check("spacer", 12, 6, 24500);
  assert.equal(await field("occurrence"), "1/2");
  assert.equal(await field("sub_frame_ppm"), "250000");
  await page.click("#cueNext");
  await check("spacer", 13, 6, 26500);
  assert.equal(await field("occurrence"), "2/2");
  assert.equal(await page.isDisabled("#cueNext"), true);
  await page.click("#cueClear");
  await page.selectOption("#cueKind", "contact");
  assert.equal(await page.locator("#cueList option").count(), 1);
  await page.click("#cueNow");
  await check("seat", 66, 60, 131952);
  assert.equal(await field("label"), "Bolts seated");
  assert.equal(await field("sample_offset"), "-48");
  assert.equal(await field("intensity_ppm"), "850000");
  await page.fill("#cueSearch", "touch");
  assert.equal(await page.isDisabled("#cueList"), true);
  assert.equal(await page.isDisabled("#cueNext"), true);
  assert.equal(await page.isVisible("#cueTrimmed"), true);
  await page.click("#cueClear");
  await page.selectOption("#cueList", "4");
  await check("bore", 72, 72, 145000);
  assert.equal(await field("world_pos_mm"), "0, 0, 0");
  const rail = await page.locator("#cueRail").boundingBox();
  await page.click("#cueRail", { position: { x: (rail.width * 48.5) / 144, y: rail.height / 2 } });
  await check("align", 48, 31, 96096);
  assert.equal(await field("uv_ppm"), "494000, 437500");
  await page.locator("#seek").fill("80");
  await check("release", 80, 87, 160240);
  if (!(await page.isVisible("#saveProject"))) await page.click("#studio summary");
  const [download] = await Promise.all([page.waitForEvent("download"), page.click("#saveProject")]);
  const buffer = readFileSync(await download.path());
  await open("#projectFile", [
    { name: "edit.ironshot", mimeType: "application/octet-stream", buffer },
  ]);
  await check("release", 80, 87, 160240);
  await page.setViewportSize({ width: 390, height: 844 });
  assert.ok(
    await page.locator("#cuePanel").evaluate((node) => node.scrollWidth <= node.clientWidth + 1),
  );
  await page.click("#cueNext");
  await check("clear", 132, 138, 264000);
  await page.click("#cueNext");
  await check("clear", 133, 138, 266000);
  await page.click("#cuePrev");
  await check("clear", 132, 138, 264000);
  assert.deepEqual(errors, []);
  console.log(
    "Verified imported and restored media cues, filters, repeated hits, skipped pictures and sample timing.",
  );
} finally {
  await browser.close();
}
