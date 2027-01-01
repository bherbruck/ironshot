// node web/tests/shader.mjs path/to/ironshot [viewer URL or path] [output directory]
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, mkdirSync, rmSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { chromium } from "playwright-core";

const cli = resolve(process.argv[2]);
const viewer = process.argv[3] ?? "dist/ironshot.html";
const base = /^https?:/.test(viewer)
  ? viewer
  : pathToFileURL(resolve(viewer)).href;
const out = process.argv[4]
  ? resolve(process.argv[4])
  : mkdtempSync(join(tmpdir(), "ironshot-shader-"));
mkdirSync(out, { recursive: true });
const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM,
  args: process.env.CPU_ONLY ? ["--disable-gpu"] : [],
});
const page = await browser.newPage({ viewport: { width: 1260, height: 880 } });
const errors = [];
page.on("pageerror", (e) => errors.push(e.message));
const run = (...args) =>
  JSON.parse(execFileSync(cli, args, { cwd: out, encoding: "utf8" }));
async function save(key, name) {
  const [item] = await Promise.all([
    page.waitForEvent("download", { timeout: 90000 }),
    page.click(key),
  ]);
  await item.saveAs(join(out, name));
}
async function studio(show = true) {
  if ((await page.isVisible("#saveProject")) !== show)
    await page.click("#studio summary");
}
async function still(file) {
  await studio(false);
  await save("#export", file);
}
async function openGraph() {
  await studio();
  await page.click("#shaderEdit");
  await page.waitForSelector("#shaderDialog[open]");
}
async function commit(button) {
  await page.click(button);
  await page.waitForFunction(
    () =>
      !document.querySelector("#shaderDialog").open ||
      document.querySelector("#shaderStatus").getAttribute("role") === "alert",
  );
  assert.ok(
    !(await page.isVisible("#shaderDialog")),
    await page.textContent("#shaderStatus"),
  );
}
try {
  await page.goto(base + "#patina");
  await page.waitForSelector("body[data-ready=true]");
  if (process.env.CPU_ONLY)
    assert.equal(await page.getAttribute("body", "data-backend"), "cpu");
  else if (process.env.REQUIRE_GPU)
    assert.equal(await page.getAttribute("body", "data-backend"), "gpu");
  assert.equal(await page.inputValue("#gltfCamera"), "0");
  assert.equal(await page.inputValue("#scene"), "local");
  await studio();
  if (await page.isEnabled("#quality"))
    await page.selectOption("#quality", "0");
  await page.selectOption("#resolution", "0");
  await save("#saveProject", "patina.ironshot");
  await still("original.png");
  await openGraph();
  assert.equal(await page.inputValue("#shaderNode"), "4");
  const enamel = page.getByLabel("Stop 2 hex color");
  const original = await enamel.inputValue();
  await enamel.fill("#c34415");
  await commit("#shaderApply");
  assert.equal(await page.inputValue("#gltfCamera"), "0");
  await still("edited.png");
  const changed = run("measure", "original.png", "edited.png").difference;
  assert.ok(changed.changed_pixels > 10000, JSON.stringify(changed));
  await studio();
  await save("#saveProject", "copper.ironshot");
  await openGraph();
  assert.equal(await enamel.inputValue(), "#c34415");
  await commit("#shaderUndo");
  await still("restored.png");
  assert.equal(
    run("measure", "original.png", "restored.png").difference.changed_pixels,
    0,
  );
  await openGraph();
  assert.equal(await enamel.inputValue(), original);
  await page.keyboard.press("Escape");
  await page.setInputFiles("#projectFile", join(out, "copper.ironshot"));
  await page.waitForFunction(() =>
    document.getElementById("notice").textContent.includes("Project opened"),
  );
  await still("reopened.png");
  assert.equal(
    run("measure", "edited.png", "reopened.png").difference.changed_pixels,
    0,
  );
  await openGraph();
  await save("#shaderDownload", "copper.glb");
  assert.equal(
    readFileSync(join(out, "copper.glb")).toString("ascii", 0, 4),
    "glTF",
  );
  // This UV lies on the segment leading into the edited second stop.
  const sample = run(
    "shader",
    "copper.glb",
    "--material",
    "Patina",
    "--uv",
    "0.1",
    "0.25",
  );
  assert.ok(
    sample.base_color[0] > 0.4 && sample.base_color[1] < 0.06,
    JSON.stringify(sample),
  );
  await page.setViewportSize({ width: 390, height: 844 });
  await openGraph();
  assert.ok(
    await page
      .locator("#shaderDialog")
      .evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
  );
  if (process.argv[4]) await page.screenshot({ path: join(out, "mobile.png") });
  assert.deepEqual(errors, []);
  console.log(
    "Patina edit, undo, project restore and Rust GLB re-import passed",
    changed.changed_pixels,
  );
} finally {
  await browser.close();
  if (!process.argv[4]) rmSync(out, { recursive: true, force: true });
}
