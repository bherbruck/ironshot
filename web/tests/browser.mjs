// Run against the offline file or a local container. See docs/browser.md.
import { chromium } from "playwright-core";
import assert from "node:assert/strict";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { readFile } from "node:fs/promises";
const input = process.argv[2] ?? "target/viewer/index.html";
const source = /^https?:/.test(input) ? new URL(input).href : pathToFileURL(resolve(input)).href;
const browser = await chromium.launch({ executablePath: process.env.CHROMIUM, headless: true });
try {
  for (const fallback of [true, false]) {
    const page = await browser.newPage({ viewport: { width: 980, height: 690 } });
    const errors = [];
    page.on("pageerror", (error) => {
      errors.push(error);
      console.error(error);
    });
    page.on("console", (event) => {
      if (event.type() === "error") errors.push(event.text());
    });
    page.on("request", (r) => {
      if (r.url() !== source && /^https?:/.test(r.url())) errors.push(r.url());
    });
    if (fallback)
      await page.addInitScript(() => Object.defineProperty(navigator, "gpu", { value: undefined }));
    await page.goto(source);
    await page.waitForSelector("body[data-ready=true]", { timeout: 12000 });
    const active = () => page.getAttribute("body", "data-backend");
    const mode = await active();
    console.log(fallback ? "WebGPU disabled" : "Auto", mode);
    if (fallback || process.env.REQUIRE_GPU) assert.equal(mode, fallback ? "cpu" : "gpu");
    assert.equal(await page.textContent("#parts"), "56 parts");
    await page.click("#studio summary");
    if (mode === "cpu") assert.ok(await page.isDisabled("#quality"));
    if (mode === "gpu" && process.env.REQUIRE_GPU) assert.ok(await page.isEnabled("#quality"));
    await page.setInputFiles("#hdrFile", {
      name: "dome.hdr",
      mimeType: "application/octet-stream",
      buffer: Buffer.from(
        "#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 1\n\x80\x40\x20\x81",
        "latin1",
      ),
    });
    await page.waitForFunction(() => document.querySelector("#light").value === "hdri");
    await page.selectOption("#finish", "copper");
    await page.selectOption("#light", "softbox");
    await page.locator("#strength").fill("1.75");
    assert.equal(await page.textContent("#gain"), "1.75×");
    await page.check("#floor");
    await page.locator("#ev").fill("0.5");
    assert.equal(await page.textContent("#stops"), "0.5 EV");
    if (mode === "gpu" && (await page.isEnabled("#quality"))) {
      await page.selectOption("#quality", "128");
      await page.waitForSelector("#progress:not([hidden])");
      const exportFrame = page.waitForEvent("download");
      await page.click("#export");
      const snapshot = await exportFrame;
      assert.ok((await readFile(await snapshot.path())).length > 10000);
      assert.ok(await page.isVisible("#progress"));
      await page.click("#studio summary");
      await page.click("#tune");
      await page.locator("#bounces").fill("3");
      assert.equal(await page.textContent("#depth"), "3");
      await page.click("#pickFocus");
      await page.locator("#viewport").click({ position: { x: 210, y: 321 } });
      assert.equal(await page.inputValue("#aperture"), "2");
      assert.notEqual(await page.inputValue("#focus"), "100");
      await page.click("#studio summary");
      await page.locator("#aperture").fill("1.5");
      await page.selectOption("#resolution", "1920");
      await page.selectOption("#quality", "32");
      await page.click("#export");
      await page.waitForSelector("#export.busy");
      await page.keyboard.press("Escape");
      await page.waitForSelector("#export:not(.busy)");
      const still = page.waitForEvent("download", { timeout: 60000 });
      await page.click("#export");
      const full = await readFile(await (await still).path());
      assert.equal(full.readUInt32BE(16), 1920);
      assert.equal(full.readUInt32BE(20), Math.round((1920 * (690 - 66 - 88)) / 980));
      await page.click("#studio summary");
      await page.selectOption("#resolution", "0");
      await page.selectOption("#quality", "0");
      assert.ok(await page.isDisabled("#aperture"));
      await page.click("#tune");
      assert.ok(await page.isHidden("#progress"));
    }
    await page.click("#restore");
    assert.equal(await page.inputValue("#finish"), "original");
    assert.ok(!(await page.isChecked("#floor")));
    await page.keyboard.press("Escape");
    await page.click("#play");
    await page.waitForFunction(() => Number(document.querySelector("#frame").value) > 2);
    await page.click("#play");
    await page.locator("#seek").fill("48");
    await page.waitForFunction(() => document.querySelector("#frame").value === "048");
    await page.click("#prev");
    await page.waitForFunction(() => document.querySelector("#frame").value === "047");
    await page.click("#nextFrame");
    await page.selectOption("#speed", ".5");
    await page.selectOption("#projection", { index: 1 });
    await page.mouse.move(480, 300);
    await page.mouse.down();
    await page.mouse.move(520, 320, { steps: 5 });
    await page.mouse.up();
    await page.click("#fitView");
    await page.selectOption("#scene", "planetary");
    await page.waitForFunction(() => document.querySelector("#frame").value === "000");
    assert.equal(await page.textContent("#parts"), "41 parts");
    const png = page.waitForEvent("download");
    await page.click("#export");
    const file = await png;
    assert.equal(file.suggestedFilename(), "planetary-000.png");
    const bytes = await readFile(await file.path());
    assert.ok(bytes.length > 10000, "PNG should contain actual geometry");
    assert.equal(bytes.toString("hex", 0, 8), "89504e470d0a1a0a");
    const pixels = await page.evaluate(async (b64) => {
      const im = new Image();
      im.src = "data:image/png;base64," + b64;
      await im.decode();
      const c = document.createElement("canvas");
      c.width = 64;
      c.height = 32;
      const ctx = c.getContext("2d");
      ctx.drawImage(im, 0, 0, 64, 32);
      const data = ctx.getImageData(0, 0, 64, 32).data;
      return data.filter((v, i) => i % 4 === 0 && v > 105).length;
    }, bytes.toString("base64"));
    assert.ok(pixels > 50, "Expected a lit model in PNG");
    console.log("PNG", bytes.length, "bytes,", pixels, "bright samples");
    const model = (name, text) =>
      page.setInputFiles("#file", {
        name,
        mimeType: "application/octet-stream",
        buffer: Buffer.from(text),
      });
    await model("bad.stl", "oops");
    await page.waitForSelector("#notice");
    assert.equal(await page.inputValue("#scene"), "planetary");
    await model("triangle.obj", "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n");
    await page.waitForFunction(() => document.querySelector("#scene").value === "local");
    assert.equal(await page.textContent("#parts"), "1 part");
    await page.selectOption("#scene", "bearing");
    await page.setViewportSize({ width: 390, height: 844 });
    await page.waitForTimeout(200);
    assert.equal(await active(), mode);
    if (mode === "gpu") {
      await page.selectOption("#backend", "cpu");
      await page.waitForFunction(() => document.querySelector("#cpu").width === 390);
      await page.selectOption("#backend", "gpu");
      assert.equal(await active(), "gpu");
    }
    assert.equal(await page.evaluate(() => document.body.scrollWidth), 390);
    assert.deepEqual(errors, []);
    await page.close();
  }
} finally {
  await browser.close();
}
