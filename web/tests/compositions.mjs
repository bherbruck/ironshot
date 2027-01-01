// Open the linked study through the editor, then check each portable format
// in a fresh viewer so a decoder from an earlier import cannot mask lost media.
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import * as zlib from "node:zlib";
import { chromium } from "playwright-core";

const args = process.argv.slice(2);
const graphicsOnly = args.includes("--graphics-only");
const compare = args.includes("--compare");
const frames = args.find((arg) => arg.startsWith("--frames="))?.slice("--frames=".length);
assert.ok(!(graphicsOnly && (compare || frames)), "Full comparisons require both H.264 plates.");
const input = args.find((arg) => !arg.startsWith("--")) ?? "target/viewer/index.html";
const source = /^https?:/.test(input) ? new URL(input).href : pathToFileURL(resolve(input)).href;
const repo = [
  new URL("../../", import.meta.url),
  pathToFileURL(resolve(".") + "/"),
  pathToFileURL(resolve("outputs", "ironshot") + "/"),
].find((url) => existsSync(new URL("examples/bloodshot/motion.json", url)));
assert.ok(repo, "Run from the Ironshot checkout with examples/bloodshot and docs/compare.");
const fixture = (name) => readFile(new URL("examples/bloodshot/" + name, repo));
const file = (name, buffer) => ({
  name,
  buffer,
  mimeType:
    { json: "application/json", png: "image/png", mp4: "video/mp4" }[name.split(".").pop()] ??
    "application/octet-stream",
});
const root = file("motion.json", await fixture("motion.json"));
const study = JSON.parse(root.buffer);
const children = [];
const assets = [];
const solids = { assembly: "#166078", fan: "#678F26" };
for (const id of Object.keys(study.markers)) {
  const name = study.media[id].path;
  const child = file(name, await fixture(name));
  const edit = JSON.parse(child.buffer);
  const plate = edit.media.studio;
  if (graphicsOnly && solids[id]) {
    edit.media.studio = { type: "solid", color: solids[id] };
    delete edit.clips.find((clip) => clip.src === "studio").speed;
    child.buffer = Buffer.from(JSON.stringify(edit));
  } else {
    assets.push(file(plate, await fixture(plate)));
  }
  children.push(child);
}
if (graphicsOnly)
  console.log("Using solid assembly and fan sources. Comparing the original alloy still.");

// Read the central directory of the editor's uncompressed, flat ZIP. Looking
// for byte sequences alone would also accept unreachable or misnamed files.
function unpack(zip) {
  const end = zip.length - 22;
  assert.equal(zip.readUInt32LE(end), 0x06054b50);
  const entries = zip.readUInt16LE(end + 10);
  let cursor = zip.readUInt32LE(end + 16);
  const files = new Map();
  for (let i = 0; i < entries; i++) {
    assert.equal(zip.readUInt32LE(cursor), 0x02014b50);
    assert.equal(zip.readUInt16LE(cursor + 10), 0, "Expected stored ZIP entries.");
    const size = zip.readUInt32LE(cursor + 24);
    const nameSize = zip.readUInt16LE(cursor + 28);
    const name = zip.toString("utf8", cursor + 46, cursor + 46 + nameSize);
    assert.ok(!files.has(name), "Duplicate ZIP entry " + name);
    const local = zip.readUInt32LE(cursor + 42);
    assert.equal(zip.readUInt32LE(local), 0x04034b50);
    assert.equal(zip.toString("utf8", local + 30, local + 30 + nameSize), name);
    const start = local + 30 + nameSize + zip.readUInt16LE(local + 28);
    const data = zip.subarray(start, start + size);
    assert.equal(data.length, size);
    if (zlib.crc32) assert.equal(zlib.crc32(data), zip.readUInt32LE(cursor + 16), name);
    files.set(name, data);
    cursor += 46 + nameSize + zip.readUInt16LE(cursor + 30) + zip.readUInt16LE(cursor + 32);
  }
  assert.equal(cursor, end);
  return files;
}

