import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

const source = ["timeline", "sequence", "audio", "plate", "film"]
  .map((name) => readFileSync(new URL("../" + name + ".js", import.meta.url), "utf8"))
  .join("\n");
const { FilmProject, FilmTimeline, CameraTrack, ShotSequence, filmArchive, ViewerProject } =
  runInNewContext(
    source + "\n({FilmProject,FilmTimeline,CameraTrack,ShotSequence,filmArchive,ViewerProject})",
    { Blob, TextEncoder, TextDecoder },
  );
const showreel = JSON.parse(
  readFileSync(new URL("../../examples/showreel.json", import.meta.url), "utf8"),
);
const file = (name, data, path = "") => ({
  name,
  size: data.length,
  webkitRelativePath: path,
  text: async () => data,
  arrayBuffer: async () => new TextEncoder().encode(data).buffer,
});
const read = (doc, assets = []) =>
  FilmProject.read([file("film.json", JSON.stringify(doc)), ...assets], {
    backend: "cpu",
    quality: "0",
    format: "png",
    resolution: "0",
    frameStep: "1",
    animationSamples: "0",
    gifSize: "320",
    movieSize: "640",
  });
const parse = (output) => JSON.parse(new TextDecoder().decode(output.bytes));

test("fractional film clocks survive native JSON, retiming and portable projects", async () => {
  const tracks = [[{ start: 0, end: 120, demo: "planetary" }]];
  const project = await read({ rate: [60000, 1001], tracks });
  const restored = await ViewerProject.unpack(
    ViewerProject.packSequence(project, project.sequence, project.edit),
  );
  assert.equal(restored.sequence.clock.toString(), "60000/1001");
  const film = new FilmTimeline(restored.sequence.items[0].project.state.film);
  assert.equal(film.seconds(120), 2.002);
  const slowed = parse(FilmProject.write(restored.sequence, 0.5));
  assert.deepEqual(slowed.rate, [30000, 1001]);
  assert.equal(slowed.fps, undefined);
  assert.equal((await read(slowed)).sequence.clock.toString(), "30000/1001");
  assert.equal(parse(FilmProject.write((await read({ rate: [48, 2], tracks })).sequence)).fps, 24);
  for (const patch of [
    { fps: 24, rate: [24, 1] },
    { fps: 23.976 },
    { rate: 30 },
    { rate: [0, 0] },
    { rate: [24000.5, 1001] },
    { rate: [4294967296, 4294967296] },
  ]) {
    await assert.rejects(read({ ...patch, tracks }), /fps|rate/);
  }
});

test("the CLI showreel preserves world-space angle curves and the legacy dissolve", async () => {
  const { sequence } = await read(showreel);
  assert.equal(sequence.length, 96);
  assert.equal(sequence.sample(34).mix, 0.5);
  assert.equal(sequence.sample(32).mix, 0);
  const first = sequence.items[0].project.state;
  assert.equal(first.film.world, true);
  const track = CameraTrack.fromObject(first.track, 35);
  const mid = track.sample(6);
  assert.ok(Math.abs((mid.yaw * 180) / Math.PI - (-28 + 43 * 0.105)) < 1e-10);
  assert.ok(Math.abs(mid.zoom - (0.93 + (1.52 - 0.93) * 0.105)) < 1e-10);
  assert.equal(new FilmTimeline(first.film).phase(12), 0.21);
  const exported = parse(FilmProject.write(sequence));
  assert.equal(exported.tracks[0][0].camera_space, "world");
  assert.equal(exported.tracks[0][1].transition, undefined);
  assert.deepEqual(exported.tracks[0][0].keys, showreel.tracks[0][0].keys);
  const restored = await read(exported);
  assert.equal(restored.sequence.sample(34).mix, 0.5);
});

