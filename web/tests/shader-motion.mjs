// node web/tests/shader-motion.mjs /path/to/ironshot [dist/ironshot.html] [examples/flux.glb]
// Requires playwright-core. CHROMIUM selects an installed browser.
// CPU_ONLY=1 skips WebGPU. REQUIRE_GPU=1 requires both renderers.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { chromium } from "playwright-core";

const cli = resolve(process.argv[2]);
const viewer = process.argv[3] ?? "dist/ironshot.html";
const url = /^https?:/.test(viewer)
  ? viewer
  : pathToFileURL(resolve(viewer)).href;
const fixture =
  process.argv[4] ??
  [
    new URL("../../examples/flux.glb", import.meta.url),
    "examples/flux.glb",
    "outputs/ironshot/examples/flux.glb",
  ].find((path) => existsSync(path));
assert.ok(fixture, "Provide the animated examples/flux.glb material fixture.");
const original = readFileSync(fixture);
const cpuOnly = process.env.CPU_ONLY === "1";
const frame = 72;
const seconds = frame / 24;
const replacement = 0.625;

function parse(bytes) {
  assert.equal(bytes.toString("ascii", 0, 4), "glTF");
  assert.equal(bytes.readUInt32LE(4), 2);
  assert.equal(bytes.readUInt32LE(8), bytes.length);
  const end = 20 + bytes.readUInt32LE(12);
  const json = JSON.parse(bytes.toString("utf8", 20, end));
  const material = json.materials.find(
    (m) => m.extras?.ironshot_shader?.animation?.clip === 0,
  );
  assert.ok(material, "Expected a material animated on clip 0");
  const graph = material.extras.ironshot_shader;
  const { tracks, duration } = graph.animation;
  assert.equal(duration, 6);
  assert.ok(
    tracks.some((t) => t.path.startsWith("nodes.4.stops.")),
    "Animated ramp colors",
  );
  const location = tracks.find((t) =>
    ["nodes.1.location", "nodes.1.location.0"].includes(t.path),
  );
  assert.ok(location, "Animated Mapping location");
  return { json, tracks, location, tail: bytes.subarray(end) };
}

// Keep mesh animation, camera, textures and node graph identical. Holding
// only the shader keys prevents a rotating mesh alone from passing the test.
function heldMaterial(bytes, time) {
  const { json, tracks, tail } = parse(bytes);
  for (const track of tracks) {
    const held = track.keys.find(([t]) => t === time);
    assert.ok(held, "Missing authored key for " + track.path + " at " + time);
    for (const key of track.keys) key[1] = held[1];
  }
  return repack(bytes, json, tail);
}

function repack(bytes, json, tail) {
  const text = Buffer.from(JSON.stringify(json));
  const chunk = Buffer.concat([
    text,
    Buffer.alloc((4 - (text.length % 4)) % 4, 0x20),
  ]);
  const glb = Buffer.concat([bytes.subarray(0, 20), chunk, tail]);
  glb.writeUInt32LE(glb.length, 8);
  glb.writeUInt32LE(chunk.length, 12);
  return glb;
}

function checkEdit(bytes) {
  const before = parse(original),
    after = parse(bytes);
  assert.deepEqual(
    after.tail,
    before.tail,
    "Geometry and animation buffers must be unchanged",
  );
  assert.deepEqual(after.json.animations, before.json.animations);
  const key = after.location.keys.find(([t]) => t === seconds);
  assert.ok(key, "Missing saved location key");
  assert.equal(Array.isArray(key[1]) ? key[1][0] : key[1], replacement);
  const others = (track) => track.keys.filter(([t]) => t !== seconds);
  assert.deepEqual(
    others(after.location),
    others(before.location),
    "An unrelated key changed",
  );
  const ramps = ({ tracks }) =>
    tracks.filter((t) => t.path.startsWith("nodes.4.stops."));
  assert.deepEqual(ramps(after), ramps(before), "Ramp animation was lost");
}

