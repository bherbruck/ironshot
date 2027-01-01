import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";

// Hand-integrated positions from src/plate/ramp.rs, including both ends.
// Only the browser integration tests load the actual Wasm binding.
const ramp = {
  offset: 1,
  keys: [
    { at: 0, speed: "1" },
    { at: 4, speed: "3" },
    { at: 8, speed: "1" },
  ],
};
const rampClock = { first: 2, speed: [1, 1], rate: [24, 1] };
const source = [
  "timeline",
  "audio",
  "movie",
  "movie-clock",
  "plate",
  "graphics",
  "sequence",
  "film",
]
  .map((file) => readFileSync(new URL("../" + file + ".js", import.meta.url), "utf8"))
  .join("\n");
const {
  PlateAsset,
  PlateClip,
  ShotSequence,
  FilmProject,
  ViewerProject,
  FilmGraphics,
  PlatePool,
  filmArchive,
  MovieClock,
  webm,
} = runInNewContext(
  source +
    "\n({PlateAsset,PlateClip,ShotSequence,FilmProject,ViewerProject,FilmGraphics,PlatePool,filmArchive,MovieClock,webm})",
  {
    Blob,
    TextEncoder,
    TextDecoder,
    wasm_bindgen: {
      MotionMixer: class {
        placements = [];
        add(json) {
          return this.placements.push(JSON.parse(json)) - 1;
        }
        free() {}
      },
      ramp_clock(json, n, d, first, length) {
        const { keys, offset = 0 } = JSON.parse(json);
        assert.deepEqual(keys, ramp.keys);
        assert.equal(first, 2);
        if (offset + length > 8) throw Error("ramp offset + duration exceeds final key");
        const positions = [2, 3.25, 5, 7.25, 10, 12.75, 15, 16.75, 18];
        return Float64Array.from([
          18,
          ...positions
            .slice(offset, offset + length + 1)
            .flatMap((p) => [Math.floor(p), (p * d) / n]),
        ]);
      },
    },
    createImageBitmap: async () => ({ width: 2, height: 1, close() {} }),
  },
);
const output = {
  backend: "cpu",
  quality: "0",
  format: "webm",
  resolution: "0",
  frameStep: "1",
  animationSamples: "0",
  gifSize: "320",
  movieSize: "320",
};
const video = Object.assign(new PlateAsset("test.webm", Uint8Array.of(5)), {
  duration: 8,
  width: 160,
  height: 90,
});
const still = new PlateAsset(
  "test.png",
  Buffer.from("89504e470d0a1a0a0000000d494844520000000200000001", "hex"),
);
const base = { fps: 24, length: 48 };
const shot = { first: 0, last: 47, rate: 1, transition: "cut", overlap: 4, name: "Clip" };
const sample = (entry) =>
  Array.from({ length: entry.length }, (_, i) => {
    const layer = entry.sample(i).layers[0];
    return layer.shot.plate.frameTime(layer.frame);
  });

test("sampling honors cadence, fractional offsets, freezes, reverse and exclusive-end keys", () => {
  const plate = new PlateClip(video, { ...base, plate_fps: 12, offset: 0.5 });
  assert.equal(plate.frameTime(0), 0.5);
  assert.equal(plate.frameTime(1), 0.5);
  assert.equal(plate.frameTime(2), 7 / 12);
  const anim = new PlateClip(video, {
    ...base,
    keys: [
      [0, 1],
      [12, 1],
      [24, 0],
      [48, 0.5],
    ],
  });
  assert.equal(anim.frameTime(0), 47 / 24);
  assert.equal(anim.frameTime(11), 47 / 24);
  assert.equal(anim.frameTime(18), 1);
  assert.equal(anim.frameTime(24), 0);
  assert.equal(anim.frameTime(36), 0.5);
  assert.equal(new PlateClip(still, base).frameTime(71999), 0);
  for (const patch of [
    { scale: 0 },
    { fit: "crop" },
    { position: [0] },
    { plate_fps: 241 },
    { plate_exposure: 32.1 },
    { plate_exposure: Number.NaN },
    { exr_pass: "Depth.Z" },
    { offset: -2 },
    { keys: [[0, 0.5]] },
  ]) {
    assert.throws(() => new PlateClip(video, { ...base, ...patch }));
  }
  assert.throws(
    () => new ShotSequence([{ ...shot, plate: new PlateClip(video, { ...base, offset: 7 }) }]),
  );
  assert.throws(() => new PlateAsset("invalid.tiff", Uint8Array.of(1)), /EXR/);
  assert.throws(() => new PlateAsset("large.webm", { length: (64 << 20) + 1 }), /64 MiB/);
});

test("shutter taps sample fractional movie time, holding locked and explicitly clocked pictures", () => {
  const movie = (settings, frame_locked = false) =>
    new ShotSequence(
      [{ ...shot, plate: new PlateClip(video, { ...base, plate_fps: 120, ...settings }) }],
      24,
      { frame_locked },
    );
  const taps = (sequence) =>
    [-1 / 3, 0, 1 / 3].map((dt) => {
      const layer = sequence.sample(4, 4 + dt).layers[0];
      return layer.shot.plate.frameTime(layer.frame);
    });
  assert.deepEqual(taps(movie({ offset: 0.25 })), [48 / 120, 50 / 120, 51 / 120]);
  assert.deepEqual(taps(movie({ offset: 0.25 }, true)), Array(3).fill(50 / 120));
  const plate_clock = { first: 48, speed: [-1, 1], rate: [24, 1] };
  assert.deepEqual(taps(movie({ plate_clock })), Array(3).fill(220 / 120));
  const remap = movie({
    plate_keys: [
      [0, 2],
      [6, 1],
      [48, 1],
    ],
  });
  assert.deepEqual(taps(remap), [166 / 120, 160 / 120, 153 / 120]);
});

