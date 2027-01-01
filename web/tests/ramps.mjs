// node web/tests/ramps.mjs /path/to/ironshot dist/ironshot.html
// Requires playwright-core, Chromium, ffmpeg and ffprobe. SKIP_MOVIE=1
// runs only the still sequence. CHROMIUM can select an installed browser.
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
const folder = mkdtempSync(join(tmpdir(), "ironshot-ramps-"));
const run = (exe, ...args) =>
  execFileSync(exe, args, { cwd: folder, stdio: ["ignore", "pipe", "pipe"] });
const save = (name, data) => writeFileSync(join(folder, name), data);
const file = (name, buffer) => ({ name, buffer, mimeType: "application/octet-stream" });
const json = (doc) => file("film.json", Buffer.from(JSON.stringify(doc)));
const size = [96, 48];
const number = (index) => "shot" + String(index).padStart(3, "0") + ".png";

// Hand-integrated absolute source positions, including the exclusive end.
// The first segment holds half speed, then two linear ramps rise and fall.
const positions = [2.5, 3, 3.5, 4, 5.125, 6.5, 8.125, 10, 11.8125, 13.25, 14.3125, 15];
const indices = positions.slice(0, -1).map(Math.floor);
const length = indices.length;
function fixture(movie) {
  const rate = movie ? "24" : "30000/1001";
  const shot = movie
    ? "shot.webm"
    : { type: "image_sequence", pattern: "shot%03d.png", frame_origin: 0, count: 15, rate };
  const ramp = {
    offset: 1,
    keys: [
      { at: 0, speed: "1/2", hold: true },
      { at: 4, speed: "1" },
      { at: 8, speed: "2" },
      { at: 12, speed: "1/2" },
    ],
  };
  if (movie) ramp.sound = "varispeed";
  const clip = {
    id: "a",
    src: "shot",
    track: 0,
    at: 0,
    in: 2,
    duration: length,
    audio: movie,
    ramp,
  };
  return { version: 1, size, rate, media: { shot }, clips: [clip] };
}

const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM,
  headless: true,
  args: ["--disable-gpu"],
});
const page = await browser.newPage({ viewport: { width: 1140, height: 760 } });
const errors = [];
page.on("pageerror", (e) => errors.push(e.message));
page.on("console", (e) => {
  if (e.type() === "error") errors.push(e.text());
});
page.setDefaultTimeout(30000);

async function footage() {
  // Give every picture a different solid color, with no compression noise or
  // interpolation edges. The native renderer also has to match these seeds.
  const encoded = await page.evaluate(([width, height]) => {
    const canvas = document.createElement("canvas");
    canvas.width = width;
    canvas.height = height;
    const ctx = canvas.getContext("2d");
    return Array.from({ length: 24 }, (_, i) => {
      ctx.fillStyle = "rgb(" + [20 + i * 9, (i * 71) % 256, (i * 113) % 256].join(",") + ")";
      ctx.fillRect(0, 0, width, height);
      return canvas.toDataURL().split(",")[1];
    });
  }, size);
  return encoded.map((data, i) => {
    const image = file(number(i), Buffer.from(data, "base64"));
    save(image.name, image.buffer);
    return image;
  });
}

function movieAsset(preroll = false) {
  // All-intra frames and a swept calibration signal make inaccurate seeks
  // and constant-rate audio substitutions readily measurable.
  const name = preroll ? "preroll.webm" : "shot.webm";
  run(
    "ffmpeg",
    "-v",
    "error",
    "-framerate",
    "24",
    "-i",
    "shot%03d.png",
    "-f",
    "lavfi",
    // Test both a zero-origin stream and a negative first packet. The
    // encoder's 6.5 ms lookahead rounds to 7 ms on the Matroska clock.
    ...(preroll ? [] : ["-itsoffset", "0.0065"]),
    "-i",
    "aevalsrc=0.25*sin(2*PI*(157*t+413*t*t)):s=48000:d=1",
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
    "-c:a",
    "libopus",
    "-b:a",
    "96k",
    "-ac",
    "2",
    "-avoid_negative_ts",
    "disabled",
    name,
  );
  const packets = run(
    "ffprobe",
    "-v",
    "error",
    "-select_streams",
    "a:0",
    "-show_entries",
    "packet=pts_time",
    "-of",
    "csv=p=0",
    name,
  );
  assert.equal(parseFloat(packets.toString()), preroll ? -0.007 : 0, "First audio PTS in " + name);
  return file(name, readFileSync(join(folder, name)));
}

