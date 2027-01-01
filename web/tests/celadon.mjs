// Run with the built CLI and optionally a deployed comparison URL.
import { chromium } from "playwright-core";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

const dir = resolve("docs/compare/celadon");
const cli = process.argv[2] ?? "ironshot";
const browser = await chromium.launch({executablePath: process.env.CHROMIUM});
try {
  const page = await browser.newPage({viewport: {width: 390, height: 850}});
  await page.goto(process.argv[3] ?? pathToFileURL(resolve(dir, "index.html")).href);
  for (const f of [0, 57, 119]) {
    for (const mode of ["cuda", "guided"]) {
      await page.locator('[data-f="' + f + '"]').click();
      await page.selectOption("#mode", mode);
      const file = mode + "-" + f + ".png";
      await page.waitForFunction(name => document.querySelector("#right").src.endsWith(name), file);
      const ref = "bloodshot-" + f + ".png";
      assert.ok((await page.locator("#left").getAttribute("src")).endsWith(ref));
      await page.evaluate(async () => {
        for (const img of document.images) {
          await img.decode();
          if (img.naturalWidth !== 960 || img.naturalHeight !== 540) throw Error("Wrong resolution");
        }
      });
      const {difference} = JSON.parse(execFileSync(cli, ["measure", resolve(dir,file), resolve(dir,ref)]));
      const label = await page.locator("footer output").textContent();
      assert.ok(label.includes(difference.mae.toFixed(3)) && label.endsWith("Peak " + difference.peak));
    }
  }
  await page.locator("figure input").press("Home");
  assert.ok(await page.locator("#first").isHidden());
  await page.locator("figure input").press("End");
  assert.ok(await page.locator("#second").isHidden());
  await page.click("#worst");
  await page.waitForFunction(() => {
    const v = document.querySelector("video");
    return v.readyState >= 2 && !v.seeking && v.paused && v.duration === 2 && Math.floor(v.currentTime * 60) === 55;
  });
  await page.click("#play");
  await page.waitForFunction(() => document.querySelector("#scrub").valueAsNumber > 56);
  await page.click("#play");
  await page.locator("#scrub").press("End");
  assert.equal(await page.textContent("#time"), "Frame 119");
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  console.log("All six Celadon pairs, labels, slider and mobile width verified");
} finally {
  await browser.close();
}