test("trimmed reverse and slowed shots preserve phases, holds and camera interpolation", async () => {
  const { sequence } = await read({
    fps: 30,
    tracks: [
      [
        {
          start: 0,
          end: 20,
          demo: "planetary",
          keys: [
            [0, 1],
            [8, 0.3],
            [12, 0.3],
            [20, 0],
          ],
          camera_keys: [
            { frame: 0, pan_y: -0.25, roll: -30 },
            { frame: 20, zoom: 2, focus: 1.1, aperture: 0.04, pan_y: 0.25, roll: 35 },
          ],
        },
      ],
    ],
  });
  for (const rate of [-2, -0.5, 0.25, 2]) {
    const edited = new ShotSequence([{ ...sequence.items[0], first: 3, last: 16, rate }], 30);
    const json = parse(FilmProject.write(edited, 0.5));
    const restored = await read(json);
    assert.equal(restored.sequence.fps, 15);
    assert.equal(restored.sequence.length, edited.length);
    const a = edited.items[0].project.state,
      b = restored.state;
    const before = CameraTrack.fromObject(a.track, 19),
      after = CameraTrack.fromObject(b.track, edited.length - 1);
    for (let i = 0; i < edited.length; i++) {
      const frame = edited.sample(i).layers[0].frame;
      assert.ok(
        Math.abs(new FilmTimeline(a.film).phase(frame) - new FilmTimeline(b.film).phase(i)) < 1e-8,
      );
      for (const key of ["yaw", "pitch", "roll", "panY", "zoom", "aperture", "focus"])
        assert.ok(Math.abs(before.sample(frame)[key] - after.sample(i)[key]) < 1e-6, key);
    }
  }
});

test("folder resolution is relative, pools shared files, and ZIP preserves distinct same-named models", async () => {
  const shots = [
    { start: 0, end: 10, input: "a/model.obj", z_up: true, material: "steel" },
    { start: 8, end: 20, input: "b/model.obj", transition: "wipe", ground: true },
    { start: 18, end: 28, input: "b/model.obj", transition: "black" },
  ];
  const doc = { tracks: [shots] };
  const a = file("model.obj", "part A", "root/a/model.obj"),
    b = file("model.obj", "part B", "root/b/model.obj");
  const { sequence } = await FilmProject.read(
    [file("film.json", JSON.stringify(doc), "root/film.json"), a, b],
    {},
  );
  const out = FilmProject.write(sequence);
  assert.equal(out.assets.size, 2);
  const specs = parse(out).tracks[0];
  assert.equal(specs[0].z_up, true);
  assert.equal(specs[1].ground, true);
  assert.equal(specs[2].input, specs[1].input);
  assert.notEqual(specs[0].input, specs[1].input);
  const archive = new DataView(await filmArchive(out).arrayBuffer());
  assert.equal(archive.getUint32(0, true), 0x04034b50);
  assert.equal(archive.getUint16(archive.byteLength - 12, true), 3);
  assert.equal(archive.getUint32(14, true), ViewerProject.checksum([out.bytes]));
  await assert.rejects(read(doc), /Missing model/);
  await assert.rejects(
    read(doc, [file("model.obj", "A"), file("model.obj", "B")]),
    /Ambiguous model/,
  );
});

test("unsupported native features fail with actionable errors", async () => {
  const spec = { start: 0, end: 12 };
  for (const [partial, pattern] of [
    [{ plate: "movie.mp4" }, /Missing plate/],
    [{ plate: "movie.####.exr" }, /native renderer/],
    [{ opacity: 1.7 }, /opacity/],
    [{ transparent: "yes" }, /background/],
    [{ fade_in: -1 }, /fades/],
    [{ pins: [{}] }, /pins/],
    [
      {
        keys: [
          [0, 0],
          [14, 1],
        ],
      },
      /span/,
    ],
    [{ orbit: [0, "90"] }, /orbit/],
    [{ camera_keys: [{ frame: 1 }, { frame: 1 }] }, /increase/],
    [{ mystery: 0 }, /mystery/],
    [{ camera_keys: [{ frame: 0, zoom: 7 }] }, /zoom exceeds/],
    [{ camera_keys: [{ frame: 0, pan_y: 1 }] }, /pan_y exceeds/],
    [{ input: "https://example.org/model.glb" }, /relative/],
    [{ clip: 0 }, /glTF/],
  ])
    await assert.rejects(read({ tracks: [[{ ...spec, ...partial }]] }), pattern);
  await assert.rejects(read({ tracks: Array(33).fill([spec]) }), /picture track/);
  await assert.rejects(read({ tracks: [[spec, { start: 8, end: 18, transition: "cut" }]] }), /cut/);
  await assert.rejects(
    read({ tracks: [[spec]], sound: [[{ input: "tone.wav" }]] }),
    /Missing audio/,
  );
});