// Reopen ZIP entries entirely in memory. Nothing falls back to the source directory.
function unpack(data) {
  const files = new Map();
  let at = 0;
  while (data.readUInt32LE(at) === 0x04034b50) {
    assert.equal(data.readUInt16LE(at + 8), 0);
    const size = data.readUInt32LE(at + 18);
    const end = at + 30 + data.readUInt16LE(at + 26);
    const name = data.toString("utf8", at + 30, end);
    assert.ok(!files.has(name), "Duplicate ZIP entry " + name);
    const start = end + data.readUInt16LE(at + 28);
    files.set(name, data.subarray(start, start + size));
    at = start + size;
  }
  assert.equal(data.readUInt32LE(at), 0x02014b50);
  assert.equal(data.readUInt16LE(data.length - 12), files.size);
  assert.ok(files.has("film.json"));
  return files;
}

async function download(selector) {
  const [item] = await Promise.all([page.waitForEvent("download"), page.click(selector)]);
  return readFileSync(await item.path());
}
async function panel() {
  if (!(await page.isVisible("#openProject"))) await page.click("#studio summary");
  if (!(await page.isVisible("#openFilm"))) await page.click("#filmToggle");
}
async function seek(frame) {
  await page.locator("#seek").fill(String(frame));
  await page.waitForFunction((n) => Number(document.getElementById("frame").value) === n, frame);
}
async function open(files, resume) {
  await page.goto(url);
  await page.waitForSelector("body[data-ready=true]");
  await page.setInputFiles(resume == null ? "#filmFiles" : "#projectFile", files);
  await page.waitForFunction(
    () =>
      document.querySelector("#strip button") ||
      document.getElementById("notice").textContent.includes("Could not open project"),
  );
  assert.equal(await page.locator("#strip button").count(), 1, await page.textContent("#notice"));
  assert.equal(await page.getAttribute("#seek", "max"), String(length - 1));
  assert.equal(await page.getAttribute("#programMode", "aria-pressed"), "true");
  await page.waitForFunction(
    (n) => Number(document.getElementById("frame").value) === n,
    resume ?? 0,
  );
  await panel();
  await page.selectOption("#format", "png");
  await page.selectOption("#resolution", "0");
  await page.click("#studio summary");
}

const measure = (a, b) => JSON.parse(run(cli, "measure", a, b)).difference;

function reference(movie) {
  const doc = fixture(movie);
  const stem = movie ? "movie" : "sequence";
  save(stem + ".json", JSON.stringify(doc));
  run(cli, "project", "render", stem + ".json", "-o", stem);
  const frames = readdirSync(join(folder, stem))
    .filter((f) => /^f\d+\.png$/.test(f))
    .sort()
    .map((f) => join(stem, f));
  assert.equal(frames.length, length);
  if (!movie) {
    for (const [n, index] of indices.entries())
      assert.equal(measure(frames[n], number(index)).changed_pixels, 0, "native picture " + n);
  }
  return { stem, doc, frames };
}

function checkFilm(film, doc, movie) {
  assert.equal(film.tracks.length, 1);
  const [shot] = film.tracks[0];
  assert.deepEqual(shot.plate_ramp, doc.clips[0].ramp);
  assert.equal(shot.plate_clock.first, 2);
  assert.deepEqual(shot.plate_clock.speed, [1, 1]);
  assert.deepEqual(shot.plate_clock.rate, movie ? [24, 1] : [30000, 1001]);
  if (!movie) {
    assert.deepEqual(film.rate, [30000, 1001]);
    assert.deepEqual(
      shot.plate_files,
      Array.from({ length: 15 }, (_, i) => number(i)),
    );
    assert.equal(film.sound, undefined);
    return;
  }
  assert.equal(shot.plate, "shot.webm");
  const sound = film.sound.flat();
  assert.equal(sound.length, 1);
  const [{ start, end, keys }] = sound;
  assert.equal(start, 0);
  assert.equal(end, length);
  assert.equal(keys.length, positions.length);
  for (const [i, position] of positions.entries()) {
    assert.equal(keys[i][0], i);
    assert.ok(Math.abs(keys[i][1] - position / 24) < 1e-12, "audio key " + i);
  }
}