function checkFilm(bytes) {
  const film = JSON.parse(bytes);
  assert.deepEqual(film.size, study.size);
  assert.deepEqual(film.rate, [30000, 1001]);
  assert.deepEqual(film.markers, study.markers);
  assert.deepEqual(Object.keys(film.compositions).sort(), ["alloy", "assembly", "fan"]);
  assert.equal(film.tracks.length, 11);
  for (const clip of study.clips.filter((c) => study.media[c.src].type === "comp")) {
    const shot = film.tracks[clip.track][0];
    assert.equal(shot.composition, clip.src);
    assert.deepEqual([shot.start, shot.end], [clip.at, clip.at + clip.duration]);
    assert.deepEqual(shot.transform, clip.transform);
  }
  for (const child of children) {
    const edit = JSON.parse(child.buffer);
    const id = child.name.slice(0, -5);
    const nested = film.compositions[id];
    assert.deepEqual(nested.size, edit.size, id);
    assert.deepEqual(nested.rate ?? [nested.fps, 1], [24, 1], id);
    assert.equal(nested.tracks.length, edit.clips.length);
    assert.equal(nested.tracks[0][0].effects[0].type, "frame", id);
    const media = nested.tracks.at(-1)[0];
    if (typeof edit.media.studio === "string") assert.equal(media.plate, edit.media.studio);
    else assert.ok(media.solid, "Missing replacement color for " + id);
    if (edit.clips.at(-1).speed)
      assert.deepEqual(media.plate_clock.speed, edit.clips.at(-1).speed.split("/").map(Number));
  }
}

// Decode downloads independently of both the program canvas and the player.
async function measure({ actual, reference, crop }) {
  const decode = async (base64) => {
    const image = new Image();
    image.src = "data:image/png;base64," + base64;
    await image.decode();
    if (image.width !== 960 || image.height !== 540) throw Error("Expected a 960 x 540 PNG.");
    const context = new OffscreenCanvas(960, 540).getContext("2d");
    context.drawImage(image, 0, 0);
    return context.getImageData(0, 0, 960, 540).data;
  };
  const a = await decode(actual);
  const b = reference && (await decode(reference));
  let abs = 0,
    square = 0,
    count = 0;
  for (let y = 0; y < 540; y++) {
    for (let x = 0; x < 960; x++) {
      const i = (960 * y + x) * 4;
      if (a[i + 3] !== 255) throw Error("Missing opaque paper layer.");
      if (!b || (crop && (x < 125 || x >= 835 || y < 64 || y >= 460))) continue;
      for (let c = 0; c < 3; c++) {
        const d = a[i + c] - b[i + c];
        abs += Math.abs(d);
        square += d * d;
        count++;
      }
    }
  }
  const rgb = (x, y) => {
    const i = 4 * (960 * y + x);
    return Array.from(a.subarray(i, i + 3));
  };
  return {
    mae: count ? abs / count : null,
    rms: count ? Math.sqrt(square / count) : null,
    center: rgb(480, 270),
    tabs: [416, 480, 544].map((x) => rgb(x, 510)),
    shadow: rgb(480, 475),
  };
}

