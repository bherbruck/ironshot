// node web/tests/mixed-rate.mjs /path/to/ironshot dist/ironshot.html
// Requires ffmpeg with libvpx-vp9, ffprobe, playwright-core and Chromium.
// Set CHROMIUM to use an installed browser.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { chromium } from "playwright-core";

const cli = resolve(process.argv[2]);
const viewer = process.argv[3] ?? "dist/ironshot.html";
const url = /^https?:/.test(viewer) ? viewer : pathToFileURL(resolve(viewer)).href;
const folder = mkdtempSync(join(tmpdir(), "ironshot-mixed-rate-"));
const run = (exe, args, input) => execFileSync(exe, args, { cwd: folder, input });
const size = [96, 48];
const movie = "high-speed.webm";
const colors = [
  [224, 48, 64],
  [48, 224, 80],
  [32, 64, 208],
  [240, 208, 32],
  [216, 48, 208],
  [32, 208, 216],
  [80, 80, 80],
  [224, 224, 224],
];

// Each project frame advances half a 24 Hz interval, exactly one 48 Hz
// source frame. The reverse cut starts at project frame 2 in the media.
const clip = { src: "fast", track: 0, duration: 4, audio: false };
const doc = {
  version: 1,
  size,
  rate: "24",
  // Keep the ordinary time source independent of picture-index probing.
  media: { fast: movie, ordinal: movie },
  clips: [
    { ...clip, id: "forward", at: 0, in: 0, clock: "time", speed: "1/2" },
    { ...clip, id: "reverse", at: 4, in: 2, clock: "time", speed: "-1/2" },
    { ...clip, src: "ordinal", id: "pictures", at: 8, in: 0, clock: "pictures" },
  ],
};
const expected = [0, 1, 2, 3, 4, 3, 2, 1, 0, 1, 2, 3];

function fixture() {
  const bytes = Buffer.concat(
    colors.map((rgb) => Buffer.alloc(size[0] * size[1] * 3, Buffer.from(rgb))),
  );
  run(
    "ffmpeg",
    [
      "-v",
      "error",
      "-f",
      "rawvideo",
      "-pix_fmt",
      "rgb24",
      "-s",
      size.join("x"),
      "-framerate",
      "48",
      "-i",
      "pipe:0",
      "-c:v",
      "libvpx-vp9",
      "-threads",
      "1",
      "-lossless",
      "1",
      "-g",
      "1",
      "-pix_fmt",
      "yuv420p",
      movie,
    ],
    bytes,
  );
  const { frames } = JSON.parse(
    run("ffprobe", [
      "-v",
      "error",
      "-select_streams",
      "v:0",
      "-show_entries",
      "frame=pts_time",
      "-of",
      "json",
      movie,
    ]),
  );
  assert.equal(frames.length, colors.length);
  for (const [i, { pts_time }] of frames.entries())
    assert.ok(Math.abs(Number(pts_time) - i / 48) < 0.00051, "Unexpected WebM PTS at " + i);
  writeFileSync(join(folder, "edit.json"), JSON.stringify(doc));
}

// The authored RGB seeds are the oracle. The same off-by-one error in
// both renderers must still fail. Allow only YUV conversion rounding.
function check(png, frame, label) {
  const rgba = run(
    "ffmpeg",
    ["-v", "error", "-i", "pipe:0", "-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"],
    png,
  );
  assert.equal(rgba.length, size[0] * size[1] * 4);
  const source = expected[frame];
  const rgb = colors[source];
  let peak = 0;
  for (let i = 0; i < rgba.length; i += 4) {
    assert.equal(rgba[i + 3], 255);
    for (let c = 0; c < 3; c++) peak = Math.max(peak, Math.abs(rgba[i + c] - rgb[c]));
  }
  const actual = [...rgba.subarray(0, 3)];
  assert.ok(
    peak <= 5,
    `${label} frame ${frame} expected source ${source} RGB ${rgb}, got ${actual}, peak error ${peak}`,
  );
}

function native(name, output) {
  run(cli, ["project", "render", name, "-o", output]);
  const dir = join(folder, output);
  const frames = readdirSync(dir)
    .filter((f) => /^f\d+\.png$/.test(f))
    .sort();
  assert.equal(frames.length, expected.length);
  for (const [i, file] of frames.entries()) check(readFileSync(join(dir, file)), i, output);
}

async function browserTest(browser) {
  const page = await browser.newPage({ viewport: { width: 1140, height: 760 } });
  await page.addInitScript(() => Object.defineProperty(navigator, "gpu", { value: undefined }));
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  async function download(selector) {
    const [file] = await Promise.all([page.waitForEvent("download"), page.click(selector)]);
    return readFileSync(await file.path());
  }
  async function panel() {
    if (!(await page.isVisible("#openProject"))) await page.click("#studio summary");
    if (!(await page.isVisible("#openFilm"))) await page.click("#filmToggle");
  }
  for (const name of ["edit.json", "converted.json"]) {
    await page.goto(url);
    await page.waitForSelector("body[data-ready=true]");
    await page.setInputFiles("#filmFiles", [join(folder, name), join(folder, movie)]);
    await page.waitForFunction(
      () =>
        document.querySelector("#strip button") ||
        document.getElementById("notice").textContent.includes("Could not open project"),
    );
    assert.equal(
      await page.locator("#strip button").count(),
      doc.clips.length,
      await page.textContent("#notice"),
    );
    assert.equal(await page.getAttribute("#programMode", "aria-pressed"), "true");
    assert.equal(await page.getAttribute("#seek", "max"), String(expected.length - 1));
    await panel();
    await page.selectOption("#format", "png");
    await page.selectOption("#resolution", "0");
    await page.click("#studio summary");
    // Seek across cuts and revisit zero to catch stale decoder state.
    for (const frame of [3, 0, 7, 2, 10, 6, 1, 5, 9, 4, 8, 11, 0]) {
      await page.locator("#seek").fill(String(frame));
      await page.waitForFunction(
        (n) => Number(document.getElementById("frame").value) === n,
        frame,
      );
      check(await download("#export"), frame, "browser " + name);
    }
    if (name === "edit.json") {
      await panel();
      writeFileSync(join(folder, "viewer.json"), await download("#saveFilm"));
      native("viewer.json", "browser-export");
    }
  }
  assert.deepEqual(errors, []);
}

let browser;
try {
  fixture();
  native("edit.json", "native");
  run(cli, ["project", "convert", "edit.json", "-o", "converted.json"]);
  browser = await chromium.launch({
    executablePath: process.env.CHROMIUM,
    args: ["--disable-gpu"],
  });
  await browserTest(browser);
  console.log("48 fps on 24 fps, native and browser round trips matched source ordinals", expected);
} finally {
  await browser?.close();
  rmSync(folder, { recursive: true, force: true });
}