test("late shutter taps respect the exclusive clip end and the final available movie picture", () => {
  const settings = { fps: 24, plate_fps: 120, length: 4 };
  const plate = new PlateClip(video, settings);
  assert.equal(plate.frameTime(-1 / 3), 0);
  assert.equal(plate.frameTime(3 + 1 / 3), 16 / 120);
  assert.equal(plate.frameTime(4 - 1e-10), 19 / 120);
  const held = new PlateClip(video, {
    ...settings,
    keys: [
      [0, 1],
      [4, 1],
    ],
  });
  assert.equal(held.frameTime(3 + 1 / 3), 19 / 120);
  const short = Object.assign(new PlateAsset("short.webm", Uint8Array.of(1)), {
    duration: 16 / 120,
  });
  const partial = new PlateClip(short, settings);
  assert.equal(partial.frameTime(3 + 1 / 3), 15 / 120);
  assert.throws(() => partial.validate({ first: 0, last: 4 }), /ends at/);
});

test("ramp clocks survive native and portable sequence edits without decoding the final boundary", async () => {
  const names = Array.from({ length: 18 }, (_, i) => i + ".png");
  const rate = [30000, 1001];
  const plate_clock = { ...rampClock, rate };
  const input = { start: 0, end: 7, plate_files: names, plate_clock, plate_ramp: ramp };
  const load = (patch = {}) =>
    FilmProject.read(
      [
        {
          name: "edit.json",
          size: 1000,
          text: async () => JSON.stringify({ rate, tracks: [[{ ...input, ...patch }]] }),
        },
        ...names.map((name) => ({
          name,
          size: still.bytes.length,
          arrayBuffer: async () => Buffer.from(still.bytes),
        })),
      ],
      output,
    );
  const doc = await load();
  const saved = await ViewerProject.unpack(ViewerProject.packSequence(doc, doc.sequence, doc.edit));
  const { sequence } = saved;
  const plate = sequence.items[0].plate;
  const indices = [3, 5, 7, 10, 12, 15, 16];
  for (const i of [6, 0, 4, 2, 1, 5, 3]) {
    for (const tap of [-0.33, 0.33]) {
      const layer = sequence.sample(i, i + tap).layers[0];
      assert.equal(plate.frameTime(layer.frame), (indices[i] * 1001) / 30000);
    }
  }
  assert.throws(() => plate.frameTime(7), /outside ramp/);
  const write = (seq) =>
    JSON.parse(new TextDecoder().decode(FilmProject.write(seq).bytes)).tracks[0][0];
  const native = write(sequence);
  assert.deepEqual(native.plate_files, names);
  assert.deepEqual(native.plate_clock, plate_clock);
  assert.deepEqual(native.plate_ramp, ramp);
  assert.ok(!("offset" in native || "plate_keys" in native));
  for (const speed of [1, -1, 2, 0.5]) {
    const trim = new ShotSequence([{ ...shot, plate, first: 2, last: 5, rate: speed }], rate);
    const spec = write(trim);
    if (speed === 1) assert.deepEqual(spec.plate_ramp, { ...ramp, offset: 3 });
    else assert.ok(spec.plate_keys && !spec.plate_ramp);
    const copy = new PlateClip(plate.asset, { ...spec, rate, length: spec.end });
    assert.deepEqual(
      sample(trim),
      Array.from({ length: spec.end }, (_, i) => copy.frameTime(i)),
    );
  }
  // The window shows only the first picture but the whole curve must fit.
  await assert.rejects(load({ end: 1, plate_files: names.slice(0, 17) }), /18 source/);
  await assert.rejects(load({ end: 8 }), /final key/);
});

test("mixed-rate movies preserve subframe times and picture ordinals at a nonzero WebM origin", async () => {
  const frames = Array.from({ length: 6 }, (_, i) => ({
    timestamp: 7000 + Math.round((i * 1000) / 48) * 1000,
    data: Uint8Array.of(0),
    key: true,
  }));
  const bytes = new Uint8Array(await webm(16, 16, 48, frames).arrayBuffer());
  const asset = Object.assign(new PlateAsset("fast.webm", bytes), { duration: 6 / 48 });
  const clock = { first: 0, speed: [1, 2], rate: [24, 1] };
  const clip = (patch) =>
    new PlateClip(asset, { fps: 24, length: 4, plate_clock: { ...clock, ...patch } });
  for (const [plate, ordinals] of [
    [clip({}), [0, 1, 2, 3]],
    [clip({ first: 2, speed: [-1, 2] }), [4, 3, 2, 1]],
    [clip({ first: 1, speed: [0, 1] }), [2, 2, 2, 2]],
  ]) {
    plate.validate({ first: 0, last: 3 });
    for (const [index, ordinal] of ordinals.entries()) {
      assert.equal(plate.frameTime(index), ordinal / 48);
      assert.equal(plate.frameTime(index, true), 0.007 + ordinal / 48);
    }
  }
  const picture = { first: 2, speed: [1, 1], pictures: true };
  const byPicture = clip(picture);
  byPicture.validate({ first: 0, last: 3 });
  for (let i = 0; i < 4; i++)
    assert.equal(byPicture.frameTime(i, true), frames[i + 2].timestamp / 1e6);
  const trim = new ShotSequence([{ ...shot, plate: byPicture, first: 1, last: 3 }]);
  const spec = JSON.parse(new TextDecoder().decode(FilmProject.write(trim).bytes)).tracks[0][0];
  assert.deepEqual(spec.plate_clock, { ...clock, ...picture, first: 3 });
  for (const rate of [1, -1]) {
    const original = new ShotSequence([{ ...shot, plate: clip({}), first: 1, last: 3, rate }]);
    const doc = JSON.parse(new TextDecoder().decode(FilmProject.write(original).bytes));
    const trimmed = doc.tracks[0][0];
    assert.deepEqual(trimmed.plate_rate, [48, 1]);
    const copy = new PlateClip(asset, { ...trimmed, fps: 24, length: 3 });
    assert.deepEqual(
      [0, 1, 2].map((i) => copy.frameTime(i)),
      sample(original),
    );
  }
  assert.throws(() => clip({ ...picture, first: 3 }), /exceeds/);
  assert.throws(() => clip({ pictures: true }), /speed 1/);
  const held = new ShotSequence([{ ...shot, plate: clip({}), first: 1, last: 3, rate: 0.5 }]);
  const saved = JSON.parse(new TextDecoder().decode(FilmProject.write(held).bytes)).tracks[0][0];
  const reopened = new PlateClip(asset, { ...saved, fps: 24, length: held.length });
  assert.deepEqual(
    Array.from({ length: held.length }, (_, i) => reopened.frameTime(i)),
    sample(held),
  );
});

