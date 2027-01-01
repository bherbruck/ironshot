// node web/tests/compare.mjs path/to/ironshot [comparison URL]
// Install playwright-core and set CHROMIUM as described in docs/browser.md.
import { chromium } from "playwright-core";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

const binary = process.argv[2] ? resolve(process.argv[2]) : "ironshot";
const url = process.argv[3] ?? pathToFileURL(resolve("docs/compare/index.html")).href;
const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM,
  args: ["--disable-gpu"],
});
try {
  const page = await browser.newPage({ viewport: { width: 820, height: 800 } });
  await page.goto(url + "#glass/query");
  const menu = page.locator("#version");
  const candidate = page.locator("#native");
  const slider = page.locator("input");
  assert.equal(await menu.inputValue(), "query");
  const tracked = {
    pin: { initial: 36, frames: [0, 1, 2, 36, 37, 72, 108, 143], length: 144 },
    weave: { initial: 24, frames: [0, 1, 2, 5, 23, 24, 25, 39, 72, 95], length: 96 },
  };
  let pairs = 0;
  for (const scene of [
    "bearing",
    "focus",
    "lens",
    "coupling",
    "patina",
    "flux",
    "dial",
    "glass",
    "mesh",
    "layers",
    "volume",
    "rings",
    "coated",
    "title",
    "motion",
    "retime",
    "events",
    "pin",
    "weave",
    "shutter",
    "sweep",
  ]) {
    const title = scene === "title";
    const shutter = scene === "shutter";
    const flux = scene === "flux";
    const sweep = scene === "sweep" || flux;
    const retime = scene === "retime" || scene === "events";
    const study = tracked[scene];
    const motion = scene === "motion" || title || shutter || retime || !!study;
    const cpuReference = ["volume", "rings", "coated"].includes(scene);
    await page.click(`button[data-id="${scene}"]`);
    await page.waitForSelector(
      `#native[src="${scene}-${scene === "focus" || scene === "lens" ? "query" : study ? "frame" + study.initial : flux ? "frame72-native" : sweep ? "frame26-guided" : retime ? "frame48" : shutter ? "frame37" : title ? "frame26" : motion ? "frame0" : cpuReference ? "gpu" : "native"}.png"]`,
    );
    const keys = await menu.locator("option").evaluateAll((options) => options.map((o) => o.value));
    if (scene === "focus") {
      assert.equal(await page.getAttribute("nav a", "href"), "../#focus");
      assert.ok(await page.isVisible("#motionStudy"));
      assert.deepEqual(keys, ["query", "gpu", "cpu", "web", "raw"]);
      assert.equal(await page.textContent("#settings"), "1280 × 720 with 256");
      assert.equal(await page.textContent("#depth"), "eight");
      assert.match(await page.textContent("#note"), /frame 19/);
    } else if (scene === "lens") {
      assert.equal(await page.getAttribute("nav a", "href"), "../#lens");
      assert.equal(await page.getAttribute("#motionStudy", "href"), "lens.mp4");
      assert.deepEqual(keys, ["query","gpu","cpu","off"]);
      assert.equal(await page.textContent("#settings"), "960 × 540 with 64");
      assert.match(await page.getAttribute("#guide", "href"), /\/docs\/compare\/lens\.md$/);
      assert.match(await page.textContent("#note"), /Shadow Caustics/);
    } else if (study) {
      assert.deepEqual(keys, study.frames.map((frame) => "frame" + frame));
      assert.match(await page.getAttribute("#guide", "href"), /\/docs\/compare\/tracking\.md$/);
      assert.equal(await page.getAttribute("nav a", "href"), "../#" + scene);
      assert.ok((await page.textContent("#edit")).includes("24 fps. " + study.length + " frames."));
    } else assert.equal(keys.length, scene === "patina" || flux ? 5 : sweep ? 3 : scene === "events" ? 13 : retime ? 11 : shutter ? 7 : motion ? 9 : scene === "glass" ? 4 : 2);
    const poses = flux
      ? ["frame0", "frame24", "frame48", "frame72", "frame96", "frame120"]
      : sweep
      ? ["frame0", "frame26", "frame47", "frame72", "frame95", "frame120", "frame143"]
      : [null];
    for (const pose of poses) {
      if (sweep) {
        await page.selectOption("#pose", pose);
        await page.waitForSelector(`#native[src^="${scene}-${pose}-"]`);
      }
      for (const key of keys) {
        await menu.selectOption(key);
        const left = sweep ? `${scene}-${pose}-${key}.png` : `${scene}-${key}.png`;
        const right = sweep
          ? `${scene}-${pose}-cycles.png`
          : motion
            ? `${scene}-${key}-bloodshot.png`
            : `${scene}-${cpuReference ? "cpu" : "cycles"}.png`;
        assert.equal(
          await page.locator("#reference").textContent(),
          motion ? "Bloodshot · Vulkan" : cpuReference ? "Ironshot · CPU" : "Cycles · OptiX",
        );
        await page.waitForSelector(`#native[src="${left}"]`);
        await page.evaluate(() => Promise.all([...document.images].map((i) => i.decode())));
        assert.equal(await page.locator("#a").getAttribute("href"), left);
        assert.equal(await page.locator("#b").getAttribute("href"), right);
        if (scene === "focus") {
          assert.match(await page.getAttribute("#guide", "href"), /\/docs\/compare\/focus\.md$/);
          assert(await page.evaluate(() =>
            [...document.images].every((i) => i.naturalWidth === 1280 && i.naturalHeight === 720),
          ));
        }
        const { difference: d } = JSON.parse(
          execFileSync(binary, ["measure", "docs/compare/" + left, "docs/compare/" + right]),
        );
        assert.equal(await page.locator("#metric b").textContent(), d.mae.toFixed(3));
        pairs++;
        const detail = await page.locator("#detail").textContent();
        assert(
          detail.includes(d.rmse.toFixed(3)) &&
            detail.includes(d.peak + " at (" + d.worst.join(", ") + ")"),
        );
        await page.click("#diff");
        assert(await slider.isHidden());
        assert.equal(
          await candidate.evaluate((n) => getComputedStyle(n).mixBlendMode),
          "difference",
        );
        assert.equal(
          await page.locator("#images").evaluate((n) => getComputedStyle(n).filter),
          "brightness(8)",
        );
        await page.click("#diff");
        assert(await slider.isVisible());
      }
    }
    await slider.press("End");
    assert.equal(await slider.inputValue(), "100");
    await slider.press("Home");
    assert.equal(await slider.inputValue(), "0");
  }
  for (const [scene, study] of Object.entries(tracked)) {
    await page.goto(url + "#" + scene + "/play");
    await page.waitForFunction((id) => {
      const video = document.querySelector("video");
      return !video.hidden && video.currentTime > 0 && video.currentSrc.includes(id + ".");
    }, scene);
    assert.equal(await page.getAttribute("#a", "href"), scene + ".mp4");
    const target = study.initial + 1;
    const duration = await page.locator("video").evaluate((video, frame) => {
      video.pause();
      video.currentTime = frame / 24;
      return video.duration;
    }, target);
    assert.equal(Math.round(duration * 24), study.length);
    await page.click("#watch");
    await page.waitForSelector(`#native[src="${scene}-frame${target}.png"]`);
  }
  await page.goto(url + "#events/play");
  await page.waitForFunction(() => {
    const video = document.querySelector("video");
    return !video.hidden && video.currentTime > 0 && video.currentSrc.includes("events.");
  });
  await page.locator("video").evaluate((v) => {
    v.pause();
    v.currentTime = 66 / 24;
  });
  await page.click("#watch");
  await page.waitForSelector('#native[src="events-frame66.png"]');
  await page.goto(url + "#title/play");
  await page.waitForFunction(() => {
    const video = document.querySelector("video");
    return !video.hidden && video.currentTime > 0 && video.currentSrc.includes("title.");
  });
  await page.locator("video").evaluate((v) => {
    v.pause();
    v.currentTime = 0.25;
  });
  await page.click("#watch");
  await page.waitForSelector('#native[src="title-frame6.png"]');
  await page.goto(url + "#motion/play");
  await page.waitForFunction(() => {
    const video = document.querySelector("video");
    return !video.hidden && video.currentTime > 0 && video.videoWidth === 960;
  });
  assert(await slider.isHidden());
  await page.locator("video").evaluate((v) => {
    v.pause();
    v.currentTime = 3.2;
  });
  await page.click("#watch");
  await page.waitForSelector('#native[src="motion-frame96.png"]');
  assert(await slider.isVisible());
  assert(await page.locator("video").isHidden());
  await page.setViewportSize({ width: 360, height: 740 });
  await page.goto(url + "#retime/play");
  await page.waitForFunction(() => {
    const video = document.querySelector("video");
    return !video.hidden && video.currentTime > 0 && video.currentSrc.includes("retime.");
  });
  await page.locator("video").evaluate((v) => {
    v.pause();
    v.currentTime = 2;
  });
  await page.click("#watch");
  await page.waitForSelector('#native[src="retime-frame48.png"]');
  await page.goto(url + "#shutter/play");
  await page.waitForFunction(() => {
    const video = document.querySelector("video");
    return !video.hidden && video.currentTime > 0 && video.currentSrc.includes("shutter.");
  });
  await page.locator("video").evaluate((v) => {
    v.pause();
    v.currentTime = (37 * 1001) / 30000;
  });
  await page.click("#watch");
  await page.waitForSelector('#native[src="shutter-frame37.png"]');
  await page.goto(url + "#sweep/frame143/guided");
  await page.waitForSelector('#native[src="sweep-frame143-guided.png"]');
  assert.equal(await page.inputValue("#pose"), "frame143");
  assert(await page.evaluate(() => document.body.scrollWidth <= innerWidth));
  await page.goto(url + "#glass/legacy");
  await page.waitForSelector('#native[src="glass-legacy.png"]');
  assert(await page.evaluate(() => document.body.scrollWidth <= innerWidth));
  console.log("Verified comparison controls and", pairs, "sets of PNG measurements");
} finally {
  await browser.close();
}
