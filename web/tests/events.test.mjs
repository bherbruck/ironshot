import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

const scripts = [
  "timeline",
  "audio",
  "movie-clock",
  "plate",
  "sequence",
  "events",
  "bloodshot",
  "film",
]
  .map((name) => readFileSync(new URL("../" + name + ".js", import.meta.url), "utf8"))
  .join("\n");
const {
  BloodshotEvents: Events,
  FilmProject,
  PlateAsset,
  ViewerProject,
  ShotSequence,
  MovieClock,
} = runInNewContext(
  scripts +
    "\n({BloodshotEvents, FilmProject, PlateAsset, ViewerProject, ShotSequence, MovieClock})",
  {
    Blob,
    TextEncoder,
    TextDecoder,
    wasm_bindgen: {
      ramp_clock(json, n, d, first, duration) {
        assert.deepEqual([n, d, first, duration], [24, 1, 1, 3]);
        return Float64Array.from([7, ...[1, 3, 5, 7].flatMap((p) => [p, p / 24])]);
      },
    },
  },
);
const presentation = MovieClock.presentation.bind(MovieClock);
MovieClock.presentation = (movie) =>
  movie.name === "source.mp4" ? [0.007, 0.029, 0.049, 0.086, 0.11, 0.125] : presentation(movie);
PlateAsset.prototype.decoder = async function () {
  return {
    source: this.video
      ? { videoWidth: 16, videoHeight: 16, duration: 1 }
      : { width: 16, height: 16 },
    close() {},
  };
};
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
const plain = (obj) => JSON.parse(JSON.stringify(obj));
const json = (name, doc) => ({ name, size: 4096, text: async () => JSON.stringify(doc) });
const file = (name) => {
  const bytes = name.endsWith(".png")
    ? Buffer.from("89504e470d0a1a0a0000000d494844520000001000000010", "hex")
    : new Uint8Array([1]);
  return { name, size: bytes.length, arrayBuffer: async () => bytes };
};
const files = Array.from({ length: 8 }, (_, i) => file("take" + (100 + i) + ".png"));
const open = (doc, assets = files) => FilmProject.read([json("edit.json", doc), ...assets], output);
const pack = (project) =>
  ViewerProject.unpack(
    ViewerProject.packSequence(project, project.sequence, project.edit, project.soundtrack),
  );
const event = (picture, options = {}) => ({
  id: "e" + picture,
  kind: "strike",
  picture,
  ...options,
});
const clip = (id, options = {}) => ({
  id,
  src: "take",
  at: 0,
  in: 0,
  duration: 8,
  track: 0,
  audio: false,
  ...options,
});
const edit = (events, clips = [clip("pass")]) => ({
  version: 1,
  size: [16, 16],
  rate: "24",
  media: {
    take: {
      type: "image_sequence",
      pattern: "take%03d.png",
      count: 8,
      frame_origin: 100,
      rate: "24",
      events,
    },
  },
  clips,
});
const summary = (result) =>
  plain(result.events.map((e) => [e.id, e.frame, e.occurrence, e.occurrences, e.sample_48k]));

test("direct resolution sorts hits, uses nearest-even 48kHz boundaries, and reports skipped pictures", () => {
  const source = [
    event(3),
    event(1, { id: "x", sub_frame_ppm: 500000 }),
    event(1, { id: "a", sample_offset: -2, sub_frame_ppm: 1 }),
    event(2, { kind: "other" }),
  ];
  const result = Events.resolve(
    source,
    [
      { frame: 1, picture: 1 },
      { frame: 0, picture: null },
    ],
    [30000, 1001],
    -20,
    { kind: "strike" },
  );
  assert.deepEqual(summary(result), [
    ["a", 1, 0, 1, 1600],
    ["x", 1, 0, 1, 2402],
  ]);
  assert.deepEqual(plain(result.trimmed_out), ["e3"]);
  assert.equal(result.events[0].source_frame, -19);
});

test("image events survive v1 import, portable projects, native film export and recuts", async () => {
  const raw = event(2, {
    tags: ["steel"],
    world_pos_mm: [-2, 4, 8],
    uv_ppm: [0, 1000000],
    intensity_ppm: 1,
    meta: { secret: "blue", enabled: true, rank: 3 },
  });
  const project = await open(edit([raw], [clip("pass", { at: 3, speed: "1/2" })]));
  for (const { sequence } of [project, await pack(project)]) {
    const film = JSON.parse(new TextDecoder().decode(FilmProject.write(sequence).bytes));
    assert.deepEqual(film.events.take, { frame_origin: 100, events: [raw] });
    assert.deepEqual(film.tracks[0][0].event_source, { media: "take", clip: "pass" });
    const hits = Events.sample(sequence);
    assert.deepEqual(summary(hits), [
      ["e2", 7, 0, 2, 14000],
      ["e2", 8, 1, 2, 16000],
    ]);
    const hit = hits.events[0];
    assert.equal(hit.source_frame, 102);
    assert.equal(hit.sub_frame_ppm, 0);
    assert.equal(hit.sample_offset, 0);
    assert.equal(hit.meta, undefined);
    for (const key of ["world_pos_mm", "uv_ppm", "intensity_ppm", "tags"])
      assert.deepEqual(plain(hit[key]), raw[key]);
    const recut = new ShotSequence(
      [{ ...sequence.items[0], first: 4, rate: -1 }],
      sequence.clock,
      sequence.meta,
    );
    assert.deepEqual(plain(Events.sample(recut).events.map((e) => e.frame)), [5, 6]);
  }
});

