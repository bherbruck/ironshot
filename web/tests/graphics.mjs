// Exercise the editor through its file pickers and downloads. The reference
// comes from the native CLI and never passes through the viewer's renderer.
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { chromium } from "playwright-core";

const args = process.argv.slice(2);
const graphicsOnly = args.includes("--graphics-only");
const compare = args.includes("--compare");
assert.ok(!(graphicsOnly && compare), "Reference comparisons require the original H.264 plate.");
const input = args.find((arg) => !arg.startsWith("--")) ?? "target/viewer/index.html";
const source = /^https?:/.test(input) ? new URL(input).href : pathToFileURL(resolve(input)).href;
const repo = [
  new URL("../../", import.meta.url),
  pathToFileURL(resolve(".") + "/"),
  pathToFileURL(resolve("outputs", "ironshot") + "/"),
].find((url) => existsSync(new URL("examples/bloodshot/coating.json", url)));
assert.ok(repo, "Run from the Ironshot checkout with examples/bloodshot and docs/compare.");
const fixture = (path) => readFile(new URL(path, repo));
const reference = (await fixture("docs/compare/title-frame26.png")).toString("base64");
const film = {
  name: "coating.json",
  mimeType: "application/json",
  buffer: await fixture("examples/bloodshot/coating.json"),
};
const assets = [];
const edit = JSON.parse(film.buffer);
if (graphicsOnly) {
  // Keep every layer, including the group and its animated children, in place.
  edit.media.hub = edit.media.ink;
  delete edit.clips.find((clip) => clip.src === "hub").audio;
  film.buffer = Buffer.from(JSON.stringify(edit));
  console.log("Graphics only. Replacing the H.264 plate with a solid and omitting RGB checks.");
} else {
  assets.push({
    name: "coated.mp4",
    mimeType: "video/mp4",
    buffer: await fixture("examples/bloodshot/coated.mp4"),
  });
}

// Decode PNGs in a separate canvas. A good whole-frame average can hide a
// dropped title on a mostly dark background, so compare the glyph shapes too.
async function measure([actual, expected]) {
  const pixels = async (encoded) => {
    const image = new Image();
    image.src = "data:image/png;base64," + encoded;
    await image.decode();
    if (image.naturalWidth !== 960 || image.naturalHeight !== 540)
      throw Error("Expected a 960 × 540 project canvas.");
    const ctx = new OffscreenCanvas(960, 540).getContext("2d");
    ctx.drawImage(image, 0, 0);
    return ctx.getImageData(0, 0, 960, 540).data;
  };
  const [a, b] = await Promise.all([pixels(actual), pixels(expected)]);
  const white = (data, i) => Math.min(data[i], data[i + 1], data[i + 2]) > 165;
  const orange = (data, i) => data[i] > 180 && data[i + 1] < 185 && data[i + 2] < 135;
  let abs = 0,
    squared = 0,
    shared = 0,
    union = 0,
    title = 0,
    progress = 0,
    target = 0;
  for (let y = 0; y < 540; y++) {
    for (let x = 0; x < 960; x++) {
      const i = (y * 960 + x) * 4;
      if (a[i + 3] !== 255) throw Error("The solid background should be opaque.");
      for (let c = 0; c < 3; c++) {
        const d = a[i + c] - b[i + c];
        abs += Math.abs(d);
        squared += d * d;
      }
      if (x >= 52 && x < 422 && y >= 174 && y < 288) {
        const found = white(a, i),
          wanted = white(b, i);
        if (found) title++;
        if (found && wanted) shared++;
        if (found || wanted) union++;
      }
      if (x >= 56 && x < 904 && y >= 489 && y < 493) {
        if (orange(a, i)) progress++;
        if (orange(b, i)) target++;
      }
    }
  }
  const channels = 960 * 540 * 3;
  return {
    mae: abs / channels,
    rms: Math.sqrt(squared / channels),
    title,
    overlap: shared / union,
    progress,
    target,
  };
}