// Record the actual export mix at WebCodecs input. Comparing PCM before
// lossy Opus encoding isolates clock drift from encoder padding and loss.
async function exportMix() {
  await panel();
  await page.selectOption("#format", "webm");
  await page.selectOption("#movieSize", "320");
  await page.selectOption("#frameStep", "1");
  await page.click("#studio summary");
  await page.evaluate(() => {
    window.pcm = [];
    const encode = AudioEncoder.prototype.encode;
    AudioEncoder.prototype.encode = function (block) {
      const pcm = new Float32Array(block.numberOfFrames * block.numberOfChannels);
      block.copyTo(pcm, { planeIndex: 0, format: "f32" });
      window.pcm.push(...pcm);
      return encode.call(this, block);
    };
  });
  const encoded = await download("#export");
  assert.ok(encoded.includes("OpusHead"));
  const count = (length * 48000 * 2) / 24;
  const pcm = await page.evaluate((n) => window.pcm.slice(0, n), count);
  assert.equal(pcm.length, count);
  assert.ok(
    pcm.some((v) => Math.abs(v) > 0.05),
    "Unexpected silent browser mix",
  );
  return pcm;
}

function compareMix(actual, project, tolerance) {
  const wav = project + ".wav";
  run(cli, "--project", project, "-o", wav);
  const native = run("ffmpeg", "-v", "error", "-i", wav, "-f", "f32le", "-");
  assert.equal(native.length, actual.length * 4);
  let total = 0;
  for (let i = 0; i < actual.length; i++) total += Math.abs(actual[i] - native.readFloatLE(i * 4));
  const mae = total / actual.length;
  console.log(project, "48 kHz stereo mix MAE", mae);
  assert.ok(mae < tolerance, "Browser/native audio divergence in " + project);
}

async function malformed(doc, assets) {
  for (const change of [
    (c) => (c.speed = "1"),
    (c) => (c.ramp.keys[1].at = 0),
    (c) => (c.ramp.offset = 2),
    (c) => {
      c.duration = 1;
      c.ramp.keys.at(-1).speed = "3";
    },
  ]) {
    const invalid = structuredClone(doc);
    change(invalid.clips[0]);
    await page.goto(url);
    await page.waitForSelector("body[data-ready=true]");
    await page.setInputFiles("#filmFiles", [json(invalid), ...assets]);
    await page.waitForFunction(() =>
      document.getElementById("notice").textContent.includes("Could not open project"),
    );
    assert.match(await page.textContent("#notice"), /ramp|speed/i);
    assert.equal(await page.locator("#strip button").count(), 0);
  }
}