test("WebM ramp timing accepts millisecond quantization and rejects variable frame rates", async () => {
  const movie = async (drift) => {
    const frames = Array.from({ length: 18 }, (_, i) => ({
      timestamp: 7000 + Math.round((i * 1000) / 24) * 1000 + (i === 9 ? drift : 0),
      data: Uint8Array.of(0),
      key: true,
    }));
    const bytes = new Uint8Array(await webm(16, 16, 24, frames).arrayBuffer());
    return Object.assign(new PlateAsset("shot.webm", bytes), { duration: 18 / 24 });
  };
  const asset = await movie(0);
  const settings = { fps: 24, length: 7, plate_ramp: ramp, plate_clock: rampClock };
  assert.equal(MovieClock.hasAudio(asset), false);
  assert.equal(MovieClock.frames(asset, 24), 18);
  const plate = new PlateClip(asset, settings);
  assert.equal(plate.frameTime(6), 16 / 24);
  assert.equal(plate.frameTime(0), 3 / 24);
  assert.equal(plate.frameTime(0, true), 0.007 + 3 / 24);
  const irregular = await movie(1000);
  assert.throws(() => new PlateClip(irregular, settings), /constant-rate/);
  for (const patch of [
    { plate_clock: undefined },
    { plate_clock: { ...rampClock, speed: [2, 1] } },
    { plate_clock: { ...rampClock, rate: [25, 1] } },
    { plate_fps: 25 },
    { offset: 1 },
    {
      plate_keys: [
        [0, 0],
        [7, 1],
      ],
    },
  ])
    assert.throws(() => new PlateClip(asset, { ...settings, ...patch }));
  for (const bad of [still, childPlate(), PlateAsset.solid([0, 0, 0, 0])])
    assert.throws(() => new PlateClip(bad, settings), /movie or image sequence/);
});

test("MP4 presentation order, signed composition offsets and audio tracks are independent", () => {
  const words = (...values) => {
    const data = Buffer.alloc(values.length * 4);
    values.forEach((x, i) => data.writeUInt32BE(x >>> 0, i * 4));
    return data;
  };
  const atom = (id, ...parts) => {
    const data = Buffer.concat(parts);
    return Buffer.concat([words(data.length + 8), Buffer.from(id), data]);
  };
  const handler = (type) => atom("hdlr", words(0, 0), Buffer.from(type));
  const media = (offset) => {
    const table = atom(
      "stbl",
      atom("stts", words(0, 1, 4, 1001)),
      atom("ctts", words(1 << 24, 4, 1, 0, 1, 1001, 1, offset, 1, 0)),
      atom("stsz", words(0, 1, 4)),
    );
    const mdhd = atom("mdhd", words(0, 0, 0, 30000));
    const track = atom("trak", atom("mdia", mdhd, handler("vide"), atom("minf", table)));
    const audio = atom("trak", atom("mdia", handler("soun")));
    return new PlateAsset("shot.mp4", atom("moov", track, audio));
  };
  const movie = media(-1001);
  assert.equal(MovieClock.frames(movie, [30000, 1001]), 4);
  assert.equal(MovieClock.hasAudio(movie), true);
  assert.throws(() => MovieClock.frames(movie, 24), /constant-rate/);
  assert.throws(() => MovieClock.frames(media(0), [30000, 1001]), /constant-rate/);
  assert.equal(MovieClock.hasAudio(video), null);
  assert.throws(() => MovieClock.frames(video, 24), /verify movie timing/);
});

test("reject malformed and oversized stills before bitmap allocation", async () => {
  const png = Buffer.from(still.bytes);
  png.writeUInt32BE(9000, 16);
  await assert.rejects(PlateAsset.open("huge.png", png), /dimensions/);
  await assert.rejects(PlateAsset.open("bad.png", png.subarray(0, 23)), /header/);
  await assert.rejects(PlateAsset.open("bad.jpg", Buffer.from("ffd8ffe00000", "hex")), /header/);
  await assert.rejects(
    PlateAsset.open("huge.jpg", Buffer.from("ffd8ffe00004aaaaffc20008081800180001", "hex")),
    /dimensions/,
  );
});

test("float passes stay live across a cut or seek only while visible", async () => {
  let decoded = 0,
    released = 0;
  const make = () => ({
    id: ++decoded,
    free() {
      released++;
    },
  });
  const asset = Object.assign(new PlateAsset("passes.exr", Uint8Array.of(1)), {
    width: 1024,
    height: 1024,
    defaultPass: "",
    groups: [""],
    channels: ["Z"],
    planes: new Map([
      ["", make],
      ["Z", () => make()],
    ]),
  });
  const layer = (pass, ev) => new PlateClip(asset, { ...base, exr_pass: pass, plate_exposure: ev });
  assert.throws(() => layer("Missing", 1), /No EXR pass/);
  const sequence = new ShotSequence([
    { ...shot, plate: layer(undefined, -32) },
    { ...shot, plate: layer(undefined, +32) },
    { ...shot, plate: layer("Z", -2) },
  ]);
  const pool = new PlatePool();
  const frame = async (n) => (await pool.prepare(sequence.sample(n), () => true)).layers[0].media;
  assert.equal(await frame(0), await frame(81));
  assert.equal(decoded, 1);
  assert.equal((await frame(96)).id, 2);
  assert.equal(released, 1);
  assert.equal((await frame(0)).id, 3);
  pool.clear();
  assert.equal(released, 3);
  const native = JSON.parse(new TextDecoder().decode(FilmProject.write(sequence).bytes));
  assert.equal(native.tracks[0][2].exr_pass, "Z");
  assert.deepEqual(
    native.tracks[0].map((s) => s.plate_exposure),
    [-32, 32, -2],
  );
  asset.width = 4096;
  asset.height = 2048;
  assert.throws(
    () =>
      new ShotSequence([
        { ...shot, plate: layer(undefined, 0) },
        { ...shot, plate: layer("Z", 0), track: 1 },
      ]),
    /128 MiB/,
  );
});