const initialMaterial = heldMaterial(original, 0);
const targetMaterial = heldMaterial(original, seconds);
const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM,
  args: cpuOnly ? ["--disable-gpu"] : [],
});
const out = mkdtempSync(join(tmpdir(), "ironshot-shader-motion-"));
const page = await browser.newPage({ viewport: { width: 1140, height: 760 } });
page.setDefaultTimeout(90000);
const errors = [];
page.on("pageerror", (error) => errors.push(error.message));
const measure = (a, b) =>
  JSON.parse(
    execFileSync(cli, ["measure", a, b], { cwd: out, encoding: "utf8" }),
  ).difference;
async function save(selector, name) {
  const [item] = await Promise.all([
    page.waitForEvent("download"),
    page.click(selector),
  ]);
  await item.saveAs(join(out, name));
  return name;
}
async function studio(visible = true) {
  if ((await page.isVisible("#saveProject")) !== visible)
    await page.click("#studio summary");
}
async function open(name, buffer, animated = true) {
  await page.setInputFiles("#file", {
    name,
    buffer,
    mimeType: "model/gltf-binary",
  });
  await page.waitForFunction(
    (label) =>
      document.querySelector("#scene").selectedOptions[0]?.textContent ===
        label || !document.querySelector("#notice").hidden,
    name,
  );
  assert.equal(
    await page.textContent("#scene option:checked"),
    name,
    await page.textContent("#notice"),
  );
  assert.equal(await page.inputValue("#clip"), animated ? "0" : "");
  assert.equal(
    await page.getAttribute("#seek", "max"),
    animated ? "144" : "191",
  );
  await studio();
  await page.selectOption("#gltfCamera", "0");
  await page.selectOption("#format", "png");
  await page.selectOption("#resolution", "0");
  if (await page.isEnabled("#quality"))
    await page.selectOption("#quality", "0");
  await studio(false);
}
async function capture(backend, n, label) {
  await studio(false);
  await page.locator("#seek").fill(String(n));
  await page.waitForFunction(
    (i) => Number(document.querySelector("#frame").value) === i,
    n,
  );
  assert.equal(Number(await page.inputValue("#elapsed")), n / 24);
  const file = await save("#export", backend + "-" + label + ".png");
  assert.equal(
    await page.getAttribute("body", "data-backend"),
    backend,
    "Unexpected renderer fallback",
  );
  return file;
}
async function mapping() {
  await studio();
  await page.click("#shaderEdit");
  await page.waitForSelector("#shaderDialog[open]");
  const { location } = parse(original);
  await page.selectOption("#shaderNode", "1");
  await page.selectOption("#shaderSocket", location.path);
  await page.selectOption("#shaderKeys", "0");
  await page.waitForFunction(
    () => Number(document.querySelector("#frame").value) === 0,
  );
  await page.fill("#shaderTime", String(seconds));
  await page.press("#shaderTime", "Tab");
  await page.waitForFunction(
    (n) => Number(document.querySelector("#frame").value) === n,
    frame,
  );
  assert.equal(await page.inputValue("#shaderKeys"), String(seconds));
  return page.getByLabel("Location X", { exact: true });
}

