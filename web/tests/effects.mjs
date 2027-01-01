import { chromium } from "playwright-core";
import { mkdtempSync, writeFileSync, rmSync } from "node:fs";
import { resolve, join } from "node:path";
import { tmpdir } from "node:os";
import { pathToFileURL } from "node:url";
import { execFileSync } from "node:child_process";
import assert from "node:assert/strict";
const cli = resolve(process.argv[2]);
const path = process.argv[3] ?? "dist/ironshot.html";
const url = path.startsWith("http") ? path : pathToFileURL(resolve(path)).href;
const effects = [
  { type: "invert" },
  { type: "grade", stops: 1.2 },
  { type: "lut", src: "look", space: "srgb" },
  { type: "light_wrap", strength: 0.7, radius: 9, edge_width: 6, only_lighten: false },
  { type: "hsl_secondary", matte: true },
  { type: "chroma_key", tolerance: 0.35 },
  { type: "luma_key", level: 0.7 },
  { type: "matte_cleanup", choke: -1.5, feather: 2 },
  { type: "mask", shape: "ellipse", center_x: 63, center_y: 48, half_width: 40, half_height: 28 },
  { type: "frame", radius: 12, shadow_alpha: 0.4 },
  {
    type: "corner_pin",
    corners: [
      [7, 9],
      [115, 2],
      [105, 79],
      [10, 85],
    ],
  },
  { type: "blur", radius: 4 },
  { type: "directional_blur", length: 7, angle: 32 },
  { type: "drop_shadow", radius: 4, dx: 4, dy: 6, opacity: 0.8 },
  { type: "glow", radius: 4, intensity: 1.5, threshold: 0.2 },
  { type: "film_grain", amount: 0.4, seed: 73 },
  { type: "fractal_noise", scale_x: 20, scale_y: 40, amount: 0.7 },
  { type: "turbulent_displace", dx: 12, dy: 6 },
];
const project = {
  version: 1,
  size: [128, 96],
  rate: "24",
  media: {
    bg: { type: "gradient", from: "#263872", to: "#D45B02", angle: 32 },
    front: { type: "gradient", from: "#00FF00", to: "#F9029B", angle: 0 },
    look: "look.cube",
  },
  clips: [
    { id: "base", src: "bg", at: 0, in: 0, duration: effects.length, track: 0 },
    ...effects.map((fx, at) => ({
      id: fx.type,
      track: 1,
      at,
      in: 0,
      duration: 1,
      src: "front",
      rect: [16, 12, 96, 72],
      effects: [fx],
    })),
  ],
};
const cube = "LUT_3D_SIZE 2\n1 1 1\n0 1 1\n1 0 1\n0 0 1\n1 1 0\n0 1 0\n1 0 0\n0 0 0\n";
const folder = mkdtempSync(join(tmpdir(), "ironshot-fx-"));
const file = join(folder, "check.json");
writeFileSync(file, JSON.stringify(project));
writeFileSync(join(folder, "look.cube"), cube);
const run = (...args) =>
  execFileSync(cli, args, { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM,
  args: ["--disable-gpu"],
});
const page = await browser.newPage();
try {
  await page.goto(url);
  await page.waitForSelector("body[data-ready=true]");
  run("project", "validate", file);
  await page.setInputFiles("#filmFiles", [file, join(folder, "look.cube")]);
  await page.waitForFunction(() => document.querySelectorAll("#strip button").length === 19);
  await page.click("#studio summary");
  await page.selectOption("#resolution", "0");
  await page.selectOption("#format", "png");
  await page.click("#studio summary");
  for (const [n, fx] of effects.entries()) {
    const image = join(folder, "native.png"),
      exported = join(folder, "browser.png");
    run("project", "still", file, "--at", String(n), "-o", image);
    await page.locator("#seek").fill(String(n));
    await page.waitForFunction((n) => Number(document.getElementById("frame").value) === n, n);
    const [download] = await Promise.all([page.waitForEvent("download"), page.click("#export")]);
    await download.saveAs(exported);
    const { difference: d } = JSON.parse(run("measure", image, exported));
    console.log(fx.type, d.mae.toFixed(3), d.peak);
    assert(d.mae < 1, fx.type);
  }
} catch (e) {
  console.error(await page.textContent("#notice"), e.stderr ?? e);
  throw e;
} finally {
  await browser.close();
  rmSync(folder, { recursive: true, force: true });
}