test("the decode budget counts overlapping samples but permits sequential shots", () => {
  const asset = Object.assign(new PlateAsset("large.webm", Uint8Array.of(1)), {
    duration: 2,
    width: 8192,
    height: 4096,
  });
  const scene = { ...shot, plate: new PlateClip(asset, base) };
  assert.equal(new ShotSequence([scene, scene]).length, 96);
  assert.throws(() => new ShotSequence([scene, { ...scene, transition: "wipe" }]), /128 MiB/);
  assert.throws(() => new ShotSequence([scene, { ...scene, track: 1, gap: 1 }]), /128 MiB/);
});

test("native timing retains sampled frames after trims and reverse at alternate rates", () => {
  for (const rate of [1, -1, 0.5, -0.5, 0.25, -0.25, 2, -2, 4, -4]) {
    const original = new ShotSequence([
      {
        ...shot,
        first: 4,
        last: 29,
        rate,
        plate: new PlateClip(video, { ...base, plate_fps: 24, offset: 1.5 }),
      },
    ]);
    const { bytes, assets } = FilmProject.write(original);
    const spec = JSON.parse(new TextDecoder().decode(bytes)).tracks[0][0];
    assert.equal(assets.size, 1);
    const reimport = new ShotSequence([
      {
        ...shot,
        last: spec.end - 1,
        plate: new PlateClip(video, { ...spec, fps: 24, length: spec.end }),
      },
    ]);
    assert.deepEqual(sample(original), sample(reimport));
  }
});

test("independent NTSC sequence and plate clocks survive a fast reverse trim", () => {
  const rate = [30000, 1001],
    plate_rate = [24000, 1001];
  const plate = new PlateClip(video, { rate, plate_rate, length: 120 });
  assert.equal(plate.frameTime(29), (23 * 1001) / 24000);
  assert.equal(plate.frameTime(30), 1.001);
  assert.throws(
    () => new PlateClip(video, { rate, plate_rate, plate_fps: 24, length: 120 }),
    /either/,
  );
  const seq = new ShotSequence([{ ...shot, first: 2, last: 117, rate: -2, plate }], rate);
  const out = JSON.parse(new TextDecoder().decode(FilmProject.write(seq, 2).bytes));
  const spec = out.tracks[0][0];
  assert.deepEqual(out.rate, [60000, 1001]);
  assert.deepEqual(spec.plate_rate, plate_rate);
  assert.deepEqual(spec.plate_clock, { first: 117, speed: [-2, 1], rate });
  const saved = new PlateClip(video, { ...spec, rate: out.rate, length: spec.end });
  const restored = new ShotSequence([{ ...shot, last: spec.end - 1, plate: saved }], out.rate);
  assert.deepEqual(sample(restored), sample(seq));
  const clock = { first: 30, speed: [-1, 2], rate };
  assert.equal(
    new PlateClip(video, { rate, plate_rate, length: 60, plate_clock: clock }).frameTime(10),
    (20 * 1001) / 24000,
  );
  assert.throws(() => new PlateClip(video, { rate, length: 62, plate_clock: clock }), /reverse/);
  assert.throws(
    () => new PlateClip(video, { rate, length: 2, plate_clock: { ...clock, speed: [1, 0] } }),
    /signed/,
  );
});

function childPlate(rate = [24000, 1001], length = 30) {
  const plate = new PlateClip(PlateAsset.solid([0, 0, 0, 0]), { rate, length });
  const sequence = new ShotSequence([{ ...shot, plate, last: length - 1 }], rate, {
    size: [640, 360],
  });
  return PlateAsset.composition("detail", sequence);
}

test("a live composition samples its own cadence and exports a child reference without bytes", () => {
  const asset = childPlate();
  assert.ok(asset instanceof PlateAsset && asset.video);
  assert.deepEqual([asset.width, asset.height, asset.bytes.length], [640, 360, 0]);
  assert.equal(asset.duration, (30 * 1001) / 24000);
  const rate = [30000, 1001];
  const plate = new PlateClip(asset, { rate, length: 38, plate_fps: 60 });
  assert.equal(plate.plateClock, asset.sequence.clock);
  assert.equal(plate.maxFrame, 37);
  for (let i = 0; i < 38; i++) {
    const index = Math.floor((4 * i) / 5);
    assert.equal(plate.compositionFrame(i), index);
    assert.equal(plate.frameTime(i), asset.sequence.clock.seconds(index));
  }
  const plate_clock = { first: 35, speed: [-5, 4], rate };
  const reverse = new PlateClip(asset, { fps: 24, length: 29, plate_clock });
  for (let i = 0; i < 29; i++) assert.equal(reverse.compositionFrame(i), 28 - i);
  const native = reverse.film(
    { shot: { ...shot, last: 28 }, length: 29 },
    reverse.clock,
    assert.fail,
  );
  assert.equal(native.composition, "detail");
  assert.deepEqual(native.plate_clock, plate_clock);
  assert.deepEqual([...native.plate_rate], [24000, 1001]);
  for (const key of ["plate", "solid", "plate_files", "generator", "offset"])
    assert.ok(!(key in native));
  const freeze = new PlateClip(asset, {
    ...base,
    plate_clock: { ...plate_clock, speed: [0, 1] },
  });
  assert.equal(freeze.compositionFrame(47), 28);
});

test("fractional taps cross NTSC child picture boundaries only on an unlocked time clock", () => {
  const rate = [24000, 1001];
  const asset = childPlate([120000, 1001], 20);
  const sample = (frame_locked, plate_clock) => {
    const plate = new PlateClip(asset, { rate, length: 4, plate_clock });
    const sequence = new ShotSequence([{ ...shot, plate, last: 3 }], rate, {
      frame_locked,
      compositions: { detail: asset.sequence },
    });
    return [-1 / 3, 0, 1 / 3].map((dt) =>
      plate.compositionFrame(sequence.sample(2, 2 + dt).layers[0].frame),
    );
  };
  assert.deepEqual(sample(false), [8, 10, 11]);
  assert.deepEqual(sample(true), [10, 10, 10]);
  assert.deepEqual(sample(false, { first: 3, speed: [-1, 1], rate }), [5, 5, 5]);
  const partial = new PlateClip(childPlate([120000, 1001], 16), { rate, length: 4 });
  assert.equal(partial.compositionFrame(3 + 1 / 3), 15);
  assert.throws(() => partial.validate({ first: 0, last: 4 }), /exceeds composition/);
});