test("map events follow held, skipped, reverse and ramp clocks independently", async () => {
  const doc = edit(undefined, [
    clip("hold", { duration: 4, in: 1, speed: 0 }),
    clip("reverse", { at: 4, duration: 4, speed: -2, in: 7 }),
    clip("ramp", {
      at: 8,
      duration: 3,
      in: 1,
      ramp: {
        keys: [
          { at: 0, speed: "2" },
          { at: 3, speed: "2" },
        ],
      },
    }),
  ]);
  doc.events = { take: [event(1, { sub_frame_ppm: 250000 }), event(2)] };
  const { sequence } = await open(doc);
  const hits = Events.sample(sequence);
  assert.deepEqual(summary(hits), [
    ["e1", 0, 0, 4, 500],
    ["e1", 1, 1, 4, 2500],
    ["e1", 2, 2, 4, 4500],
    ["e1", 3, 3, 4, 6500],
    ["e1", 7, 0, 1, 15500],
    ["e1", 8, 0, 1, 16500],
  ]);
  assert.deepEqual(plain(hits.trimmed_out), ["e2", "e2", "e2"]);
  assert.deepEqual(
    plain(Events.sample(sequence, { step: 2, id: "e1" }).events.map((e) => e.frame)),
    [0, 2, 8],
  );
  assert.equal(
    Events.sample(sequence, { clip: "reverse", media: "take", start: 5, end: 8 }).events.length,
    1,
  );
});

test("real MP4 sample times hold the coupling spacer on frames 12 and 13", async () => {
  const bytes = readFileSync(new URL("../../examples/bloodshot/coupling.mp4", import.meta.url));
  const doc = edit(undefined, [clip("assembly", { speed: "1/2", duration: 16 })]);
  doc.media.take = "coupling.mp4";
  doc.events = { take: [event(6, { id: "spacer", sub_frame_ppm: 250000 })] };
  const { sequence } = await open(doc, [
    { name: "coupling.mp4", size: bytes.length, arrayBuffer: async () => bytes },
  ]);
  assert.deepEqual(summary(Events.sample(sequence)), [
    ["spacer", 12, 0, 2, 24500],
    ["spacer", 13, 1, 2, 26500],
  ]);
});

test("movie events distinguish presentation times from ordinal pictures", async () => {
  for (const [clock, expected] of [
    ["time", [0, 1, 3, 5]],
    ["pictures", [0, 1, 2, 3]],
  ]) {
    const doc = edit(undefined, [clip("moving", { clock, duration: 4 })]);
    doc.media.take = "source.mp4";
    doc.events = { take: Array.from({ length: 6 }, (_, i) => event(i)) };
    const { sequence } = await open(doc, [file("source.mp4")]);
    assert.deepEqual(plain(Events.sample(sequence).events.map((e) => e.picture)), expected);
    doc.events.take.push(event(6));
    await assert.rejects(open(doc, [file("source.mp4")]), /exceeds the source/);
  }
});

test("linked compositions expose both parent and child frame indices", async () => {
  const child = edit([event(3, { sub_frame_ppm: 250000 })]);
  const parent = edit(undefined, [clip("backwards", { in: 5, speed: -1, duration: 6 })]);
  parent.media.take = { type: "comp", path: "unit.json" };
  const project = await open(parent, [json("unit.json", child), ...files]);
  for (const { sequence } of [project, await pack(project)]) {
    const hits = Events.sample(sequence);
    assert.deepEqual(summary(hits), [["e3", 2, 0, 1, 5500]]);
    const { outer, composition, comp_frame, clip: clipId } = hits.events[0];
    assert.deepEqual([outer, composition, comp_frame, clipId], ["backwards", "take", 3, "pass"]);
  }
});

test("event sources reject invalid IDs, bounds, tags, fields and metadata", () => {
  for (const invalid of [
    { id: "" },
    { kind: "a\nb" },
    { picture: 8 },
    { picture: 0.5 },
    { tags: ["a", "a"] },
    { world_pos_mm: [1, 2] },
    { uv_ppm: [0, -1] },
    { intensity_ppm: 1000001 },
    { meta: { a: [1] } },
    { sample_offset: -480001 },
    { sub_frame_ppm: 1000000 },
    { unknown: 0 },
  ])
    assert.throws(() => Events.fromProject(edit([event(1, invalid)])), /events/);
  assert.throws(() => Events.fromProject(edit([event(1), event(1)])), /duplicate/);
  assert.throws(() => Events.fromProject({ ...edit([]), events: { take: [] } }), /both inline/);
  assert.throws(() => Events.fromProject({ ...edit([]), events: { absent: [] } }), /unknown media/);
  assert.throws(
    () => Events.fromProject({ media: { take: { type: "solid", events: [] } } }),
    /sequence/,
  );
  assert.throws(() => Events.source({ media: "other", clip: "pass" }, {}), /Unknown event source/);
});
