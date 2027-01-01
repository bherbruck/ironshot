// node web/tests/relight.mjs path/to/ironshot
// Uses the same playwright-core installation and CHROMIUM as browser.mjs.
import { chromium } from "playwright-core";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const bin = process.argv[2] ? resolve(process.argv[2]) : "ironshot";
const work = await mkdtemp(join(tmpdir(), "ironshot-mixer-"));
const run = (...args) => execFileSync(bin, args, { cwd: work, encoding: "utf8" });
const dimensions = ["--width", "256", "--height", "144"];
let browser;
try {
  run(...dimensions, "--trace", "12", "--at", "19", "--studio", "strip",
    "--multilayer", "--lighting-passes", "--light-group", "Key=area:0",
    "--light-group", "Rim=area:1", "--light-group", "Top=area:2",
    "-o", "Käfig.exr");
  run("relight", "Käfig.exr", "--mattes", "-o", "light.html");
  browser = await chromium.launch({
    executablePath: process.env.CHROMIUM, headless: true, args: ["--disable-gpu"],
  });
  const page = await browser.newPage({ offline: true });
  const errors = [];
  page.on("pageerror", (error) => errors.push(error));
  page.on("request", (r) => { if (/^https?:/.test(r.url())) errors.push(r.url()); });
  await page.goto(pathToFileURL(join(work, "light.html")).href);
  await page.waitForSelector("#save:enabled");
  const snapshot = () => page.evaluate(async () => {
    await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
    return document.querySelector("canvas").toDataURL();
  });
  const download = async (target, file) => {
    const event = page.waitForEvent("download");
    await page.click(target);
    await (await event).saveAs(join(work, file));
  };
  const original = await snapshot();
  await page.getByLabel("Solo Key").click();
  assert.ok((await snapshot()) !== original);
  await page.click("#compare");
  assert.ok((await snapshot()) === original);
  await page.click("#reset");
  await page.getByLabel("Intensity Key").fill("1.5");
  await page.getByLabel("Tint Key").fill("#ff7755");
  await page.getByLabel("Mute Top").click();
  assert.ok((await snapshot()) !== original);
  for (const grade of ["agx", "clip"]) {
    await page.selectOption("#grade", grade);
    await download("#recipe", "mix.json");
    await download("#save", "browser.png");
    const film = JSON.parse(await readFile(join(work, "mix.json"), "utf8"));
    assert.equal(film.tone_map, grade);
    const shot = film.tracks[0][0];
    assert.equal(shot.plate, "Käfig.exr");
    assert.deepEqual(shot.relight.Top, [0, 0, 0]);
    assert.ok(Math.abs(shot.relight.Key[0] - Math.sqrt(8)) < 1e-12);
    run(...dimensions, "--project", "mix.json", "-o", "reference.png");
    const { difference } = JSON.parse(run("measure", "browser.png", "reference.png"));
    assert.equal(difference.alpha_mae, 0);
    // The HTML uses half floats for the groups and a lookup table for AgX.
    assert.ok(difference.mae < 0.05 && difference.peak <= 2, JSON.stringify(difference));
    console.log(grade, "mean absolute RGB error", difference.mae, "peak", difference.peak);
  }
  await page.selectOption("#grade", "agx");
  await page.click("#reset");
  assert.ok((await snapshot()) === original);
  for (const category of ["object", "material"]) {
    await page.selectOption("#family", category);
    const options = await page.locator("#names option").allTextContents();
    const first = category === "object" ? "Part.1" : "Material.1";
    assert.ok(options.includes(first));
    await page.selectOption("#names", {label: first});
    const cutout = await snapshot();
    assert.notEqual(cutout, original);
    const pixel = await page.evaluate(() => {
      const c = document.querySelector("canvas");
      const {data} = c.getContext("2d").getImageData(0, 0, c.width, c.height);
      let hit;
      for (let i = 0; i < data.length; i += 4) {
        if (data[i + 3] === 255) {hit=i/4;break;}
      }
      const r = c.getBoundingClientRect();
      return [r.left + ((hit % c.width) + 0.5) * r.width / c.width,
              r.top + (Math.floor(hit / c.width) + 0.5) * r.height / c.height];
    });
    await page.selectOption("#names", "0");
    await page.mouse.click(...pixel);
    assert.equal(await snapshot(), cutout);
    await download("#recipe", "selected.json");
    const shot = JSON.parse(await readFile(join(work, "selected.json"), "utf8")).tracks[0][0];
    assert.deepEqual(shot.matte, {[category]: first});
    await download("#save", "selected.png");
    run(...dimensions, "--project", "selected.json", "--transparent", "-o", "reference.png");
    const {difference} = JSON.parse(run("measure", "selected.png", "reference.png"));
    assert.equal(difference.alpha_mae, 0);
    assert.ok(difference.mae < 0.05 && difference.peak <= 2, JSON.stringify(difference));
    console.log(category, "selection", first, "alpha MAE", difference.alpha_mae);
    await page.click("#reset");
    assert.equal(await snapshot(), original);
  }
  await page.setViewportSize({ width: 375, height: 760 });
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  assert.deepEqual(errors, []);
} finally {
  await browser?.close();
  await rm(work, { force: true, recursive: true });
}