async function run(backend) {
  await page.selectOption("#backend", backend);
  await open("held.glb", initialMaterial);
  const start = await capture(backend, 0, "start");
  const frozen = await capture(backend, frame, "frozen");
  const pose = measure(start, frozen);
  assert.ok(
    pose.changed_pixels > 1000,
    "The dial should rotate with fixed material keys",
  );

  await open("target.glb", targetMaterial);
  const expected = await capture(backend, frame, "target");
  await open("flux.glb", original);
  const live = await capture(backend, frame, "live");
  assert.equal(
    measure(expected, live).changed_pixels,
    0,
    "Seek missed the authored material keys",
  );
  const animated = measure(live, frozen);
  assert.ok(
    animated.changed_pixels > 1000 && animated.mae > 0.05,
    "Shader keys did not affect the same pose " + JSON.stringify(animated),
  );
  const back = await capture(backend, 0, "back");
  assert.equal(
    measure(start, back).changed_pixels,
    0,
    "Initial shader pose did not return",
  );
  const again = await capture(backend, frame, "again");
  assert.equal(
    measure(live, again).changed_pixels,
    0,
    "Repeated seek changed the shader pose",
  );

  const location = await mapping();
  assert.notEqual(Number(await location.inputValue()), replacement);
  await location.fill(String(replacement));
  await location.press("Tab");
  await page.click("#shaderKeyAdd");
  await save("#shaderDownload", backend + "-edited.glb");
  await page.waitForSelector("#shaderDialog", { state: "hidden" });
  const bytes = readFileSync(join(out, backend + "-edited.glb"));
  checkEdit(bytes);
  assert.equal(await page.inputValue("#clip"), "0");
  assert.equal(await page.inputValue("#gltfCamera"), "0");
  const edited = await capture(backend, frame, "edited");
  const changed = measure(live, edited);
  assert.ok(
    changed.changed_pixels > 1000,
    "Edited shader did not affect the keyed frame " + JSON.stringify(changed),
  );

  await open("reopened.glb", bytes);
  const untouched = await capture(backend, 0, "untouched");
  assert.equal(
    measure(start, untouched).changed_pixels,
    0,
    "Key edit altered the start pose",
  );
  const restored = await capture(backend, frame, "restored");
  assert.equal(
    measure(edited, restored).changed_pixels,
    0,
    "GLB roundtrip changed the keyed frame",
  );
  const persisted = await mapping();
  assert.equal(Number(await persisted.inputValue()), replacement);
  await page.keyboard.press("Escape");
  await studio(false);
  console.log(
    backend,
    "shader motion",
    animated.changed_pixels,
    "pixels, key edit",
    changed.changed_pixels,
    "pixels, GLB restored exactly",
  );
}

// Start with a truly static GLB. The first key introduces a virtual clip,
// and removing the last key restores the original turntable transport.
async function materialOnly() {
  const { json, tail } = parse(original);
  delete json.animations;
  for (const m of json.materials)
    if (m.extras?.ironshot_shader) delete m.extras.ironshot_shader.animation;
  await open("plain.glb", repack(original, json, tail), false);
  await page.locator("#seek").fill("48");
  for (const add of [true, false]) {
    await studio();
    await page.click("#shaderEdit");
    if (add) await page.click("#shaderMotion summary");
    await page.selectOption("#shaderNode", "1");
    await page.selectOption("#shaderSocket", "nodes.1.location");
    assert.equal(Number(await page.inputValue("#shaderTime")), 2);
    await page.click(add ? "#shaderKeyAdd" : "#shaderKeyRemove");
    await page.click("#shaderApply");
    await page.waitForSelector("#shaderDialog", {
      state: "hidden",
      timeout: 5000,
    });
    assert.equal(await page.inputValue("#clip"), add ? "0" : "");
    assert.equal(await page.getAttribute("#seek", "max"), add ? "192" : "191");
    assert.equal(Number(await page.inputValue("#seek")), 48);
  }
  console.log("Material-only clip created and removed with playhead intact");
}

try {
  if (cpuOnly)
    await page.addInitScript(() =>
      Object.defineProperty(navigator, "gpu", { value: undefined }),
    );
  await page.goto(url);
  await page.waitForSelector("body[data-ready=true]");
  const active = await page.getAttribute("body", "data-backend");
  if (process.env.REQUIRE_GPU === "1")
    assert.equal(active, "gpu", "Expected WebGPU at startup");
  if (active === "gpu") await run("gpu");
  await run("cpu");
  await materialOnly();
  assert.deepEqual(errors, []);
} catch (error) {
  console.error(
    await page.locator("#notice, #shaderStatus").allTextContents(),
    errors,
  );
  throw error;
} finally {
  await browser.close();
  rmSync(out, { recursive: true, force: true });
}