test("composition offsets, exclusive-end holds and retimed remap keys select child frames", () => {
  const asset = childPlate([12, 1], 24);
  const clip = new PlateClip(asset, { ...base, offset: 0.25, length: 42 });
  assert.equal(clip.compositionFrame(0), 3);
  assert.equal(clip.compositionFrame(41), 23);
  assert.throws(() => clip.validate({ first: 0, last: 42 }), /exceeds composition/);
  // One nanosecond is added before native child lookup. The final picture
  // still belongs to the child if two nanoseconds remain before its end.
  const boundary = new PlateClip(asset, { ...base, offset: 0.249999998 });
  assert.equal(boundary.maxFrame, 42);
  assert.equal(boundary.compositionFrame(42), 23);
  const keyed = new PlateClip(asset, {
    ...base,
    keys: [
      [0, 1],
      [12, 1],
      [24, 0],
      [48, 0.5],
    ],
  });
  assert.equal(keyed.compositionFrame(0), 23);
  assert.equal(keyed.compositionFrame(18), 12);
  assert.equal(keyed.compositionFrame(36), 6);
  const edit = { ...shot, first: 4, last: 26, rate: -2 };
  const spec = keyed.film({ shot: edit, length: 12 }, keyed.clock, assert.fail);
  const restored = new PlateClip(asset, { ...spec, length: 12, fps: 24 });
  for (let i = 0; i < 12; i++)
    assert.equal(restored.compositionFrame(i), keyed.compositionFrame(26 - 2 * i));
});

test("composition validation catches nested children, invalid clocks and out-of-range frames", () => {
  const asset = childPlate([24, 1], 48);
  const plate_clock = { first: 0, speed: [1, 1], rate: [24, 1] };
  for (const patch of [
    { plate_clock, offset: 0.5 },
    { plate_clock: { ...plate_clock, first: 1 } },
    { plate_clock: { ...plate_clock, speed: [-1, 2] } },
    { plate_clock: { ...plate_clock, pictures: true } },
    { plate_rate: [0, 1] },
    { composition: "wrong" },
  ])
    assert.throws(() => new PlateClip(asset, { ...base, ...patch }));
  const plate = new PlateClip(asset, {
    ...base,
    plate_keys: [
      [0, 0],
      [12, 2],
      [48, 0],
    ],
  });
  assert.throws(() => plate.validate(shot), /exceeds composition/);
  assert.throws(() => PlateAsset.composition("empty", new ShotSequence()), /nonempty/);
  assert.throws(() => PlateAsset.composition(" ", asset.sequence), /identifier/);
  const nested = new ShotSequence([{ ...shot, plate: new PlateClip(asset, base) }], 24, {
    size: [320, 180],
    compositions: { detail: asset.sequence },
  });
  assert.throws(() => PlateAsset.composition("outer", nested), /one level/);
});

test("v4 retains independent plate rates, signed clocks and source seconds", async () => {
  const a = {
    plate: "test.png",
    start: 0,
    end: 20,
    plate_rate: [24000, 1001],
    plate_clock: { first: 40, speed: [-3, 2], rate: [30000, 1001] },
  };
  const b = {
    plate: "test.png",
    start: 20,
    end: 35,
    plate_fps: 25,
    offset: 0.25,
    plate_keys: [
      [0, 0],
      [5, 1],
      [15, 0],
    ],
  };
  const read = (shots) =>
    FilmProject.read(
      [
        {
          name: "edit.json",
          size: 200,
          text: async () => JSON.stringify({ rate: [60000, 1001], tracks: [shots] }),
        },
        { name: "test.png", size: still.bytes.length, arrayBuffer: async () => still.bytes },
      ],
      output,
    );
  const edit = await read([a, b]);
  const saved = await ViewerProject.unpack(
    ViewerProject.packSequence(edit, edit.sequence, edit.edit),
  );
  const doc = JSON.parse(new TextDecoder().decode(FilmProject.write(saved.sequence).bytes));
  assert.deepEqual(doc.rate, [60000, 1001]);
  assert.deepEqual(doc.tracks[0][0].plate_clock, a.plate_clock);
  assert.deepEqual(doc.tracks[0][0].plate_rate, a.plate_rate);
  assert.deepEqual(doc.tracks[0][1].plate_keys, b.plate_keys);
  assert.equal(doc.tracks[0][1].offset, 0.25);
  await assert.rejects(read([{ ...a, offset: 0 }]), /replaces/);
  await assert.rejects(
    read([
      {
        ...b,
        keys: [
          [0, 0],
          [15, 1],
        ],
      },
    ]),
    /either/,
  );
});

test("mixed native and v4 portable projects deduplicate media and preserve placement", async () => {
  const spec = {
    plate: "test.png",
    start: 0,
    end: 20,
    fit: "stretch",
    position: [0.35, 0.45],
    scale: 0.75,
  };
  const doc = {
    fps: 20,
    tracks: [[spec], [{ start: 1, end: 18, transparent: true }], [{ ...spec, opacity: 0.3 }]],
  };
  const files = [
    { name: "edit.json", size: 200, text: async () => JSON.stringify(doc) },
    { name: "test.png", size: still.bytes.length, arrayBuffer: async () => still.bytes },
  ];
  const loaded = await FilmProject.read(files, output);
  assert.equal(loaded.sequence.plateGrade, "clip");
  assert.equal(loaded.sequence.items[1].project.state.film.grade, "clip");
  const file = ViewerProject.packSequence(loaded, loaded.sequence, loaded.edit);
  const bytes = Buffer.from(await file.arrayBuffer());
  assert.equal(bytes.readUInt32LE(8), 4);
  assert.equal(bytes.readUInt32LE(28), 0);
  assert.equal(bytes.readUInt32LE(32), still.bytes.length);
  const saved = await ViewerProject.unpack(file);
  assert.equal(saved.sequence.items[0].plate.asset, saved.sequence.items[2].plate.asset);
  const { bytes: json, assets } = FilmProject.write(saved.sequence);
  const native = JSON.parse(new TextDecoder().decode(json));
  assert.equal(native.tone_map, "clip");
  assert.deepEqual(native.tracks[0][0], { ...spec, plate_fps: 20 });
  assert.equal(assets.size, 1);
  bytes[bytes.length - 1] ^= 1;
  await assert.rejects(ViewerProject.unpack(new Blob([bytes])), /checksum/);
  bytes.writeUInt32LE(0xffffffff, 32);
  await assert.rejects(ViewerProject.unpack(new Blob([bytes])), /128 MiB/);
});

