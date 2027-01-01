import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

const source = ["timeline", "sequence", "film"]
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
  FilmProject.read([file("film.json", JSON.stringify(doc)), ...assets], {});
const parse = (output) => JSON.parse(new TextDecoder().decode(output.bytes));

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
    [{ plate: "movie.mp4" }, /plates/],
    [{ opacity: 0.7 }, /opacity/],
    [{ pins: [{}] }, /pins/],
    [{ start: 4 }, /Gap/],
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
  await assert.rejects(read({ tracks: [[spec], [spec]] }), /picture track/);
  await assert.rejects(read({ tracks: [[spec]], sound: [[{ input: "tone.wav" }]] }), /Audio/);
});

test("materials variants transfer only on glTF assets", async () => {
  const shot = { start: 0, end: 8, input: "model.glb", gltf_variant: 3 };
  const { sequence } = await read({ tracks: [[shot]] }, [file("model.glb", "fixture")]);
  assert.equal(parse(FilmProject.write(sequence)).tracks[0][0].gltf_variant, 3);
  for (const invalid of [{ input: "model.obj" }, { gltf_variant: -1 }, { gltf_variant: 1.5 }])
    await assert.rejects(read({ tracks: [[{ ...shot, ...invalid }]] }), /variant/);
});
