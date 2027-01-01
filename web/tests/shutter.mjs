// node web/tests/shutter.mjs /path/to/ironshot dist/ironshot.html
// Set CHROMIUM to an installed browser. REQUIRE_GPU=1 exercises WebGPU.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { chromium } from "playwright-core";

const cli = resolve(process.argv[2]);
const input = process.argv[3] ?? "dist/ironshot.html";
const url = /^https?:/.test(input) ? input : pathToFileURL(resolve(input)).href;
const fixtures = resolve("web/tests/shutter");
const gpu = process.env.REQUIRE_GPU === "1";
const run = (...args) =>
  execFileSync(cli, args, { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
const file = (name, buffer) => ({
  name,
  buffer,
  mimeType: name.endsWith(".json") ? "application/json" : "application/octet-stream",
});
const local = (path) => file(basename(path), readFileSync(path));

// A moving, transparent plate of sheet metal. At the unlocked cut both
// sides contribute to the same exposure in disjoint regions of the canvas.
function modelFixture(folder) {
  const model = join(folder, "bracket.obj");
  writeFileSync(
    model,
    [
      "v -1 -1 0",
      "v 1 -1 0",
      "v 1 -0.5 0",
      "v -0.35 -0.5 0",
      "v -0.35 1 0",
      "v -1 1 0",
      "f 1 2 3",
      "f 1 3 4",
      "f 1 4 5",
      "f 1 5 6",
    ].join("\n"),
  );
  const shot = (start, from, to) => ({
    start,
    end: start + 4,
    input: "bracket.obj",
    transparent: true,
    camera_keys: [from, to].map((pan_x, i) => ({ frame: i * 3, pan_x, ortho: true, zoom: 0.66 })),
  });
  const path = join(folder, "model.json");
  writeFileSync(
    path,
    JSON.stringify({
      size: [128, 64],
      fps: 24,
      tone_map: "clip",
      shutter_samples: 4,
      shutter_deg: 360,
      tracks: [[shot(0, -0.38, -0.12), shot(4, 0.38, 0.12)]],
    }),
  );
  return [path, model];
}

// The viewer writes uncompressed, flat archives. Feed the entries to the
// chooser in memory, without resolving media in the original directory.
function unpack(bytes) {
  const files = new Map();
  let offset = 0;
  while (bytes.readUInt32LE(offset) === 0x04034b50) {
    assert.equal(bytes.readUInt16LE(offset + 8), 0);
    const size = bytes.readUInt32LE(offset + 18);
    const nameEnd = offset + 30 + bytes.readUInt16LE(offset + 26);
    const name = bytes.toString("utf8", offset + 30, nameEnd);
    assert.ok(!files.has(name), "Repeated entry " + name);
    const start = nameEnd + bytes.readUInt16LE(offset + 28);
    files.set(name, bytes.subarray(start, start + size));
    offset = start + size;
  }
  assert.equal(bytes.readUInt32LE(offset), 0x02014b50);
  assert.equal(bytes.readUInt32LE(bytes.length - 22), 0x06054b50);
  assert.equal(bytes.readUInt16LE(bytes.length - 12), files.size);
  assert.ok(files.has("film.json"));
  return [...files].map(([name, buffer]) => file(name, buffer));
}

function settings(doc) {
  return {
    samples: doc.shutter_samples,
    angle: doc.shutter_deg,
    locked: doc.frame_locked ?? false,
    size: doc.size,
    children: Object.fromEntries(
      Object.entries(doc.compositions ?? {}).map(([id, child]) => [id, settings(child)]),
    ),
  };
}

const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM,
  headless: true,
  args: gpu ? [] : ["--disable-gpu"],
});
const page = await browser.newPage({ viewport: { width: 1140, height: 760 } });
const folder = mkdtempSync(join(tmpdir(), "ironshot-shutter-"));
const errors = [];
page.on("pageerror", (error) => errors.push(error.message));
page.on("console", (event) => {
  if (event.type() === "error") errors.push(event.text());
});
page.setDefaultTimeout(30000);

async function filmPanel() {
  if (!(await page.isVisible("#openProject"))) await page.click("#studio summary");
  if (!(await page.isVisible("#openFilm"))) await page.click("#filmToggle");
}
async function download(selector) {
  const [item] = await Promise.all([page.waitForEvent("download"), page.click(selector)]);
  return readFileSync(await item.path());
}
const waitForFrame = (frame) =>
  page.waitForFunction((n) => Number(document.getElementById("frame").value) === n, frame);