test("independent track overlaps, gaps, alpha and fades survive film and project round trips", async () => {
  const doc = {
    fps: 30,
    tracks: [
      [
        { start: 2, end: 12 },
        { start: 9, end: 15, transition: "wipe" },
        { start: 18, end: 22 },
      ],
      [
        { start: 5, end: 11, transparent: true, opacity: 0.6, fade_in: 3, fade_out: 2 },
        { start: 9, end: 13, transition: "dissolve", opacity: 0.2 },
      ],
      [
        { start: 13, end: 15 },
        { start: 15, end: 17, transition: "cut" },
      ],
    ],
  };
  const project = await read(doc);
  const { sequence } = project;
  assert.equal(sequence.length, 22);
  assert.equal(sequence.sample(1).layers.length, 0);
  assert.equal(sequence.sample(17).layers.length, 0);
  assert.equal(sequence.sample(5).layers[1].opacity, 0);
  assert.ok(Math.abs(sequence.sample(6).layers[1].opacity - 0.2) < 1e-6);
  const layers = sequence.sample(10).layers;
  assert.deepEqual(
    Array.from(layers, (l) => l.operation),
    ["hold", "wipe", "hold", "dissolve"],
  );
  assert.equal(layers[2].opacity, 0.3);
  assert.equal(layers[2].shot.transparent, true);
  assert.equal(sequence.sample(15).layers.length, 1);
  assert.equal(sequence.sample(15).layers[0].index, 6);
  const reopened = await read(parse(FilmProject.write(sequence)));
  const restored = await ViewerProject.unpack(
    ViewerProject.packSequence(project, sequence, project.edit),
  );
  const plan = (seq) =>
    Array.from({ length: seq.length }, (_, frame) =>
      Array.from(seq.sample(frame).layers, ({ index, operation, amount, opacity, frame, shot }) => [
        index,
        operation,
        amount,
        opacity,
        frame,
        shot.transparent,
      ]),
    );
  assert.deepEqual(plan(reopened.sequence), plan(sequence));
  assert.deepEqual(plan(restored.sequence), plan(sequence));
});

test("materials variants transfer only on glTF assets", async () => {
  const shot = { start: 0, end: 8, input: "model.glb", gltf_variant: 3 };
  const { sequence } = await read({ tracks: [[shot]] }, [file("model.glb", "fixture")]);
  assert.equal(parse(FilmProject.write(sequence)).tracks[0][0].gltf_variant, 3);
  for (const invalid of [{ input: "model.obj" }, { gltf_variant: -1 }, { gltf_variant: 1.5 }])
    await assert.rejects(read({ tracks: [[{ ...shot, ...invalid }]] }), /variant/);
});

test("native film shutters preserve crisp settings and reject invalid pairs", async () => {
  const tracks = [[{ start: 0, end: 2, demo: "planetary" }]];
  for (const pair of [
    {},
    { shutter_samples: 1, shutter_deg: 360 },
    { shutter_samples: 16, shutter_deg: 0 },
  ]) {
    const { sequence } = await read({ tracks, ...pair });
    const film = parse(FilmProject.write(sequence));
    for (const key of ["shutter_samples", "shutter_deg"]) {
      assert.equal(Object.hasOwn(film, key), Object.hasOwn(pair, key));
      assert.equal(film[key], pair[key]);
    }
  }
  for (const [shutter_samples, shutter_deg] of [
    [undefined, 180],
    [4, undefined],
    [null, null],
    [0, 180],
    [17, 180],
    [2.5, 180],
    ["8", 180],
    [8, -1],
    [8, 361],
    [8, 90.5],
    [8, "90"],
  ])
    await assert.rejects(read({ tracks, shutter_samples, shutter_deg }), /shutter/i);
  const { sequence } = await read({ tracks });
  await assert.rejects(
    read({ shutter_samples: 8, tracks: [[{ start: 0, end: 1, input: "missing.obj" }]] }),
    /shutter/i,
  );
  sequence.meta.shutter_deg = 90;
  assert.throws(() => FilmProject.write(sequence), /shutter/i);
});