// Begin browser tests
async function test(movie, assets) {
  const { stem, doc, frames } = reference(movie);
  const captures = new Map();
  let peak = 0;
  const compare = async (label, files, resume) => {
    await open(files, resume);
    if (movie) assert.equal(await page.textContent("#audioToggle"), "Audio · 1");
    // Reverse seeks cross both knots, the held frame, and the first trim.
    for (let n = length - 1; n >= 0; n--) {
      await seek(n);
      const png = await download("#export");
      save("browser.png", png);
      const d = measure(frames[n], "browser.png");
      const why = [stem, label, n, "picture", indices[n], JSON.stringify(d)].join(" ");
      // VP9 decoders differ slightly in their YUV to sRGB conversion.
      if (movie) assert.ok(d.peak <= 4 && d.alpha_mae === 0, why);
      else assert.equal(d.changed_pixels, 0, why);
      peak = Math.max(peak, d.peak);
      if (captures.has(n)) assert.ok(captures.get(n).equals(png), "Round-trip drift " + why);
      else captures.set(n, png);
    }
  };
  await compare("v1", [json(doc), ...assets]);
  const pcm = movie ? await exportMix() : null;
  if (movie) {
    await page.click("#editRamp");
    assert.ok(await page.isVisible("#rampSound"), "Match the movie soundtrack");
    assert.ok(await page.isChecked("#rampSound"));
    await page.selectOption("#rampKey", "2");
    await page.fill("#rampSpeed", "0.75");
    await page.click("#rampApply");
    await panel();
    const edited = JSON.parse(await download("#saveFilm"));
    assert.equal(edited.tracks[0][0].plate_ramp.keys[2].speed, "3/4");
    assert.ok(edited.sound[0][0].keys.at(-1)[1] < positions.at(-1) / 24);
    await page.click("#undoShot");
    await panel();
    checkFilm(JSON.parse(await download("#saveFilm")), doc, movie);
  }
  const resume = 5;
  await seek(resume);
  await panel();
  const project = await download("#saveProject");
  assert.equal(project.subarray(0, 8).toString(), "IRONSHOT");
  await compare("portable", [file("edit.ironshot", project)], resume);
  await panel();
  const film = JSON.parse(await download("#saveFilm"));
  checkFilm(film, doc, movie);
  if (movie) assert.equal(film.sound[0][0].input, "shot.webm");
  await panel();
  const files = unpack(await download("#saveBundle"));
  const bundled = JSON.parse(files.get("film.json"));
  checkFilm(bundled, doc, movie);
  for (const asset of assets) assert.deepEqual(files.get(asset.name), asset.buffer);
  await compare("JSON", [json(film), ...assets]);
  await compare(
    "ZIP",
    [...files].map(([name, bytes]) => file(name, bytes)),
  );

  if (movie) {
    const wav = bundled.sound[0][0].input;
    assert.match(wav, /^[^\\/:]+\.wav$/i);
    assert.equal(files.get(wav).toString("ascii", 0, 4), "RIFF");
    save(wav, files.get(wav));
    save("bundle.json", files.get("film.json"));
    const reopened = await exportMix();
    assert.ok(
      pcm.every((v, i) => v === reopened[i]),
      "Reopened waveform changed the mix",
    );
    // The original movie uses independent Chromium and FFmpeg Opus decoders.
    // Reopening the WAV removes codec variance, leaving only PCM rounding.
    compareMix(pcm, "movie.json", 0.002);
    compareMix(reopened, "bundle.json", 0.00001);
  } else await malformed(doc, assets);
  assert.deepEqual(errors, []);
  console.log(stem, length, "ramp frames matched across four imports, maximum error", peak);
}

async function testPreroll() {
  // With negative packet timestamps, Chromium's default decoder can drop
  // 24 extra samples. Check both the source waveform and its varispeed mix.
  const asset = movieAsset(true);
  const doc = fixture(true);
  doc.media.shot = asset.name;
  save("preroll.json", JSON.stringify(doc));
  await open([json(doc), asset]);
  const pcm = await exportMix();
  await panel();
  const zip = unpack(await download("#saveBundle"));
  const wav = JSON.parse(zip.get("film.json")).sound[0][0].input;
  save("decoded.wav", zip.get(wav));
  const decoded = (path) => run("ffmpeg", "-v", "error", "-i", path, "-f", "f32le", "-");
  const native = decoded(asset.name);
  const browser = decoded("decoded.wav");
  assert.equal(native.length, 48000 * 2 * 4);
  assert.equal(browser.length, native.length, "Opus pre-roll changed the sample count");
  let total = 0;
  for (let i = 0; i < native.length; i += 4)
    total += Math.abs(browser.readFloatLE(i) - native.readFloatLE(i));
  const mae = total / (native.length / 4);
  assert.ok(mae < 0.0001, "Pre-roll waveform MAE " + mae);
  compareMix(pcm, "preroll.json", 0.002);
  assert.deepEqual(errors, []);
}

try {
  await page.addInitScript(() => Object.defineProperty(navigator, "gpu", { value: undefined }));
  const stills = await footage();
  await test(false, stills.slice(0, 15));
  if (process.env.SKIP_MOVIE !== "1") {
    await test(true, [movieAsset()]);
    await testPreroll();
  }
} catch (error) {
  console.error(await page.locator("#notice").allTextContents(), errors, error.stderr?.toString());
  throw error;
} finally {
  await browser.close();
  rmSync(folder, { recursive: true, force: true });
}
