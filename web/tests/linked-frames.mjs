// Compare tiny synthetic edits to independent native PNGs, including alpha.
// Run from the checkout root with a CLI path and an offline viewer or URL.
import { chromium } from "playwright-core";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve, join } from "node:path";
import { pathToFileURL } from "node:url";

const cli = resolve(process.argv[2]);
const input = process.argv[3] ?? "dist/ironshot.html";
const url = /^https?:/.test(input) ? input : pathToFileURL(resolve(input)).href;
const fixtures = resolve("web/tests/linked");
const run = (...args) =>
  execFileSync(cli, args, { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
const browser = await chromium.launch({ executablePath: process.env.CHROMIUM });
const page = await browser.newPage();
const folder = mkdtempSync(join(tmpdir(), "ironshot-linked-"));
try {
  for (const scene of ["triple", "alpha", "crop", "steps"]) {
    const parent = join(fixtures, scene + ".json");
    const child = join(fixtures, "assets", scene === "steps" ? "step.json" : "tile.json");
    const native = join(folder, scene + ".json");
    const frames = join(folder, scene);
    run("project", "convert", parent, "-o", native);
    run("project", "render", parent, "-o", frames);
    const images = readdirSync(frames)
      .filter((f) => /^f\d+\.png$/.test(f))
      .sort();
    assert.equal(images.length, { triple: 13, alpha: 10, crop: 8, steps: 4 }[scene]);
    for (const files of [[parent, child], [native]]) {
      await page.goto(url);
      await page.waitForSelector("body[data-ready=true]");
      await page.setInputFiles("#filmFiles", files);
      await page.waitForSelector("#strip button");
      await page.click("#studio summary");
      await page.selectOption("#resolution", "0");
      await page.selectOption("#format", "png");
      await page.click("#studio summary");
      // Seek backwards to force frame changes independent of decoder history.
      for (let n = images.length - 1; n >= 0; n--) {
        await page.locator("#seek").fill(String(n));
        await page.waitForFunction((n) => Number(document.getElementById("frame").value) === n, n);
        const [download] = await Promise.all([
          page.waitForEvent("download"),
          page.click("#export"),
        ]);
        const exported = join(folder, "browser.png");
        await download.saveAs(exported);
        const { difference } = JSON.parse(run("measure", join(frames, images[n]), exported));
        assert.equal(
          difference.changed_pixels,
          0,
          `${scene} frame ${n}, ${files.length === 1 ? "native" : "linked"}: ${JSON.stringify(difference)}`,
        );
      }
    }
    console.log(scene, images.length, "frames matched in both formats");
  }
} catch (error) {
  console.error(await page.textContent("#notice"), error.stderr ?? error);
  throw error;
} finally {
  await browser.close();
  rmSync(folder, { recursive: true, force: true });
}