test("native compositions share an independent clock, transparent frames and group animation", async () => {
  const child = {
    size: [64, 36],
    rate: [24000, 1001],
    shutter_samples: 7,
    shutter_deg: 180,
    markers: { reveal: 2 },
    groups: {
      title: {
        isolate: true,
        shutter: false,
        transform: {
          opacity: [
            { at: 0, value: 0 },
            { at: 3, value: 1 },
          ],
        },
      },
    },
    group_canvas: [64, 36],
    tracks: [
      [
        { start: 0, end: 3, solid: [1, 0, 0, 0.5], parent: "title" },
        { start: 3, end: 4, solid: [0, 0, 0, 0] },
      ],
    ],
  };
  const reverse = { first: 3, speed: [-1, 1], rate: child.rate };
  const { sequence } = await read({
    rate: [48000, 1001],
    shutter_samples: 16,
    shutter_deg: 360,
    compositions: { title: child },
    tracks: [
      [
        { start: 0, end: 8, composition: "title", transparent: true },
        { start: 8, end: 12, composition: "title", plate_clock: reverse },
      ],
    ],
  });
  const check = (seq) => {
    const [a, b] = seq.items.map((item) => item.plate);
    assert.equal(a.asset.sequence, seq.meta.compositions.title);
    assert.equal(b.asset.sequence, a.asset.sequence);
    assert.equal(seq.meta.shutter_samples, 16);
    assert.equal(seq.meta.shutter_deg, 360);
    assert.equal(a.asset.sequence.meta.shutter_samples, child.shutter_samples);
    assert.equal(a.asset.sequence.meta.shutter_deg, child.shutter_deg);
    assert.equal(seq.plateGrade, "clip");
    assert.deepEqual(
      Array.from({ length: 8 }, (_, i) => a.compositionFrame(i)),
      [0, 0, 1, 1, 2, 2, 3, 3],
    );
    assert.deepEqual(
      Array.from({ length: 4 }, (_, i) => b.compositionFrame(i)),
      [3, 2, 1, 0],
    );
  };
  check(sequence);
  const out = FilmProject.write(sequence, 1, undefined, true);
  assert.equal(out.assets.size, 0);
  const doc = parse(out);
  // Read film.json directly from the first uncompressed ZIP record.
  const archive = new DataView(await filmArchive(out).arrayBuffer());
  const offset = 30 + archive.getUint16(26, true) + archive.getUint16(28, true);
  const packed = new Uint8Array(archive.buffer, offset, archive.getUint32(18, true));
  assert.deepEqual(parse({ bytes: packed }), doc);
  assert.equal(doc.shutter_samples, 16);
  assert.equal(doc.shutter_deg, 360);
  const nested = doc.compositions.title;
  assert.equal(nested.compositions, undefined);
  assert.deepEqual(nested.tracks[0][1].solid, [0, 0, 0, 0]);
  for (const key of [
    "groups",
    "group_canvas",
    "size",
    "rate",
    "shutter_samples",
    "shutter_deg",
    "markers",
  ])
    assert.deepEqual(nested[key], child[key]);
  assert.equal(doc.tracks[0][0].composition, "title");
  assert.equal(doc.tracks[0][0].transparent, true);
  assert.deepEqual(doc.tracks[0][1].plate_clock, reverse);
  check((await read(doc)).sequence);
});