test("generated mattes and fitted plates retain layer controls across portable and native writes", async () => {
  const curve = [
    { at: -1, value: 0, ease: "hold" },
    { at: 18, value: 1 },
  ];
  const source = {
    generator: { type: "text", text: "Bore Ø8", size: 32, color: "#ffbb66" },
    plate_clock: { first: 60, speed: [-1, 2], rate: [30000, 1001], pictures: false },
    plate_canvas: [640, 360],
    plate_rect: [0.25, 0.5, 0.5, 0.25],
    effects: [{ type: "grade", stops: 1 }],
    transform: { tx: 12, opacity: curve },
    blend: "soft_light",
    parent: "assembly",
    matte_source: "outline",
    matte_visible: false,
  };
  const target = {
    fit: "cover",
    fit_align: [curve, 0.75],
    effects: [],
    transform: {},
    track_matte: { clip: "outline", mode: "luma", invert: false },
  };
  const doc = {
    fps: 24,
    groups: { assembly: {} },
    group_canvas: [640, 360],
    tracks: [
      [{ start: 0, end: 48, ...source }],
      [{ start: 0, end: 48, plate: "test.png", ...target }],
      [{ start: 0, end: 48, solid: [0, 0, 0, 0] }],
    ],
  };
  const loaded = await FilmProject.read(
    [
      { name: "edit.json", size: 1000, text: async () => JSON.stringify(doc) },
      { name: "test.png", size: still.bytes.length, arrayBuffer: async () => still.bytes },
    ],
    output,
  );
  const saved = await ViewerProject.unpack(
    ViewerProject.packSequence(loaded, loaded.sequence, loaded.edit),
  );
  const { bytes, assets } = FilmProject.write(saved.sequence);
  const [mask, plate, solid] = JSON.parse(new TextDecoder().decode(bytes)).tracks.flat();
  assert.deepEqual([...assets.keys()], ["test.png"]);
  for (const key of ["solid", "plate", "plate_files", "offset", "plate_keys"])
    assert.ok(!(key in mask), key);
  for (const [key, value] of Object.entries(source)) assert.deepEqual(mask[key], value, key);
  for (const [key, value] of Object.entries(target)) assert.deepEqual(plate[key], value, key);
  assert.deepEqual(solid.solid, [0, 0, 0, 0]);
  assert.ok(!("generator" in solid));
});

test("trim and reverse compose the generator clock without rounding or baking movie keys", () => {
  const generator = { type: "text", text: "Datum" };
  const plate_clock = { first: 60, speed: [-1, 2], rate: [30000, 1001], pictures: false };
  const exportClock = (edit, clock = plate_clock) => {
    const plate = new PlateClip(PlateAsset.solid([0, 0, 0, 0]), {
      ...base,
      generator,
      plate_clock: clock,
    });
    const seq = new ShotSequence([{ ...shot, ...edit, plate }]);
    const spec = JSON.parse(new TextDecoder().decode(FilmProject.write(seq).bytes)).tracks[0][0];
    assert.deepEqual(spec.generator, generator);
    assert.ok(!("offset" in spec || "plate_keys" in spec || "solid" in spec));
    return spec.plate_clock;
  };
  assert.deepEqual(exportClock({ first: 4 }), { ...plate_clock, first: 58 });
  assert.deepEqual(exportClock({ first: 4, last: 28, rate: -2 }), {
    ...plate_clock,
    first: 46,
    speed: [1, 1],
  });
  assert.equal(exportClock({}, null), undefined);
  assert.deepEqual(exportClock({ first: 4 }, null), { first: 4, speed: [1, 1], rate: [24, 1] });
  const freeze = { ...plate_clock, speed: [0, 1] };
  assert.deepEqual(exportClock({ first: 3, rate: 0.5 }, freeze), freeze);
  assert.throws(() => exportClock({ first: 3 }), /whole source frame/);
  assert.throws(() => exportClock({ rate: 0.5 }), /hold/);
});

test("plate layer settings reject malformed controls and competing generator sources", () => {
  const blank = PlateAsset.solid([0, 0, 0, 0]);
  for (const [key, value] of Object.entries({
    generator: { text: "No type" },
    effects: [null],
    transform: { tx: [{ at: 0 }] },
    blend: 1,
    fit_align: [0],
    parent: 3,
    matte_source: "",
    matte_visible: 1,
    track_matte: { clip: "mask", invert: 1 },
  }))
    assert.throws(() => new PlateClip(blank, { ...base, [key]: value }), new RegExp(key));
  const generator = { type: "gradient", from: "#ffffff", to: "#000000" };
  for (const asset of [still, video, PlateAsset.solid([0, 0, 0, 1])])
    assert.throws(() => new PlateClip(asset, { ...base, generator }), /generator/);
});

const pinTrack = JSON.parse(
  readFileSync(new URL("../../examples/bloodshot/deck.track", import.meta.url), "utf8"),
);