const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM,
  headless: true,
  args: ["--disable-gpu"],
});
try {
  const page = await browser.newPage({ viewport: { width: 1140, height: 760 } });
  page.setDefaultTimeout(20000);
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("console", (event) => {
    if (event.type() === "error") errors.push(event.text());
  });
  await page.addInitScript(() => Object.defineProperty(navigator, "gpu", { value: undefined }));
  const studio = async () => {
    if (!(await page.isVisible("#openProject"))) await page.click("#studio summary");
  };
  const filmPanel = async () => {
    await studio();
    if (!(await page.isVisible("#openFilm"))) await page.click("#filmToggle");
  };
  const download = async (id) => {
    const [file] = await Promise.all([
      page.waitForEvent("download", { timeout: 30000 }),
      page.click(id),
    ]);
    return readFile(await file.path());
  };
  const frame = (value) =>
    page.waitForFunction((n) => Number(document.getElementById("frame").value) === n, value);

  // A fresh document on each pass prevents a missing embedded movie or
  // discarded animation from being masked by the previously loaded edit.
  const open = async (files, project = false, count = 16) => {
    await page.goto(source);
    await page.waitForSelector("body[data-ready=true]");
    if (!graphicsOnly && !project) {
      const h264 = await page.evaluate(() =>
        document.createElement("video").canPlayType('video/mp4; codecs="avc1.42E01E"'),
      );
      assert.ok(h264, "Use CHROMIUM with H.264 support or run --graphics-only.");
    }
    if (project) await studio();
    else await filmPanel();
    const chooser = page.waitForEvent("filechooser");
    await page.click(project ? "#openProject" : "#openFilm");
    await (await chooser).setFiles(files);
    await page.waitForFunction(
      (n) => document.querySelectorAll("#strip button").length === n,
      count,
    );
    await frame(project ? 26 : 0);
    assert.equal(await page.inputValue("#filmFps"), "24");
    assert.equal(await page.getAttribute("#programMode", "aria-pressed"), "true");
    assert.match(await page.locator('#markers option[value="26"]').textContent(), /explode/);
  };
  const check = async (label, first = false) => {
    await studio();
    await page.selectOption("#format", "png");
    await page.selectOption("#resolution", "0");
    await page.click("#studio summary");
    const png = await download("#export");
    assert.equal(png.subarray(1, 4).toString(), "PNG");
    const stats = await page.evaluate(measure, [png.toString("base64"), reference]);
    if (first) {
      console.log(label, { title: stats.title, progress: stats.progress });
      assert.equal(stats.title, 0, "The title group should start hidden.");
      assert.equal(stats.progress, 0, "The progress path should start empty.");
      return;
    }
    console.log(label, stats);
    assert.ok(stats.title >= 6300, "The Thin film title is missing or incomplete.");
    assert.ok(stats.overlap >= 0.85, "Title mask differs from the CLI lettering.");
    assert.ok(
      stats.target > 0 && Math.abs(stats.progress - stats.target) <= 16,
      "Trimmed progress path differs from the CLI at frame 26.",
    );
    if (!graphicsOnly) {
      assert.ok(stats.mae <= 3, "Excessive mean RGB difference from the CLI.");
      assert.ok(stats.rms <= 11, "Excessive RMS difference from the CLI.");
    }
  };
  const explode = async () => {
    await page.selectOption("#markers", "26");
    await frame(26);
    assert.equal(await page.locator("#strip [data-live]").count(), 16);
  };

  try {
    await open([film, ...assets]);
    await check("v1 frame 0", true);
    if (compare) {
      const rows = [];
      for (const n of [0, 3, 6, 9, 14, 26, 72, 143]) {
        await page.locator("#seek").fill(String(n));
        await frame(n);
        const png = (await download("#export")).toString("base64");
        const row = { frame: n };
        for (const [label, suffix] of [
          ["CLI", ""],
          ["Bloodshot", "-bloodshot"],
        ]) {
          const ref = await fixture(`docs/compare/title-frame${n}${suffix}.png`);
          const { mae, rms } = await page.evaluate(measure, [png, ref.toString("base64")]);
          row[label + " MAE"] = mae.toFixed(4);
          row[label + " RMS"] = rms.toFixed(4);
          assert.ok(mae <= 3 && rms <= 11, `${label} mismatch at frame ${n}: ${mae}, ${rms}`);
        }
        rows.push(row);
      }
      console.table(rows);
    }
    await explode();
    await check("v1 @explode");

    await studio();
    const project = await download("#saveProject");
    assert.equal(project.subarray(0, 8).toString(), "IRONSHOT");
    if (!graphicsOnly) assert.ok(project.includes(assets[0].buffer), "Missing embedded movie.");
    await open(
      [{ name: "sequence.ironshot", mimeType: "application/octet-stream", buffer: project }],
      true,
    );
    await check("Restored project playhead");

    await filmPanel();
    const buffer = await download("#saveFilm");
    const native = JSON.parse(buffer);
    assert.deepEqual(native.size, [960, 540]);
    assert.deepEqual(native.markers, { explode: 26, seated: 72 });
    assert.equal(native.tracks.length, 16);
    assert.ok(native.tracks.every((track) => track.length === 1));
    assert.deepEqual(native.groups.title, edit.groups.title);
    const title = native.tracks[8][0];
    assert.equal(title.parent, "title");
    assert.equal(title.generator.text, "Thin film");
    assert.deepEqual(title.generator.animator, edit.media.titlecard.animator);
    assert.deepEqual(native.tracks[15][0].generator.trim_end, edit.media.time.trim_end);
    if (!graphicsOnly) assert.equal(native.tracks[1][0].plate, "coated.mp4");
    await open([{ name: "film.json", mimeType: "application/json", buffer }, ...assets]);
    await explode();
    await check("Reopened film.json @explode");
    await filmPanel();
    const bundled = await download("#saveBundle");
    for (const face of [
      "DejaVuSans.ttf",
      "DejaVuSans-Bold.ttf",
      "DejaVuSansMono.ttf",
      "LICENSE.txt",
    ])
      assert.ok(bundled.includes(await fixture("web/fonts/" + face)), "Missing bundled " + face);
    // Pair a hidden animated matte with an in-memory 3D LUT and a custom
    // font. This covers files that never need a browser decoder.
    const lut = Buffer.from(
      "LUT_3D_SIZE 2\n1 1 1\n0 1 1\n1 0 1\n0 0 1\n1 1 0\n0 1 0\n1 0 0\n0 0 0\n",
    );
    const font = await fixture("web/fonts/DejaVuSansMono.ttf");
    const cut = {
      version: 1,
      size: [320, 180],
      rate: "24",
      markers: { explode: 26 },
      media: {
        dark: { type: "solid", color: "#000000" },
        red: { type: "solid", color: "#FF0000" },
        window: { type: "solid", color: "#FFFFFF" },
        label: { type: "text", text: "IRON", size: 28, color: "#FFFFFF", font: "label.ttf" },
        inverted: "invert.cube",
      },
      clips: ["dark", "red", "window", "label"].map((src, track) => ({
        src,
        id: src,
        track,
        at: 0,
        in: 0,
        duration: 48,
      })),
    };
    Object.assign(cut.clips[1], {
      matte: { clip: "window", mode: "luma" },
      blend: "add",
      effects: [{ type: "lut", space: "srgb", src: "inverted" }],
    });
    Object.assign(cut.clips[2], {
      rect: [16, 8, 32, 32],
      transform: {
        tx: [
          { at: 0, value: 0 },
          { at: 26, value: 32 },
        ],
      },
    });
    const local = (name, buffer) => ({ name, mimeType: "application/octet-stream", buffer });
    await open(
      [
        local("matte.json", Buffer.from(JSON.stringify(cut))),
        local("label.ttf", font),
        local("invert.cube", lut),
      ],
      false,
      4,
    );
    await page.selectOption("#markers", "26");
    await frame(26);
    const mask = async () => {
      await studio();
      await page.selectOption("#format", "png");
      await page.selectOption("#resolution", "0");
      await page.click("#studio summary");
      const encoded = await download("#export");
      const [before, inside, ink] = await page.evaluate(async (png) => {
        const image = new Image();
        image.src = "data:image/png;base64," + png;
        await image.decode();
        const canvas = document.createElement("canvas");
        canvas.width = image.width;
        canvas.height = image.height;
        const c = canvas.getContext("2d");
        c.drawImage(image, 0, 0);
        const sample = (x) => Array.from(c.getImageData(x, 24, 1, 1).data);
        return [
          sample(22),
          sample(66),
          c.getImageData(0, 56, 320, 68).data.filter((v, i) => i % 4 === 0 && v > 180).length,
        ];
      }, encoded.toString("base64"));
      assert.deepEqual(before, [0, 0, 0, 255]);
      assert.deepEqual(inside, [0, 255, 255, 255]);
      assert.ok(ink > 100);
    };
    await mask();
    await studio();
    const saved = await download("#saveProject");
    assert.ok(saved.includes(font) && saved.includes(lut));
    await open([local("matte.ironshot", saved)], true, 4);
    await mask();
    await filmPanel();
    const exported = JSON.parse(await download("#saveFilm"));
    assert.equal(exported.luts.inverted, "invert.cube");
    assert.equal(exported.tracks[3][0].generator.font, "label.ttf");
    assert.equal(exported.resources, undefined);
    await filmPanel();
    const archive = await download("#saveBundle");
    assert.ok(archive.includes(font) && archive.includes(lut));
    console.log("Animated luma matte, LUT, local font, save and ZIP passed.");
    await page.goto(source + "#titles");
    await page.reload();
    await page.waitForSelector("body[data-ready=true]");
    await frame(26);
    assert.equal(await page.inputValue("#titleText"), "Thin film");
    assert.ok(await page.isChecked("#titleSmooth"));
    await page.uncheck("#titleSmooth");
    assert.equal(await page.isChecked("#titleSmooth"), false);
    await page.click("#undoShot");
    assert.ok(await page.isChecked("#titleSmooth"));
    await page.fill("#titleText", "New title");
    await page.keyboard.press("Tab");
    assert.equal(await page.inputValue("#titleText"), "New title");
    await page.click("#undoShot");
    assert.equal(await page.inputValue("#titleText"), "Thin film");
    await page.click("#addTitle");
    assert.equal(await page.inputValue("#titleText"), "Title");
    assert.equal(await page.locator("#strip button").count(), 17);
    console.log("Built-in study, editing, undo and new title passed.");
    assert.deepEqual(errors, []);
  } catch (error) {
    console.error("Viewer notice:", await page.locator("#notice").textContent(), errors);
    throw error;
  }
} finally {
  await browser.close();
}
