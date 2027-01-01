import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

const source = ["timeline", "audio", "plate", "sequence", "bloodshot", "film"]
  .map((name) => readFileSync(new URL("../" + name + ".js", import.meta.url), "utf8"))
  .join("\n");
const { Bloodshot, FilmProject, ViewerProject, PlateAsset, PlateClock, FrameRate } =
  runInNewContext(
    source + "\n({Bloodshot,FilmProject,ViewerProject,PlateAsset,PlateClock,FrameRate})",
    { Blob, TextEncoder, TextDecoder },
  );
// The browser integration test exercises real decoders. Node uses the
// original media bytes but stands in for the browser's metadata callback.
PlateAsset.prototype.decoder = async function () {
  const bytes = Buffer.from(this.bytes);
  const mvhd = bytes.indexOf("mvhd");
  const source = this.video
    ? {
        videoWidth: 960,
        videoHeight: 540,
        duration: bytes.readUInt32BE(mvhd + 20) / bytes.readUInt32BE(mvhd + 16),
      }
    : { width: bytes.readUInt32BE(16), height: bytes.readUInt32BE(20) };
  return {
    source,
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
const example = (name) =>
  readFileSync(new URL("../../examples/bloodshot/" + name, import.meta.url));
const edit = JSON.parse(example("edit.json"));
const file = (name, data) => ({ name, size: data.length, arrayBuffer: async () => data });
const files = ["airflow.mp4", "coupling.mp4", "openpbr.png"].map((name) =>
  file(name, example(name)),
);
const read = (doc, assets = files) =>
  FilmProject.read(
    [{ name: "edit.json", size: 4096, text: async () => JSON.stringify(doc) }, ...assets],
    output,
  );
const exportFilm = (seq) => JSON.parse(new TextDecoder().decode(FilmProject.write(seq).bytes));
const pack = async (project) =>
  ViewerProject.unpack(
    ViewerProject.packSequence(project, project.sequence, project.edit, project.soundtrack),
  );
const plain = (obj) => JSON.parse(JSON.stringify(obj));

test("coating.json retains all 16 stacked tracks, isolated typography and generator clocks", async () => {
  const input = JSON.parse(example("coating.json"));
  const original = structuredClone(input);
  const opened = [];
  const { film, names } = await Bloodshot.read(input, {
    async plate(name) {
      opened.push(name);
      return PlateAsset.open(name, example(name));
    },
  });
  assert.deepEqual(opened, ["coated.mp4"]);
  assert.deepEqual(input, original);
  assert.deepEqual(plain(film.rate), [24, 1]);
  assert.equal(film.tracks.length, 16);
  assert.deepEqual(plain(film.groups), input.groups);
  assert.deepEqual(plain(film.group_canvas), [960, 540]);
  assert.deepEqual(plain(film.markers), { explode: 26, seated: 72 });
  for (const clip of input.clips) {
    const [shot] = film.tracks[clip.track];
    assert.equal(names.get(shot), clip.id);
    assert.deepEqual(plain(shot.plate_canvas), input.size);
    assert.equal(shot.parent, clip.parent);
    assert.equal(shot.start, 0);
    assert.equal(shot.end, 144);
    if (clip.rect)
      assert.deepEqual(
        plain(shot.plate_rect),
        clip.rect.map((x, i) => x / input.size[i % 2]),
      );
    const media = input.media[clip.src];
    if (typeof media === "string") {
      assert.equal(shot.plate, media);
    } else if (media.type === "solid" && !media.radius) {
      assert.equal(shot.solid.length, 4);
      assert.equal(shot.plate_clock, undefined);
    } else {
      assert.deepEqual(plain(shot.generator), media);
      assert.equal(shot.fit, "stretch");
      assert.deepEqual(plain(shot.plate_clock), { first: 0, speed: [1, 1], rate: [24, 1] });
    }
  }
});

const clip = (id, src, track, patch = {}) => ({
  id,
  src,
  track,
  at: 0,
  in: 0,
  duration: 12,
  ...patch,
});
function compositionFrames(shot) {
  const length = shot.end - shot.start;
  const mapping = new PlateClock(shot.plate_clock, length);
  const clock = FrameRate.from(shot.plate_rate);
  return Array.from({ length }, (_, i) => PlateClock.frameAt(mapping.time(i), clock));
}

test("motion.json resolves each child once, retaining local filenames, shot identities and clocks", async () => {
  const input = JSON.parse(example("motion.json"));
  const opened = new Map(),
    assets = [];
  const root = {
    async child(path) {
      assert.ok(!opened.has(path), "read each linked film once");
      const pool = {
        async manifest() {
          return JSON.parse(example(path));
        },
        async plate(name) {
          assets.push([path, name]);
          return PlateAsset.open(name, example(name));
        },
      };
      opened.set(path, pool);
      return pool;
    },
  };
  const { film, names, warning, childPools } = await Bloodshot.read(input, root);
  assert.equal(warning, "");
  assert.deepEqual(assets, [
    ["assembly.json", "coupling.mp4"],
    ["alloy.json", "openpbr.png"],
    ["fan.json", "airflow.mp4"],
  ]);
  assert.equal(childPools.size, 3);
  assert.deepEqual(plain(film.markers), { assembly: 0, alloy: 48, fan: 96 });
  for (const id of ["assembly", "alloy", "fan"]) {
    const child = film.compositions[id];
    assert.equal(childPools.get(id), opened.get(id + ".json"));
    assert.deepEqual(plain(child.size), [768, 460]);
    assert.deepEqual(plain(child.rate), [24, 1]);
    assert.equal("sound" in child, false);
    const last = child.tracks.at(-1)[0];
    assert.equal(names.get(last), id);
    assert.equal(last.end, 116);
    assert.equal(child.tracks[0][0].effects[0].type, "frame");
  }
  const cards = film.tracks.flat().filter((shot) => shot.composition);
  assert.equal(cards.length, 6);
  for (const shot of cards) {
    const original = input.clips.find((c) => c.id === names.get(shot));
    assert.equal(shot.composition, original.src);
    assert.deepEqual(plain(shot.transform), original.transform);
    assert.deepEqual(plain(shot.plate_rate), [24, 1]);
    assert.deepEqual(plain(shot.plate_clock), {
      first: original.in,
      speed: [1, 1],
      rate: [30000, 1001],
    });
    assert.deepEqual(
      compositionFrames(shot),
      Array.from({ length: original.duration }, (_, i) =>
        Math.floor(((original.in + i) * 1001 * 24) / 30000),
      ),
    );
  }
});

test("the editor loads the motion project and shares linked clips across cards", async () => {
  const documents = ["fan.json", "motion.json", "assembly.json", "alloy.json"].map((name) => {
    const data = example(name);
    return { name, size: data.length, text: async () => data.toString() };
  });
  const { sequence } = await FilmProject.read([...files, ...documents], output);
  assert.equal(sequence.length, 144);
  assert.equal(sequence.items.length, 11);
  const fan = sequence.meta.compositions.fan;
  const card = sequence.items.find((shot) => shot.name === "card3");
  assert.equal(card.plate.asset.sequence, fan);
  assert.equal(card.plate.compositionFrame(0), 24);
  assert.equal(card.plate.compositionFrame(113), 114);
  assert.equal(fan.items[1].name, "fan");
});

// The native tests/compositions.rs fixture maps a 30000/1001 parent to a
// 24000/1001 child. Its last partial source interval is still a valid seek.
const parentEdit = () => ({
  version: 1,
  rate: "30000/1001",
  size: [32, 16],
  media: { unit: { type: "comp", path: "assets/unit.json" } },
  clips: [
    clip("ahead", "unit", 0, { at: 1, duration: 4 }),
    clip("backwards", "unit", 0, { at: 5, in: 3, duration: 4, speed: -1, audio: false }),
    clip("hold", "unit", 0, { at: 9, in: 2, duration: 3, speed: 0, audio: false }),
  ],
});
const childEdit = () => ({
  version: 1,
  rate: "24000/1001",
  size: [16, 16],
  media: { paper: { type: "solid" } },
  clips: [clip("art", "paper", 0, { duration: 3 })],
});
const link = (parent, child, assets = {}) =>
  Bloodshot.read(parent, {
    async child() {
      return { manifest: async () => child, ...assets };
    },
  });

test("independent v1 parent and child shutters survive portable and native export", async () => {
  const parent = { ...parentEdit(), shutter_samples: 8, shutter_deg: 144 };
  const child = {
    ...childEdit(),
    shutter_samples: 16,
    shutter_deg: 360,
    groups: { stabilizer: { shutter: false, transform: { tx: 2 } } },
  };
  child.clips[0].parent = "stabilizer";
  const project = await read(parent, [
    { name: "unit.json", size: 4096, text: async () => JSON.stringify(child) },
  ]);
  for (const { sequence } of [project, await pack(project)]) {
    const doc = exportFilm(sequence);
    assert.equal(doc.shutter_samples, parent.shutter_samples);
    assert.equal(doc.shutter_deg, parent.shutter_deg);
    assert.equal(doc.compositions.unit.shutter_samples, child.shutter_samples);
    assert.equal(doc.compositions.unit.shutter_deg, child.shutter_deg);
    assert.deepEqual(doc.compositions.unit.groups, child.groups);
    assert.equal(doc.compositions.unit.tracks[0][0].parent, "stabilizer");
  }
});

test("v1 requires complete integer shutter pairs and only allows group overrides", async () => {
  for (const invalid of [
    { shutter_samples: 1 },
    { shutter_deg: 0 },
    { shutter_samples: null, shutter_deg: null },
    { shutter_samples: 0, shutter_deg: 180 },
    { shutter_samples: 17, shutter_deg: 180 },
    { shutter_samples: 2.5, shutter_deg: 180 },
    { shutter_samples: 8, shutter_deg: -1 },
    { shutter_samples: 8, shutter_deg: 361 },
    { shutter_samples: 8, shutter_deg: 90.5 },
  ]) {
    await assert.rejects(link({ ...parentEdit(), ...invalid }, childEdit()), /shutter/i);
    await assert.rejects(
      link(parentEdit(), { ...childEdit(), ...invalid }),
      /Media unit.*shutter/i,
    );
  }
  const parent = parentEdit();
  parent.clips[0].shutter = false;
  await assert.rejects(link(parent, childEdit()), /shutter/);
});

test("composition clips sample independent rational clocks through forward, reverse and frozen cuts", async () => {
  const { film } = await link(parentEdit(), childEdit());
  const [ahead, backwards, hold] = film.tracks[0];
  assert.deepEqual(compositionFrames(ahead), [0, 0, 1, 2]);
  assert.deepEqual(compositionFrames(backwards), [2, 1, 0, 0]);
  assert.deepEqual(compositionFrames(hold), [1, 1, 1]);
  const parent = parentEdit();
  parent.clips = [clip("slow", "unit", 0, { duration: 8, speed: "1/2" })];
  const slow = await link(parent, childEdit());
  assert.deepEqual(compositionFrames(slow.film.tracks[0][0]), [0, 0, 0, 1, 1, 2, 2, 2]);
  parent.clips[0].duration = 9;
  await assert.rejects(link(parent, childEdit()), /source range exceeds composition/);
});

test("composition ranges use exclusive child boundaries truncated to nanoseconds", async () => {
  const child = childEdit(),
    parent = parentEdit();
  child.rate = parent.rate = 3;
  child.clips[0].duration = 1;
  parent.clips = [clip("subframe", "unit", 0, { duration: 2, speed: "999999998/1000000000" })];
  const { film } = await link(parent, child);
  assert.deepEqual(compositionFrames(film.tracks[0][0]), [0, 0]);
  parent.clips[0].speed = "999999999/1000000000"; // Exactly 333333333 ns, the child's end.
  await assert.rejects(link(parent, child), /source range exceeds composition/);
});

test("composition links reject invalid graphs, over-budget canvases and out-of-range mappings", async () => {
  for (const [patch, pattern] of [
    [{ in: 1 }, /source range exceeds composition/],
    [{ clock: "pictures" }, /parent time clock/],
    [{ speed: -1, audio: false }, /before frame zero/],
    [{ speed: 0 }, /audio:false/],
  ]) {
    const parent = parentEdit();
    Object.assign(parent.clips[0], patch);
    await assert.rejects(link(parent, childEdit()), pattern);
  }
  await assert.rejects(link(parentEdit(), parentEdit()), /one level/);
  await assert.rejects(link(parentEdit(), { tracks: [] }), /Bloodshot v1/);
  await assert.rejects(link(parentEdit(), { ...childEdit(), clips: [] }), /1 to 64/);
  await assert.rejects(link(parentEdit(), { ...childEdit(), size: [3840, 2162] }), /8,294,400/);
  const parent = parentEdit();
  for (let i = 1; i <= 4; i++) parent.media["extra" + i] = { type: "comp", path: i + ".json" };
  await assert.rejects(link(parent, childEdit()), /at most four/);
  await assert.rejects(link(parent, { ...childEdit(), size: [1920, 1082] }), /8,294,400/);
  await assert.rejects(
    Bloodshot.read(parentEdit(), {
      async child() {
        throw Error("Missing unit.json");
      },
    }),
    /Media unit.*Missing unit.json/,
  );
});

const layered = () => ({
  version: 1,
  size: [960, 540],
  rate: "30000/1001",
  groups: {
    root: { isolate: true, blend: "screen", transform: { opacity: 0.8 } },
    child: { parent: "root", transform: { rotation: 5 } },
  },
  media: {
    guide: {
      type: "path",
      viewbox: [200, 80],
      commands: [
        ["M", 0, 40],
        ["L", 200, 40],
      ],
      stroke: "#ffffff",
      stroke_width: 3,
    },
    title: { type: "text", text: "Edge", size: 20, text_path: "guide" },
    matte: { type: "solid", alpha: 0.5 },
    sky: { type: "gradient", from: "#000000", to: "#ffffff" },
    image: "openpbr.png",
    grade: "looks/Neutral.CUBE",
  },
  clips: [
    clip("subject", "title", 2, {
      parent: "child",
      in: 18,
      speed: "-3/2",
      audio: false,
      matte: { clip: "mask", mode: "luma", invert: true },
      transform: {
        scale_x: 0.8,
        tx: [
          { at: 0, value: 20 },
          { at: 10, value: 60 },
        ],
      },
      effects: [
        { type: "grade", stops: 1 },
        { type: "lut", src: "grade", space: "srgb", strength: 0.75 },
      ],
      blend: "soft_light",
    }),
    clip("mask", "matte", 3, { parent: "root", matte_visible: true }),
    clip("ground", "image", 0, {
      fit: "cover",
      fit_align: [
        0.25,
        [
          { at: 0, value: 0 },
          { at: 8, value: 1 },
        ],
      ],
      blend: "multiply",
    }),
    clip("falloff", "sky", 1, { parent: "root", matte: { clip: "mask" } }),
  ],
});
const lower = (doc) =>
  Bloodshot.read(doc, {
    async plate(name) {
      assert.equal(name, "openpbr.png");
      return { video: false };
    },
  });

test("embedded text guide, matte references and effect media survive v1 conversion", async () => {
  const input = layered();
  const { film } = await lower(input);
  const [background, falloff, subject, mask] = film.tracks.flat();
  assert.deepEqual(plain(film.luts), { grade: "looks/Neutral.CUBE" });
  assert.deepEqual(plain(subject.generator.text_path), input.media.guide);
  assert.equal(input.media.title.text_path, "guide");
  assert.deepEqual(plain(subject.plate_clock), { first: 18, speed: [-3, 2], rate: [30000, 1001] });
  assert.equal(subject.parent, "child");
  assert.equal(subject.blend, "soft_light");
  assert.deepEqual(plain(subject.transform), input.clips[0].transform);
  assert.deepEqual(plain(subject.effects), input.clips[0].effects);
  assert.equal(mask.matte_source, "mask");
  assert.equal(mask.matte_visible, true);
  assert.deepEqual(plain(subject.track_matte), input.clips[0].matte);
  assert.deepEqual(plain(falloff.track_matte), { clip: "mask", mode: "alpha", invert: false });
  assert.deepEqual(plain(background.fit_align), input.clips[2].fit_align);
  assert.equal(background.blend, "multiply");
});

test("hidden matte producers can sit between isolated layers while a visible interruption fails", async () => {
  const doc = layered();
  doc.clips[1].matte_visible = false;
  const { film } = await lower(doc);
  assert.equal(film.tracks[3][0].matte_source, "mask");
  assert.equal(film.tracks[3][0].matte_visible, false);
  doc.clips[0].track = 4;
  doc.clips.push(clip("unrelated", "guide", 2, { at: 12 }));
  await lower(doc);
  doc.clips.at(-1).at = 11;
  await assert.rejects(lower(doc), /interrupts isolated group/);
});

test("all native blend modes and ordered effect stacks transfer into film fields", async () => {
  const modes = [
    "normal",
    "screen",
    "multiply",
    "difference",
    "add",
    "darken",
    "lighten",
    "overlay",
    "soft_light",
    "matte",
  ];
  const effects = [
    { type: "invert" },
    { type: "blur", radius: 2 },
    { type: "drop_shadow", radius: 4 },
  ];
  const doc = layered();
  doc.clips = modes.map((blend, i) => clip("layer" + i, "sky", i, { blend, effects }));
  const { film } = await lower(doc);
  for (const [i, [shot]] of film.tracks.entries()) {
    assert.equal(shot.blend, modes[i]);
    assert.deepEqual(plain(shot.effects), effects);
  }
});

test("reject missing guides, unknown LUTs, invalid matte or isolation graphs and oversized edits", async () => {
  for (const [change, reason] of [
    [(p) => (p.media.title.text_path = "image"), /text_path/],
    [(p) => delete p.media.grade, /LUT grade/],
    [(p) => (p.groups.root.parent = "child"), /cycle/],
    [(p) => (p.groups.child.isolate = true), /Nested/],
    [(p) => (p.clips[0].parent = "absent"), /Unknown parent/],
    [(p) => (p.clips[0].matte.clip = "absent"), /matte source/],
    [(p) => (p.clips[0].matte.clip = "ground"), /isolation boundary/],
    [(p) => (p.clips[1].matte = { clip: "subject" }), /itself be masked/],
    [(p) => (p.clips[0].matte.mode = "green"), /alpha or luma/],
    [(p) => (p.clips[0].in = 0), /before frame zero/],
    [(p) => (p.clips[2].fit = "stretch"), /fit_align/],
    [(p) => (p.clips[0].effects = Array(17).fill({ type: "invert" })), /16 typed effects/],
  ]) {
    const doc = layered();
    change(doc);
    await assert.rejects(lower(doc), reason);
  }
  const doc = layered();
  doc.clips = Array.from({ length: 32 }, (_, i) => clip("line" + i, "guide", i));
  assert.equal((await lower(doc)).film.tracks.length, 32);
  doc.clips.push(clip("extra", "guide", 32));
  await assert.rejects(lower(doc), /32 picture shots/);
});

test("the shipped Bloodshot edit resolves real media, markers and fractional source clocks", async () => {
  const project = await read(edit);
  const reopened = await pack(project);
  const native = exportFilm(reopened.sequence);
  const imported = await read(native);
  for (const { sequence } of [project, reopened, imported]) {
    assert.equal(sequence.length, 216);
    assert.deepEqual(plain(sequence.meta.size), [960, 540]);
    assert.deepEqual(plain(sequence.meta.markers), {
      assembly: 0,
      finish: 98,
      fan: 144,
      last: 215,
    });
    assert.equal(sequence.clock.toString(), "30000/1001");
    assert.equal(sequence.tracks.length, 4);
    assert.equal(sequence.items[0].plate.asset.hex, "#091225");
    assert.equal(sequence.items[1].plate.frameTime(2), (12 * 1001) / 30000);
    assert.equal(sequence.sample(90).layers[2].opacity, 0.5);
    assert.equal(sequence.sample(90).layers[1].shot.plate.asset.name, "coupling.mp4");
    assert.equal(sequence.sample(143).layers[2].shot.plate.asset.name, "airflow.mp4");
    assert.equal(sequence.sample(215).layers[1].opacity, 1 / 9);
  }
  assert.deepEqual(plain(reopened.sequence.items.map((x) => x.name)), [
    "studio",
    "explode",
    "rings",
    "blades",
  ]);
  assert.deepEqual(native.tracks[1][0].plate_clock, {
    first: 9,
    speed: [3, 2],
    rate: [30000, 1001],
  });
  assert.equal(FilmProject.write(reopened.sequence).assets.size, 3);
  assert.equal(native.frame_locked, true);
});

test("solid-only edits round-trip without a dummy file and retain cropped alpha", async () => {
  const project = await read(
    {
      ...edit,
      media: { bg: { type: "solid", color: "#34567880" } },
      markers: {},
      clips: [{ ...edit.clips[0], src: "bg", track: 8, rect: [48, 54, 480, 270] }],
    },
    [],
  );
  const { sequence } = await pack(project);
  const plate = sequence.items[0].plate;
  assert.equal(plate.asset.hex, "#345678");
  assert.equal(plate.asset.solid[3], 128 / 255);
  const doc = exportFilm(sequence);
  assert.deepEqual(doc.tracks[0][0].plate_rect, [0.05, 0.1, 0.5, 0.5]);
  assert.equal(doc.tracks[0][0].fit, "stretch");
  assert.equal(FilmProject.write(sequence).assets.size, 0);
});

function oneSecondWav() {
  const wav = Buffer.alloc(16044);
  Buffer.from(
    "52494646a43e000057415645666d74201000000001000100401f0000803e00000200100064617461803e0000",
    "hex",
  ).copy(wav);
  return wav;
}

test("linked films keep local shutter and markers but extend transparent tails without mixing child sound", async () => {
  const child = childEdit();
  Object.assign(child, {
    shutter_samples: 1,
    shutter_deg: 120,
    markers: { tail: { clip: "tail", edge: "end", offset: -1 } },
  });
  child.media.audio = "local.wav";
  child.clips.push(clip("tail", "audio", 1, { duration: 12 }));
  const parent = parentEdit();
  parent.clips = [clip("window", "unit", 0, { duration: 15 })];
  const { film, names, warning } = await link(parent, child, {
    async model(name, audio) {
      assert.equal(audio, true);
      assert.equal(name, "local.wav");
      return { name, bytes: oneSecondWav() };
    },
  });
  const linked = film.compositions.unit;
  assert.match(warning, /picture only/);
  assert.equal(linked.shutter_samples, 1);
  assert.equal(linked.shutter_deg, 120);
  assert.equal(linked.markers.tail, 11);
  assert.equal("sound" in linked, false);
  assert.equal(film.sound.length, 0);
  assert.equal(names.get(linked.tracks[0][0]), "art");
  assert.deepEqual(plain(linked.tracks[1][0]), {
    start: 3,
    end: 12,
    solid: [0, 0, 0, 0],
    fit: "stretch",
  });
  assert.equal(compositionFrames(film.tracks[0][0]).at(-1), 11);
});

test("reverse and hold clocks stay exact, WAV tails extend the visible range", async () => {
  const wav = oneSecondWav();
  const doc = {
    ...edit,
    rate: 24,
    media: { ...edit.media, wav: "s.wav" },
    markers: {},
    clips: [
      { ...edit.clips[1], id: "rev", track: 4, duration: 12, in: 26, speed: "-3/2", audio: false },
      {
        ...edit.clips[1],
        id: "still",
        track: 4,
        in: 40,
        at: 12,
        duration: 6,
        speed: 0,
        audio: false,
      },
      { id: "sound", track: 5, at: 5, src: "wav", duration: 20, in: 2, speed: "1/2", gain_db: -3 },
    ],
  };
  const project = await pack(await read(doc, [...files, file("s.wav", wav)]));
  const { sequence, soundtrack } = project;
  assert.equal(sequence.length, 25);
  assert.equal(sequence.items[0].plate.frameTime(6), 17 / 24);
  assert.equal(sequence.items[1].plate.frameTime(5), 40 / 24);
  assert.equal(sequence.items[2].plate.asset.solid[3], 0);
  assert.equal(soundtrack.clips[0].gain_db, -3);
  assert.deepEqual(plain(soundtrack.clips[0].keys), [
    [0, 2 / 24],
    [20, 0.5],
  ]);
});

test("a negative-origin image sequence preserves exact picture order and relative paths", async () => {
  const media = {
    series: {
      type: "image_sequence",
      rate: "24000/1001",
      pattern: "plates/p_%03d.png",
      count: 3,
      frame_origin: -1,
    },
  };
  const clip = {
    id: "plates",
    src: "series",
    at: 0,
    track: 1,
    in: 1,
    duration: 2,
    clock: "pictures",
  };
  const names = ["p_-01.png", "p_000.png", "p_001.png"];
  const assets = names.map((n) => file(n, example("openpbr.png")));
  const doc = { ...edit, markers: {}, media, clips: [clip] };
  const project = await pack(await read(doc, assets));
  const plate = project.sequence.items[0].plate;
  assert.equal(plate.asset.frames.length, 3);
  assert.equal(plate.frameTime(0), 1001 / 24000);
  assert.equal(plate.frameTime(1), 2002 / 24000);
  const spec = exportFilm(project.sequence).tracks[0][0];
  assert.deepEqual(spec.plate_files, names);
  assert.deepEqual(spec.plate_rate, [24000, 1001]);
  assert.deepEqual(spec.plate_clock.rate, [24000, 1001]);
  await assert.rejects(read(doc, assets.slice(0, 2)), /Missing plate/);
  await assert.rejects(read({ ...doc, clips: [{ ...clip, duration: 3 }] }, assets), /ends at/);
});

test("unsupported v1 fields, unresolved files and invalid source spans fail before replacing the edit", async () => {
  await assert.rejects(read(edit, []), /explode.*Missing plate coupling.mp4/);
  await assert.rejects(read({ ...edit, markers: { here: { clip: "unknown" } } }), /anchor/);
  await assert.rejects(read({ ...edit, events: [{}] }), /events/);
  for (const [patch, message] of [
    [{ speed: -1 }, /audio:false/],
    [{ speed: "3/0" }, /denominator/],
    [{ audio: true }, /Embedded movie audio/],
    [{ duration: 200 }, /source range/],
    [{ speed: -1, audio: false }, /source range/],
    [{ track: 0 }, /Overlapping/],
    [{ effects: [null] }, /effects/],
    [{ clock: "pictures" }, /Picture-index/],
    [{ transform: { scale: 2 } }, /transform/],
    [{ blend: "unsupported" }, /Blend mode/],
    [{ rect: [0, 0, 0, 2] }, /rectangle/],
    [{ src: "missing" }, /Unknown media/],
  ]) {
    const doc = structuredClone(edit);
    Object.assign(doc.clips[1], patch);
    await assert.rejects(read(doc), message);
  }
});