test("pinned plates share trimmed native and Wasm clocks while portable edits retain original keys", async () => {
  const rate = [30000, 1001];
  const moviePin = {
    track: pinTrack,
    project_rate: rate,
    pictures: [4, 3, 3, 7, 9, 12],
    picture_blur: 0.25,
  };
  const timePin = { track: pinTrack, project_rate: rate, rate: [8, 1], in: [-1, 2], loss: "hold" };
  const film = {
    rate,
    size: [960, 540],
    tracks: [moviePin, timePin].map((pin) => [
      {
        solid: [1, 0, 0, 1],
        start: 0,
        end: 6,
        pin,
        plate_canvas: [960, 540],
        plate_rect: [160, 94, 640, 352],
      },
    ]),
  };
  const read = async (text) =>
    FilmProject.read([{ name: "pin.json", size: text.length, text: async () => text }], output);
  const loaded = await read(JSON.stringify(film));
  const original = loaded.sequence;
  const items = original.items.map((item) => ({ ...item, first: 2, last: 4 }));
  const trimmed = new ShotSequence(items, rate, original.meta);
  assert.ok(FilmGraphics.required(trimmed), "A solid with only a pin must use MotionMixer");
  const compiled = new FilmGraphics(trimmed);
  const expected = [
    { ...moviePin, pictures: [3, 7, 9] },
    { ...timePin, in: [127, 3750] },
  ];
  for (const [index, placement] of compiled.mixer.placements.entries()) {
    assert.equal(placement.length, 3);
    assert.deepEqual(placement.pin, expected[index]);
  }
  compiled.free();
  const packed = ViewerProject.packSequence(loaded, trimmed, loaded.edit);
  const { sequence } = await ViewerProject.unpack(packed);
  assert.deepEqual(JSON.parse(JSON.stringify(sequence.items.map((s) => s.plate.settings.pin))), [
    moviePin,
    timePin,
  ]);
  const bundle = FilmProject.write(sequence, 1, undefined, true);
  const json = new TextDecoder().decode(bundle.bytes);
  assert.deepEqual(
    JSON.parse(json).tracks.map((row) => row[0].pin),
    expected,
  );
  assert.equal(bundle.assets.size, 0, "No external tracker sidecar");
  assert.ok(Buffer.from(await filmArchive(bundle).arrayBuffer()).includes(bundle.bytes));
  const restored = await read(json);
  assert.deepEqual(
    JSON.parse(JSON.stringify(restored.sequence.entries.map((entry) => entry.pin))),
    expected,
  );
  const scaled = JSON.parse(new TextDecoder().decode(FilmProject.write(sequence, 2).bytes));
  assert.deepEqual(
    scaled.tracks.map((row) => row[0].pin),
    expected,
  );
});

test("pin clock validation rejects unresolved paths, wrong spans, bad ratios and accidental retiming", () => {
  const clip = (extras) =>
    new PlateClip(still, {
      ...base,
      plate_canvas: [960, 540],
      pin: { track: pinTrack, project_rate: [24, 1], ...extras },
    });
  for (const invalid of [
    { rate: [1, 1], path: "deck.track" },
    { rate: [24, 1], in: [1, 0] },
    { rate: [24, 1], project_rate: [0, 1] },
    { rate: [0, 1] },
    { pictures: [1] },
    { pictures: Array(48).fill(-1) },
    { pictures: Array(48).fill(2), rate: [1, 1] },
  ])
    assert.throws(() => clip(invalid), /pin/i);
  const plate = clip({ rate: [8, 1] });
  assert.throws(() => new ShotSequence([{ ...shot, plate, rate: -1 }]), /pinned/);
  assert.throws(() => new ShotSequence([{ ...shot, plate, last: 48 }]), /out frame/);
  const precise = clip({ rate: [8, 1], in: [1, 1_000_000] });
  assert.throws(() => new ShotSequence([{ ...shot, plate: precise, first: 1 }]), /precision/);
  const cut = new ShotSequence([{ ...shot, plate: precise, first: 3 }]);
  assert.deepEqual([...cut.entries[0].pin.in], [1_000_001, 1_000_000]);
});

test("portable v4 keeps WAV and plate pools separate", async () => {
  const wave = Buffer.from(
    "524946462600000057415645666d74201000000001000100401f0000803e00000200100064617461020000000000",
    "hex",
  );
  const doc = {
    fps: 24,
    tracks: [[{ plate: "a.png", start: 0, end: 30 }]],
    sound: [[{ input: "s.wav", start: 0, end: 20 }]],
  };
  const loaded = await FilmProject.read(
    [
      { name: "edit.json", size: 200, text: async () => JSON.stringify(doc) },
      { name: "a.png", size: still.bytes.length, arrayBuffer: async () => still.bytes },
      { name: "s.wav", size: wave.length, arrayBuffer: async () => wave },
    ],
    output,
  );
  const file = ViewerProject.packSequence(loaded, loaded.sequence, loaded.edit, loaded.soundtrack);
  const bytes = Buffer.from(await file.arrayBuffer());
  assert.equal(bytes.readUInt32LE(28), wave.length);
  assert.equal(bytes.readUInt32LE(32), still.bytes.length);
  const restored = await ViewerProject.unpack(file);
  const film = FilmProject.write(restored.sequence, 1, restored.soundtrack);
  const { assets } = film;
  assert.deepEqual(Buffer.from(assets.get("s.wav")), wave);
  assert.deepEqual(Buffer.from(assets.get("a.png")), still.bytes);
  const zip = Buffer.from(await filmArchive(film).arrayBuffer());
  assert.equal(zip.readUInt16LE(zip.length - 12), 3);
  assert.ok(zip.includes(film.bytes) && zip.includes(wave) && zip.includes(still.bytes));
});

test("shutter memory counts each held picture once and checks every tap before decoding", async () => {
  const pool = new PlatePool();
  let decoded = 0;
  const asset = {
    width: 3840,
    height: 2160,
    video: true,
    decoder() {
      decoded++;
      throw Error("decoder reached");
    },
  };
  const plate = { asset, settings: {}, frameTime: (frame) => frame };
  const prepare = (times) =>
    pool.prepare(
      {
        taps: times,
        layers: times.map((frame) => ({ shot: { plate }, frame })),
      },
      () => true,
    );
  await assert.rejects(prepare([0, 1, 2, 3, 4]), /128 MiB/);
  assert.equal(decoded, 0);
  await assert.rejects(prepare(Array(16).fill(0)), /decoder reached/);
  assert.equal(decoded, 1);
});

test("superseded decodes are released before they can paint stale pixels", async () => {
  const pool = new PlatePool();
  const mock = Object.assign(new PlateAsset("pending.png", Uint8Array.of(1)), {
    width: 1,
    height: 1,
  });
  let release,
    closed = 0,
    current = true;
  mock.decoder = () =>
    new Promise((done) => {
      release = () =>
        done({
          close() {
            closed++;
          },
        });
    });
  const sequence = new ShotSequence([{ ...shot, plate: new PlateClip(mock, base) }]);
  const result = pool.prepare(sequence.sample(1), () => current);
  await Promise.resolve();
  current = false;
  release();
  assert.equal(await result, undefined);
  assert.equal(closed, 1);
  pool.clear();
});

