import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";

const source = ["timeline", "movie-clock"]
  .map((name) => readFileSync(new URL("../" + name + ".js", import.meta.url), "utf8"))
  .join("\n");
const MovieClock = runInNewContext(source + "\nMovieClock");

function words(...values) {
  const bytes = Buffer.alloc(values.length * 4);
  values.forEach((n, i) => bytes.writeUInt32BE(n, i * 4));
  return bytes;
}

function box(type, ...parts) {
  const data = Buffer.concat(parts);
  return Buffer.concat([words(8 + data.length), Buffer.from(type), data]);
}

// A stream-copy cut keeps all eight encoded samples. At 24 fps each spans
// 1000 media ticks. The movie clock measures edit duration in milliseconds.
function trimmed({
  start = 4000,
  duration = 125,
  wide = false,
  count = 8,
  rate = 65536,
  shift = 0,
} = {}) {
  const order = [0, 3, 1, 2, 6, 4, 5, 7];
  const offsets = order.flatMap((pts, dts) => [
    1,
    (2 + pts - dts) * 1000 + (pts === 3 ? shift : 0),
  ]);
  const table = box(
    "stbl",
    box("stts", words(0, 1, 8, 1000)),
    box("ctts", words(0, 8, ...offsets)),
    box("stsz", words(0, 1, count)),
  );
  const media = box(
    "mdia",
    box("mdhd", words(0, 0, 0, 24000)),
    box("hdlr", words(0, 0), Buffer.from("vide")),
    box("minf", table),
  );
  const edit = wide
    ? words(1 << 24, 1, 0, duration, 0, start, rate)
    : words(0, 1, duration, start, rate);
  const track = box("trak", box("edts", box("elst", edit)), media);
  return { type: "video/mp4", bytes: box("moov", box("mvhd", words(0, 0, 0, 1000)), track) };
}

test("MP4 edits retain only visible pictures in presentation order", () => {
  for (const wide of [false, true]) {
    // After removing the two-frame encoder delay, the edit shows frames
    // 2, 3 and 4. Frame 5 lands exactly on the exclusive end.
    const movie = trimmed({ wide });
    assert.equal(MovieClock.hasAudio(movie), false);
    assert.equal(MovieClock.frames(movie, 24), 3);
    assert.equal(MovieClock.start(movie), 0);
    assert.deepEqual([...MovieClock.presentation(movie)], [0, 1 / 24, 2 / 24]);
    assert.throws(() => MovieClock.frames(movie, 30), /constant-rate/);
  }
});

test("an edit between pictures keeps the first visible presentation offset", () => {
  const movie = trimmed({ start: 3750 });
  assert.equal(MovieClock.start(movie), 250 / 24000);
  assert.equal(MovieClock.frames(movie, 24), 3);
});

test("variable-rate presentation times remain available for ordinal seeks", () => {
  const movie = trimmed({ shift: 200 });
  const times = MovieClock.presentation(movie);
  assert.deepEqual([...times], [0, 1200 / 24000, 2 / 24]);
  assert.ok(Object.isFrozen(times));
  assert.throws(() => MovieClock.frames(movie, 24), /constant-rate/);
  assert.equal(MovieClock.presentation({ ...movie }), times);
  assert.equal(MovieClock.hasAudio(movie), false);
});

test("edits cannot hide invalid tables, change speed or contain no pictures", () => {
  for (const patch of [{ count: 3 }, { rate: 32768 }])
    assert.throws(() => MovieClock.presentation(trimmed(patch)), /verify movie timing/);
  assert.throws(() => MovieClock.frames(trimmed({ start: 10000 }), 24), /No movie pictures/);
  assert.throws(() => MovieClock.presentation(trimmed({ shift: 1000 })), /unique/);
});
