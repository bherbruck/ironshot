// Run on a WebGPU-capable Chromium with the offline viewer and lens fixture.
// node web/tests/caustics.mjs target/viewer/index.html examples/lens.glb
// CPU_ONLY=1 exercises the preset, disabled controls and native round-trip.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { basename, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { chromium } from "playwright-core";

const input = process.argv[2] ?? "target/viewer/index.html";
const viewer = /^https?:/.test(input) ? input : pathToFileURL(resolve(input)).href;
const lens = resolve(process.argv[3] ?? "examples/lens.glb");
const cpuOnly = process.env.CPU_ONLY === "1";
const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM,
  headless: true,
  args: cpuOnly ? ["--disable-gpu"] : [],
});
try {
  // Keep the canvas small enough for low-power adapters.
  const page = await browser.newPage({
    viewport: { width: 960, height: 540 },
    deviceScaleFactor: 0.4,
  });
  if (cpuOnly)
    await page.addInitScript(() => Object.defineProperty(navigator, "gpu", { value: undefined }));
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (msg) => {
    if (msg.type() === "error") errors.push(msg.text());
  });
  const download = async (selector, extension) => {
    const next = page.waitForEvent("download", { timeout: 90000 });
    await page.click(selector);
    const file = await next;
    assert.ok(file.suggestedFilename().endsWith(extension));
    return readFile(await file.path());
  };
  const studio = async () => {
    if (!(await page.locator("#studio").evaluate((el) => el.open)))
      await page.click("#studio summary");
    if (!(await page.isVisible("#optics"))) await page.click("#tune");
  };
  const converged = async () => {
    await page.waitForFunction(
      () => {
        const el = document.querySelector("#progress");
        return !el.hidden && el.value === "Path traced · 32 spp";
      },
      null,
      { timeout: 90000 },
    );
  };
  const difference = (a, b) =>
    page.evaluate(
      async ([a, b]) => {
        const pixels = async (text) => {
          const bytes = Uint8Array.from(atob(text), (c) => c.charCodeAt(0));
          const image = await createImageBitmap(new Blob([bytes], { type: "image/png" }));
          const context = new OffscreenCanvas(image.width, image.height).getContext("2d");
          context.drawImage(image, 0, 0);
          const data = context.getImageData(0, 0, image.width, image.height).data;
          image.close();
          return { data, width: context.canvas.width, height: context.canvas.height };
        };
        const { data: left, width, height } = await pixels(a),
          { data: right } = await pixels(b);
        if (left.length !== right.length) throw Error("PNG dimensions changed");
        let sum = 0,
          changed = 0,
          receiver = 0;
        for (let i = 0; i < left.length; i += 4) {
          let delta = 0;
          for (let c = 0; c < 3; c++) delta += Math.abs(left[i + c] - right[i + c]);
          sum += delta;
          if (delta > 6) {
            changed++;
            // Camera 0 frames the illuminated ceramic target at lower right.
            const x = ((i / 4) % width) / width,
              y = Math.floor(i / (4 * width)) / height;
            if (x > 0.55 && x < 0.72 && y > 0.59 && y < 0.69) receiver++;
          }
        }
        return { mae: (sum * 4) / (3 * left.length), changed, receiver };
      },
      [a.toString("base64"), b.toString("base64")],
    );

  await page.goto(viewer.split("#")[0] + "#lens");
  await page.waitForSelector("body[data-ready=true]");
  assert.equal(await page.inputValue("#scene"), "local");
  assert.match(await page.textContent("#scene option:checked"), /Lens/);
  assert.equal(await page.inputValue("#gltfCamera"), "0");
  assert.equal(await page.inputValue("#clip"), "0");
  assert.equal(await page.inputValue("#light"), "original");
  assert.equal(await page.inputValue("#caustics"), "65536");
  assert.equal(await page.inputValue("#causticRadius"), "");
  assert.equal(await page.inputValue("#quality"), cpuOnly ? "0" : "32");
  assert.equal(await page.isDisabled("#caustics"), cpuOnly);
  await page.click("#studio summary");
  await page.click("#filmToggle");
  const native = JSON.parse(await download("#saveFilm", ".json"));
  const shot = native.tracks[0][0];
  assert.equal(shot.input, "lens.glb");
  assert.equal(shot.gltf_camera, 0);
  assert.equal(shot.caustics, 65536);
  assert.equal(shot.caustic_radius, undefined);
  if (!cpuOnly) {
    assert.equal(await page.getAttribute("body", "data-backend"), "gpu", "WebGPU required.");
    await page.setInputFiles("#file", lens);
    await page.waitForFunction(
      (name) => document.querySelector("#scene option:checked").textContent === name,
      basename(lens),
    );
    await studio();
    await page.selectOption("#gltfCamera", "0");
    assert.equal(await page.inputValue("#caustics"), "0");
    await page.selectOption("#quality", "0");
    assert.ok(await page.isDisabled("#caustics"));
    await page.selectOption("#quality", "32");
    await page.locator("#bounces").fill("0");
    assert.ok(await page.isEnabled("#caustics"), "Photon transport has its own glass depth");
    await converged();
    const original = await download("#export", ".png");
    await studio();

    // Edit and save in one task, before RAF or the idle preview can run.
    const early = page.waitForEvent("download", { timeout: 90000 });
    await page.evaluate(() => {
      const select = document.querySelector("#caustics");
      select.value = "16384";
      select.dispatchEvent(new Event("input", { bubbles: true }));
      document.querySelector("#export").click();
      if (!document.body.hasAttribute("data-exporting")) throw Error("Saved a raster preview");
    });
    const first = await readFile(await (await early).path());
    await converged();
    assert.match(await page.textContent("#causticHelp"), /Launched .* photons.*Radius/);
    const refined = await download("#export", ".png");
    const impact = await difference(original, refined);
    const consistency = await difference(first, refined);
    assert.ok(impact.receiver > 10, JSON.stringify({ impact }));
    assert.ok(consistency.mae < 0.25, JSON.stringify({ consistency }));

    await studio();
    await page.selectOption("#caustics", "65536");
    await page.fill("#causticRadius", "0.025");
    await page.locator("#causticRadius").blur();
    await converged();
    assert.match(await page.textContent("#causticHelp"), /Radius 0\.025 /);
    const project = await download("#saveProject", ".ironshot");
    await page.selectOption("#scene", "bearing");
    assert.equal(await page.inputValue("#caustics"), "0");
    assert.ok(await page.isHidden("#causticRadius"));
    await page.setInputFiles("#projectFile", {
      name: "lens.ironshot",
      mimeType: "application/octet-stream",
      buffer: project,
    });
    await page.waitForFunction(() => document.querySelector("#caustics").value === "65536");
    assert.equal(await page.inputValue("#causticRadius"), "0.025");
    await page.selectOption("#backend", "cpu");
    assert.ok(await page.isDisabled("#caustics"));
    assert.ok(await page.isDisabled("#causticRadius"));
    await page.selectOption("#backend", "gpu");
    await converged();
    assert.match(await page.textContent("#causticHelp"), /Radius 0\.025 /);
    await studio();
    await page.selectOption("#caustics", "0");
    await converged();
    const cleared = await difference(original, await download("#export", ".png"));
    assert.ok(cleared.mae < 0.25, JSON.stringify({ cleared }));
    console.log("Caustics PNG impact, immediate export, reset", impact, consistency, cleared);
    await page.selectOption("#backend", "cpu");
  }

  // Read an offline CPU budget without ever dispatching that many rays.
  const doc = {
    fps: 24,
    tracks: [[{ start: 0, end: 8, caustics: 7000011, caustic_radius: 0.0625 }]],
  };
  await page.setInputFiles("#filmFiles", {
    name: "film.json",
    mimeType: "application/json",
    buffer: Buffer.from(JSON.stringify(doc)),
  });
  await page.waitForFunction(() => document.querySelector("#caustics").value === "7000011");
  assert.match(await page.textContent("#notice"), /1,048,576/);
  assert.equal(await page.inputValue("#causticRadius"), "0.0625");
  await page.click("#studio summary");
  if (!(await page.isVisible("#saveFilm"))) await page.click("#filmToggle");
  const again = JSON.parse(await download("#saveFilm", ".json"));
  assert.equal(again.tracks[0][0].caustics, 7000011);
  assert.equal(again.tracks[0][0].caustic_radius, 0.0625);
  assert.deepEqual(errors, []);
  console.log("Lens preset, camera and native CPU budget round-trip passed.");
} finally {
  await browser.close();
}