test("v6 shares child media and resources and preserves edits at independent rates", async () => {
  const doc = {
    rate: [30000, 1001],
    compositions: {
      detail: {
        rate: [24000, 1001],
        size: [640, 360],
        markers: { cue: 7 },
        shutter_samples: 1,
        shutter_deg: 180,
        luts: { soft: "look.cube" },
        tracks: [
          [{ start: 0, end: 48, plate: "test.png", effects: [{ type: "grade", stops: 1 }] }],
        ],
      },
    },
    luts: { grade: "look.cube" },
    tracks: [
      [{ start: 0, end: 40, plate: "test.png" }],
      [{ start: 0, end: 40, composition: "detail" }],
      [{ start: 6, end: 24, composition: "detail" }],
    ],
  };
  const cube = Uint8Array.of(65, 123, 10);
  const loaded = await FilmProject.read(
    [
      { name: "edit.json", size: 1000, text: async () => JSON.stringify(doc) },
      { name: "test.png", size: still.bytes.length, arrayBuffer: async () => still.bytes },
      { name: "look.cube", size: cube.length, arrayBuffer: async () => cube },
    ],
    output,
  );
  const { items, meta, clock } = loaded.sequence;
  const edited = new ShotSequence(
    [items[0], { ...items[1], first: 3, rate: -1, opacity: 0.75 }, items[2]],
    clock,
    meta,
  );
  const edit = { ...loaded.edit, selected: 1, frame: 9 };
  const file = ViewerProject.packSequence(loaded, edited, edit);
  const data = Buffer.from(await file.arrayBuffer());
  assert.equal(data.readUInt32LE(8), 6);
  assert.equal(data.readUInt32LE(28), 0);
  assert.equal(data.readUInt32LE(32), still.bytes.length);
  assert.equal(data.readUInt32LE(36), cube.length);
  const restored = await ViewerProject.unpack(file);
  assert.equal(restored.soundtrack, undefined);
  assert.equal(restored.edit.selected, 1);
  assert.equal(restored.edit.frame, 9);
  const root = restored.sequence;
  const child = root.meta.compositions.detail;
  assert.equal(child.clock.toString(), "24000/1001");
  assert.equal(child.meta.markers.cue, 7);
  assert.equal(child.meta.shutter_deg, 180);
  assert.equal(child.meta.resources[0].bytes, root.meta.resources[0].bytes);
  assert.equal(child.items[0].plate.asset, root.items[0].plate.asset);
  assert.equal(child.items[0].plate.settings.effects[0].stops, 1);
  assert.equal(root.items[1].plate.asset.sequence, child);
  assert.equal(root.items[2].plate.asset.sequence, child);
  assert.equal(root.sample(9).layers[1].opacity, 0.75);
  for (let i = 0; i < 37; i++) {
    const layer = root.sample(i).layers[1];
    assert.equal(layer.shot.plate.compositionFrame(layer.frame), Math.floor(((39 - i) * 4) / 5));
  }
  const again = ViewerProject.packSequence(restored, root, restored.edit);
  assert.deepEqual(Buffer.from(await again.arrayBuffer()), data);
});

test("v6 rejects dangling and nested references even with a valid checksum", async () => {
  const child = childPlate();
  const plate = new PlateClip(child, { fps: 24, length: 20 });
  const comps = { detail: child.sequence };
  const sequence = new ShotSequence([{ ...shot, plate, last: 19 }], 24, { compositions: comps });
  const loaded = await FilmProject.read(
    [{ name: "in.json", size: 100, text: async () => '{"tracks":[[{"start":0,"end":24}]]}' }],
    output,
  );
  const file = ViewerProject.packSequence(loaded, sequence, loaded.edit);
  assert.equal((await ViewerProject.unpack(file)).sequence.length, 20);
  const header = Buffer.from(await file.slice(0, 40).arrayBuffer());
  const json = await file.slice(40).text();
  for (const change of [
    (m) => (m.shots[0].plate.composition = "constructor"),
    (m) => (m.shots[0].plate.asset = 0),
    (m) => (m.edit.film.compositions.detail.film.compositions = {}),
    (m) => (m.edit.film.compositions.detail.shots = m.shots),
    (m) => (m.edit.film.compositions.detail.shots = [{ ...shot, project: m.source }]),
    (m) => (m.edit.film.compositions.detail.film.resources = [{ name: "font.ttf", asset: 0 }]),
  ]) {
    const manifest = JSON.parse(json);
    change(manifest);
    const bytes = Buffer.from(JSON.stringify(manifest));
    header.writeUInt32LE(bytes.length, 12);
    header.writeUInt32LE(ViewerProject.checksum([bytes]), 24);
    await assert.rejects(
      ViewerProject.unpack(new Blob([header, bytes])),
      /reference|composition|asset/,
    );
  }
});

test("child limits cover total canvases, shared files, IDs and simultaneous float results", () => {
  const asset = childPlate();
  const item = { ...shot, last: 19, plate: new PlateClip(asset, { fps: 24, length: 20 }) };
  const child = asset.sequence;
  const build = (compositions) => new ShotSequence([item], 24, { compositions });
  assert.throws(() => build({}), /composition/);
  assert.throws(() => build({ detail: childPlate().sequence }), /mismatched/);
  assert.throws(() => build({ detail: child, "bad path": child }), /identifier/);
  assert.throws(() => build({ detail: child, a: child, b: child, c: child, d: child }), /four/);
  const full = new ShotSequence(child.items, child.clock, { size: [3840, 2160] });
  assert.throws(() => build({ detail: child, full }), /canvas/);
  const big = new PlateClip(PlateAsset.composition("full", full), { fps: 24, length: 20 });
  assert.throws(
    () =>
      new ShotSequence(
        [
          { ...item, plate: big },
          { ...item, plate: big, track: 1 },
        ],
        24,
        { compositions: { full } },
      ),
    /128 MiB/,
  );
  const resources = Array.from({ length: 256 }, (_, i) => ({
    name: i + ".cube",
    bytes: Uint8Array.of(i),
  }));
  const other = new ShotSequence(child.items, child.clock, { size: [16, 16], resources });
  const meta = { compositions: { detail: child, other } };
  assert.doesNotThrow(() => new ShotSequence([item], 24, { ...meta, resources }));
  assert.throws(
    () =>
      new ShotSequence([item], 24, {
        ...meta,
        resources: [{ name: "extra.cube", bytes: Uint8Array.of(1) }],
      }),
    /256/,
  );
});