const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM,
  headless: true,
  args: ["--disable-gpu"],
});
try {
  const page = await browser.newPage({ viewport: { width: 1140, height: 760 } });
  const errors = [];
  page.setDefaultTimeout(30000);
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
  const download = async (selector) => {
    const [file] = await Promise.all([page.waitForEvent("download"), page.click(selector)]);
    return readFile(await file.path());
  };
  const frame = async (n) => {
    await page.waitForFunction((n) => Number(document.getElementById("frame").value) === n, n);
    const active = study.clips.filter((c) => c.at <= n && n < c.at + c.duration);
    assert.equal(await page.locator("#strip [data-live]").count(), active.length);
  };
  const open = async (files, project = false) => {
    await page.goto(source);
    await page.waitForSelector("body[data-ready=true]");
    if (!graphicsOnly && !project) {
      const h264 = await page.evaluate(() =>
        document.createElement("video").canPlayType('video/mp4; codecs="avc1.42E01E"'),
      );
      assert.ok(h264, "Set CHROMIUM to an H.264 browser or run --graphics-only.");
    }
    if (project) await studio();
    else await filmPanel();
    const chooser = page.waitForEvent("filechooser");
    await page.click(project ? "#openProject" : "#openFilm");
    await (await chooser).setFiles(files);
    await page.waitForFunction(
      (n) => document.querySelectorAll("#strip button").length === n,
      study.clips.length,
    );
    await frame(project ? 96 : 0);
    assert.equal(await page.inputValue("#filmFps"), study.rate);
    assert.equal(await page.getAttribute("#seek", "max"), "143");
    assert.equal(await page.getAttribute("#programMode", "aria-pressed"), "true");
    assert.equal(await page.locator('#markers option:not([value=""])').count(), 3);
    for (const [id, n] of Object.entries(study.markers)) {
      const option = page.locator('#markers option[value="' + n + '"]');
      assert.ok((await option.textContent()).includes(id), "Missing marker " + id);
    }
    await studio();
    await page.selectOption("#format", "png");
    await page.selectOption("#resolution", "0");
    await page.click("#studio summary");
  };

  const markers = Object.values(study.markers);
  const captured = new Map();
  const rows = [];
  const sample = async (n, restored = false) => {
    if (markers.includes(n)) await page.selectOption("#markers", String(n));
    else await page.locator("#seek").fill(String(n));
    await frame(n);
    const png = await download("#export");
    assert.equal(png.subarray(1, 4).toString(), "PNG");
    const actual = png.toString("base64");
    if (restored) {
      const { mae } = await page.evaluate(measure, { actual, reference: captured.get(n) });
      assert.ok(
        mae !== null && mae <= 0.1,
        "Changed image after reopening frame " + n + ": " + mae,
      );
      return;
    }
    captured.set(n, actual);
    const row = { frame: n };
    for (const [label, suffix] of compare
      ? [
          ["CLI", ""],
          ["Bloodshot", "-bloodshot"],
        ]
      : [["CLI", ""]]) {
      const useOriginal = !graphicsOnly || n === 48;
      const reference = useOriginal
        ? (
            await readFile(new URL("docs/compare/motion-frame" + n + suffix + ".png", repo))
          ).toString("base64")
        : null;
      const stats = await page.evaluate(measure, { actual, reference, crop: graphicsOnly });
      if (useOriginal) {
        row[label + " MAE"] = Number(stats.mae.toFixed(3));
        row[label + " RMS"] = Number(stats.rms.toFixed(3));
        assert.ok(
          stats.mae <= 3 && stats.rms <= 12,
          "Frame " + n + " deviates from " + label + " " + JSON.stringify(row),
        );
      }
      if (markers.includes(n)) {
        const tab = markers.indexOf(n);
        const orange = stats.tabs.map(([r, g, b]) => r > 225 && g < 110 && b < 60);
        assert.deepEqual(
          orange,
          markers.map((_, index) => index === tab),
          "Active indicator at frame " + n,
        );
        assert.ok(stats.shadow[0] < 225, "Missing card shadow at frame " + n);
        if (graphicsOnly && n !== 48) {
          const color = solids[Object.keys(study.markers)[tab]];
          const expected = Buffer.from(color.slice(1), "hex");
          assert.ok(
            stats.center.every((v, i) => Math.abs(v - expected[i]) <= 2),
            "Wrong child at frame " + n,
          );
        }
      }
    }
    rows.push(row);
  };

  try {
    await open([root, ...children, ...assets]);
    if (frames) {
      await mkdir(frames);
      const count = Number(await page.getAttribute("#seek", "max")) + 1;
      for (let n = 0; n < count; n++) {
        await page.locator("#seek").fill(String(n));
        await frame(n);
        const png = await download("#export");
        const name = "f" + String(n).padStart(6, "0") + ".png";
        await writeFile(resolve(frames, name), png, { flag: "wx" });
      }
      console.log("Exported", count, "frames to", frames);
    }
    // Visit the wraparound transition before seeking back to the third marker.
    for (const n of compare ? [0, 37, 48, 84, 135, 96] : markers) await sample(n);
    console.table(rows);

    await studio();
    const packed = await download("#saveProject");
    assert.equal(packed.subarray(0, 8).toString(), "IRONSHOT");
    for (const { name, buffer } of assets)
      assert.ok(packed.includes(buffer), "Missing embedded " + name);
    await open([file("sequence.ironshot", packed)], true);
    await sample(96, true);
    await sample(0, true);

    await filmPanel();
    const native = await download("#saveFilm");
    checkFilm(native);
    await filmPanel();
    const archive = unpack(await download("#saveBundle"));
    assert.ok(archive.has("film.json"), "ZIP lacks film.json");
    checkFilm(archive.get("film.json"));
    const extracted = assets.map(({ name, buffer }) => {
      assert.ok(archive.get(name)?.equals(buffer), "Missing or changed child asset " + name);
      return file(name, archive.get(name));
    });
    // Only the exported film and extracted assets are available on this pass.
    await open([file("film.json", native), ...extracted]);
    for (const n of [48, 96, 0]) await sample(n, true);
    // The offline study uses VP9 so even a browser without H.264 can
    // exercise the child editor and download a complete parent film.
    await page.goto("about:blank");
    await page.goto(source + "#motion");
    await page.waitForSelector("#editChild:visible");
    await frame(96);
    // Frame 96 samples fan picture 25. Its timestamp rounds up in WebM.
    // Comparing the high-contrast fan blades catches a one-frame lag.
    await studio();
    await page.selectOption("#format", "png");
    await page.selectOption("#resolution", "0");
    await page.click("#studio summary");
    const fan = await page.evaluate(measure, {
      actual: (await download("#export")).toString("base64"),
      reference: (await readFile(new URL("docs/compare/motion-frame96.png", repo))).toString(
        "base64",
      ),
    });
    assert.ok(fan.mae < 2 && fan.rms < 6, "Incorrect VP9 picture at the fan marker.");
    assert.equal(await page.inputValue("#shotName"), "card3");
    await page.click("#editChild");
    assert.equal(await page.textContent("#childName"), "fan");
    assert.equal(await page.inputValue("#filmFps"), "24");
    assert.equal(Number(await page.textContent("#frame")), 76);
    assert.equal(await page.locator("#strip button").count(), 2);
    await page.click("#addTitle");
    await page.fill("#titleText", "Airflow");
    await page.keyboard.press("Tab");
    await studio();
    const changed = await download("#saveProject");
    await filmPanel();
    const parent = JSON.parse(await download("#saveFilm"));
    assert.equal(parent.compositions.fan.tracks.at(-1)[0].generator.text, "Airflow");
    assert.equal(parent.tracks.flat().filter((shot) => shot.composition === "fan").length, 2);
    await page.click("#studio summary");
    await page.click("#returnToFilm");
    await frame(96);
    await page.click("#undoShot");
    await page.click("#editChild");
    assert.equal(await page.locator("#strip button").count(), 2);
    await open([file("edited.ironshot", changed)], true);
    await page.click("#editChild");
    assert.equal(await page.inputValue("#titleText"), "Airflow");
    await page.click("#returnToFilm");
    await frame(96);
    assert.deepEqual(errors, []);
    console.log("Linked compositions, markers, project restore, native film and ZIP passed.");
  } catch (error) {
    console.error("Viewer notice:", await page.locator("#notice").textContent(), errors);
    throw error;
  }
} finally {
  await browser.close();
}