async function open(files, expected, length, playhead) {
  // Start in a clean document on each pass. Sequence state and active
  // shutter settings must come from the files in this chooser alone.
  await page.goto(url);
  await page.waitForSelector("body[data-ready=true]");
  await filmPanel();
  // Compare the native rasterizer with its browser counterpart. A fresh
  // WebGPU session may otherwise default to path tracing each tap.
  if (await page.isEnabled("#quality")) await page.selectOption("#quality", "0");
  const chooser = page.waitForEvent("filechooser");
  await page.click(playhead == null ? "#openFilm" : "#openProject");
  await (await chooser).setFiles(files);
  await page.waitForFunction(
    () =>
      document.querySelector("#strip button") ||
      document.getElementById("notice").textContent.includes("Could not open project"),
  );
  assert.ok(await page.locator("#strip button").count(), await page.textContent("#notice"));
  await waitForFrame(playhead ?? 0);
  assert.equal(await page.getAttribute("body", "data-backend"), gpu ? "gpu" : "cpu");
  assert.equal(await page.getAttribute("#programMode", "aria-pressed"), "true");
  assert.equal(await page.getAttribute("#seek", "max"), String(length - 1));
  await filmPanel();
  assert.equal(Number(await page.inputValue("#shutterSamples")), expected.samples);
  assert.equal(Number(await page.inputValue("#shutterAngle")), expected.angle);
  await page.selectOption("#format", "png");
  await page.selectOption("#resolution", "0");
  await page.click("#studio summary");
}

function measure(a, b) {
  return JSON.parse(run("measure", a, b)).difference;
}

async function test(scene, length) {
  const model = scene === "model";
  const paths = model ? modelFixture(folder) : [join(fixtures, scene + ".json")];
  if (scene === "linked") paths.push(join(fixtures, "child.json"));
  const input = paths[0];
  const native = join(folder, scene + "-native.json");
  const frames = join(folder, scene);
  run("project", "convert", input, "-o", native);
  const expected = settings(JSON.parse(readFileSync(native)));
  run("project", "render", input, "-o", frames);
  const images = readdirSync(frames)
    .filter((name) => /^f\d+\.png$/.test(name))
    .sort();
  assert.equal(images.length, length, scene);
  const sharp = join(folder, "sharp");
  if (model) run("project", "render", input, "--shutter", "1", "-o", sharp);

  const captured = new Map();
  let peak = 0,
    mae = 0,
    alpha = 0;
  const seek = async (n) => {
    await page.locator("#seek").fill(String(n));
    await waitForFrame(n);
  };
  const compare = async (label, files, playhead) => {
    try {
      await open(files, expected, length, playhead);
    } catch (error) {
      throw new Error("Opening " + scene + " " + label, { cause: error });
    }
    for (let n = length - 1; n >= 0; n--) {
      await seek(n);
      const png = await download("#export");
      // Identical bytes already passed the independent CLI measurement.
      if (captured.get(n)?.equals(png)) continue;
      const saved = join(folder, "browser.png");
      const reference = join(frames, images[n]);
      writeFileSync(saved, png);
      const d = measure(reference, saved);
      const reason = scene + " " + label + " frame " + n + " " + JSON.stringify(d);
      // measure uses premultiplied RGB and compares alpha separately. Allow
      // for canvas conversion of partially covered colors when saving PNG.
      if (!model) {
        assert.ok(d.peak <= 2 && d.mae < 0.5 && d.alpha_mae < 0.5, reason);
      } else {
        // GPU and CPU lighting can differ. The bracket silhouette must
        // follow the CLI exposure closely, including both halves at the cut.
        const unblurred = measure(reference, join(sharp, images[n]));
        assert.ok(unblurred.alpha_mae > 2, "Model fixture lacks motion at frame " + n);
        assert.ok(d.alpha_mae < 0.4 * unblurred.alpha_mae && d.mae < (gpu ? 6 : 3), reason);
      }
      peak = Math.max(peak, d.peak);
      mae = Math.max(mae, d.mae);
      alpha = Math.max(alpha, d.alpha_mae);
      captured.set(n, png);
    }
  };

  await compare("original", paths.map(local));
  const resume = Math.floor(length / 2);
  await seek(resume);
  await filmPanel();
  const project = await download("#saveProject");
  assert.equal(project.subarray(0, 8).toString(), "IRONSHOT");
  await compare("restored", [file("sequence.ironshot", project)], resume);

  // Save from the restored project so even a lost child shutter is visible.
  await filmPanel();
  const json = await download("#saveFilm");
  assert.deepEqual(settings(JSON.parse(json)), expected, scene + " native settings");
  await filmPanel();
  const archive = unpack(await download("#saveBundle"));
  const manifest = archive.find((entry) => entry.name === "film.json");
  assert.deepEqual(settings(JSON.parse(manifest.buffer)), expected, scene + " ZIP settings");
  if (model)
    assert.deepEqual(
      archive.find((entry) => entry.name === "bracket.obj")?.buffer,
      readFileSync(paths[1]),
    );
  await compare("native", [file("film.json", json), ...(model ? [local(paths[1])] : [])]);
  await compare("ZIP", archive);
  assert.deepEqual(errors, []);
  console.log(scene, length, "frames across four imports, maximum errors", { peak, mae, alpha });
}

try {
  if (!gpu)
    await page.addInitScript(() => Object.defineProperty(navigator, "gpu", { value: undefined }));
  for (const scene of ["overlap", "cuts", "vector", "child"]) await test(scene, 6);
  for (const scene of ["linked", "dissolve", "model"]) await test(scene, 8);
} catch (error) {
  console.error(await page.locator("#notice").allTextContents(), errors, error.stderr ?? error);
  throw error;
} finally {
  await browser.close();
  rmSync(folder, { recursive: true, force: true });
}