test("composition ZIP flattens distinct child resources and deduplicates shared inputs", async () => {
  const label = (folder) => ({
    size: [80, 36],
    luts: { grade: folder + "/look.cube" },
    tracks: [
      [
        {
          start: 0,
          end: 8,
          generator: { type: "text", text: folder, font: folder + "/label.ttf" },
          effects: [{ type: "lut", src: "grade", space: "linear" }],
        },
      ],
    ],
  });
  const doc = {
    compositions: { a: label("left"), b: label("right"), c: label("left") },
    tracks: [
      ["a", "b", "c"].map((composition, i) => ({ start: i * 8, end: i * 8 + 8, composition })),
    ],
  };
  const { sequence } = await FilmProject.read(
    [
      file("film.json", JSON.stringify(doc), "root/film.json"),
      ...["left", "right"].flatMap((folder) =>
        ["look.cube", "label.ttf"].map((name) =>
          file(name, folder + name, "root/" + folder + "/" + name),
        ),
      ),
    ],
    {},
  );
  const out = FilmProject.write(sequence, 1, undefined, true);
  const native = parse(out);
  assert.equal(out.assets.size, 4);
  assert.deepEqual(native.compositions.a, native.compositions.c);
  for (const [id, folder] of [
    ["a", "left"],
    ["b", "right"],
  ]) {
    const { luts, tracks, resources } = native.compositions[id];
    assert.equal(resources, undefined);
    assert.equal(tracks[0][0].effects[0].src, "grade");
    const font = tracks[0][0].generator.font;
    assert.equal(new TextDecoder().decode(out.assets.get(luts.grade)), folder + "look.cube");
    assert.equal(new TextDecoder().decode(out.assets.get(font)), folder + "label.ttf");
    assert.equal(sequence.meta.compositions[id].meta.luts.grade, "look.cube");
  }
  const archive = new DataView(await filmArchive(out).arrayBuffer());
  assert.equal(archive.getUint16(archive.byteLength - 12, true), 5);
  const files = Array.from(out.assets, ([name, bytes]) =>
    file(name, new TextDecoder().decode(bytes)),
  );
  const reopened = await read(native, files);
  assert.deepEqual(parse(FilmProject.write(reopened.sequence)), native);
});

test("composition validation rejects unknown references, nested children and out-of-budget canvases", async () => {
  const shot = { start: 0, end: 1, composition: "badge" };
  const root = { tracks: [[shot]] };
  const badge = { size: [80, 36], tracks: [[{ start: 0, end: 1, solid: [1, 1, 1, 1] }]] };
  for (const [change, error] of [
    [{ size: undefined }, /size/],
    [{ size: [0, 12] }, /canvas/],
    [{ compositions: {} }, /one level/],
    [{ tracks: [[shot]] }, /one level/],
    [{ tracks: [[{ start: 0, end: 1, demo: "bearing" }]] }, /3D/],
    [{ sound: [[{ input: "sample.wav" }]] }, /parent soundtrack/],
    [{ shutter_samples: 1 }, /shutter/],
    [{ shutter_samples: 17, shutter_deg: 180 }, /shutter/],
    [{ shutter_samples: 2, shutter_deg: 361 }, /shutter/],
  ]) {
    await assert.rejects(
      read({ ...root, compositions: { badge: { ...badge, ...change } } }),
      error,
    );
  }
  for (const [compositions, error] of [
    [[], /map/],
    [{}, /Unknown composition/],
    [{ badge, a: badge, b: badge, c: badge, d: badge }, /four/],
    [{ badge, full: { ...badge, size: [3840, 2160] } }, /budget/],
  ])
    await assert.rejects(read({ ...root, compositions }), error);
  for (const [change, error] of [
    [{ composition: "toString" }, /Unknown composition/],
    [{ solid: [0, 0, 0, 1] }, /Choose one/],
    [{ plate_clock: { first: 1, speed: [1, 1], rate: [24, 1] } }, /exceeds composition/],
  ])
    await assert.rejects(
      read({ tracks: [[{ ...shot, ...change }]], compositions: { badge } }),
      error,
    );
});
