import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";

const source = ["timeline", "sequence", "audio", "plate", "film"]
  .map((name) => readFileSync(new URL("../" + name + ".js", import.meta.url), "utf8"))
  .join("\n");
const { FilmProject, ShotSequence, ViewerProject, PlateClip, PlateAsset } = runInNewContext(
  source + "\n({FilmProject,ShotSequence,ViewerProject,PlateClip,PlateAsset})",
  { Blob, TextEncoder, TextDecoder },
);

const shot = {
  project: { state: { track: { lastFrame: 24 } } },
  name: "Detail",
  first: 0,
  last: 5,
  rate: 1,
  overlap: 2,
  transition: "cut",
};

test("shutter pairs are optional, integral and bounded together", () => {
  assert.deepEqual({ ...ShotSequence.shutter({}) }, {});
  for (const [samples, degrees] of [
    [1, 0],
    [16, 360],
    [7, 90],
  ]) {
    const pair = { shutter_samples: samples, shutter_deg: degrees };
    assert.deepEqual({ ...ShotSequence.shutter({ ...pair, fps: 24 }) }, pair);
  }
  for (const [samples, degrees] of [
    [null, null],
    [undefined, 90],
    [1, undefined],
    [0, 180],
    [1.5, 90],
    [17, 90],
    [8, -1],
    [8, 360.1],
    [8, "180"],
  ]) {
    const meta = { shutter_samples: samples, shutter_deg: degrees };
    assert.throws(() => new ShotSequence([shot], 24, meta), /shutter/);
  }
});

test("unlocked exposures cross cuts and gaps and sample inside the final frame", () => {
  const film = new ShotSequence([
    { ...shot, fadeOut: 2 },
    { ...shot, gap: 1, fadeIn: 2 },
  ]);
  const early = film.sample(6, 5.75).layers[0];
  assert.equal(early.index, 0);
  assert.equal(early.frame, 5.75);
  assert.equal(early.opacity, 0.125);
  assert.equal(film.sample(6).layers.length, 0);
  assert.equal(film.sample(7, 6.75).layers.length, 0);
  const late = film.sample(7, 7.25).layers[0];
  assert.equal(late.index, 1);
  assert.equal(late.opacity, 0.125);
  assert.equal(late.frame, 0.25);
  assert.equal(film.sample(0, -0.25).frame, 0);
  assert.throws(() => film.sample(0, NaN), /outside/);
  assert.throws(() => film.sample(0.5), /outside/);
});

test("frame locking holds cuts, fades and model poses but exposes moving camera keys", () => {
  const clips = [shot, { ...shot, first: 2, last: 10, rate: -2, fadeIn: 2 }];
  const film = new ShotSequence(clips, 24, { frame_locked: true });
  const plan = film.sample(6, 5.75);
  assert.equal(plan.frame, 5.75);
  const layer = plan.layers[0];
  assert.equal(layer.index, 1);
  assert.equal(layer.elapsed, -0.25);
  assert.equal(layer.opacity, 0);
  assert.equal(layer.frame, 10);
  assert.equal(layer.cameraFrame, 10.5);
  const later = film.sample(7, 7.25).layers[0];
  assert.equal(later.opacity, 0.5);
  assert.equal(later.frame, 8);
  assert.equal(later.cameraFrame, 7.5);
  const unlocked = new ShotSequence(clips);
  assert.equal(unlocked.sample(6, 5.75).layers[0].index, 0);
  assert.equal(unlocked.sample(7, 7.25).layers[0].frame, 7.5);
});

test("dissolve membership and progress share the edit clock", () => {
  const clips = [shot, { ...shot, transition: "dissolve", nativeDissolve: true }];
  const locked = new ShotSequence(clips, 24, { frame_locked: true });
  const free = new ShotSequence(clips);
  assert.equal(free.sample(4, 3.75).layers.length, 1);
  assert.equal(locked.sample(4, 3.75).layers.length, 2);
  assert.equal(free.sample(5, 4.75).mix, 0.375);
  assert.equal(locked.sample(5, 4.75).mix, 0.5);
  assert.equal(free.sample(6, 5.75).mix, 0.875);
  assert.equal(locked.sample(6, 5.75).layers.length, 1);
});

test("explicit plate clocks hold media while retimed generators follow the shutter", () => {
  const plate = new PlateClip(PlateAsset.solid([0, 0, 0, 0]), {
    fps: 24,
    length: 16,
    generator: { type: "text", text: "Cam" },
    plate_clock: { first: 32, speed: [-3, 2], rate: [24, 1] },
  });
  const clip = { ...shot, first: 3, last: 11, gap: 2, project: undefined, plate };
  for (const frame_locked of [true, false]) {
    const film = new ShotSequence([clip], 24, { frame_locked });
    const tap = film.sample(4, 4.25).layers[0];
    assert.equal(tap.frame, 5);
    assert.equal(tap.sourceFrame, 32 - 5.25 * 1.5);
    assert.equal(tap.elapsed, 2.25);
    const reverse = new ShotSequence([{ ...clip, rate: -0.5 }], 24, { frame_locked });
    const back = reverse.sample(4, 4.25).layers[0];
    assert.equal(back.frame, 10);
    assert.equal(back.sourceFrame, 32 - (11 - 2.25 * 0.5) * 1.5);
    assert.equal(reverse.sample(19).layers[0].frame, 3);
  }
});

test("center taps preserve inclusive trims and holds at every editor speed", () => {
  for (const rate of [0.25, 0.5, 1, 2, 4, -0.25, -0.5, -1, -2, -4]) {
    const film = new ShotSequence([{ ...shot, first: 2, last: 9, rate }]);
    for (let center = 0; center < film.length; center++) {
      const offset = Math.min(7, center * Math.abs(rate));
      const expected = rate < 0 ? 9 - offset : 2 + offset;
      const layer = film.sample(center).layers[0];
      assert.equal(layer.frame, expected);
      assert.equal(layer.cameraFrame, expected);
      assert.equal(layer.sourceFrame, expected);
    }
  }
});

test("portable projects preserve parent and child shutters independently", async () => {
  const title = {
    size: [640, 360],
    fps: 24,
    frame_locked: true,
    shutter_samples: 16,
    shutter_deg: 360,
    tracks: [[{ start: 0, end: 24, solid: [1, 0, 0, 1] }]],
  };
  const film = {
    rate: [30000, 1001],
    shutter_samples: 3,
    shutter_deg: 135,
    frame_locked: false,
    compositions: { title },
    tracks: [[{ start: 0, end: 24, composition: "title" }]],
  };
  const loaded = await FilmProject.read(
    [{ name: "film.json", size: 512, text: async () => JSON.stringify(film) }],
    {
      backend: "cpu",
      quality: "0",
      format: "png",
      resolution: "0",
      frameStep: "1",
      animationSamples: "0",
      gifSize: "320",
      movieSize: "640",
    },
  );
  const edited = new ShotSequence(
    loaded.sequence.items.map((clip) => ({ ...clip, opacity: 0.75 })),
    loaded.sequence.clock,
    loaded.sequence.meta,
  );
  const file = ViewerProject.packSequence(loaded, edited, loaded.edit);
  const restored = await ViewerProject.unpack(file);
  const { sequence } = restored;
  const child = sequence.meta.compositions.title;
  assert.equal(sequence.meta.shutter_samples, 3);
  assert.equal(sequence.meta.shutter_deg, 135);
  assert.equal(child.meta.shutter_samples, 16);
  assert.equal(child.meta.shutter_deg, 360);
  assert.equal(sequence.sample(4, 4.25).layers[0].frame, 4.25);
  assert.equal(child.sample(4, 4.25).layers[0].frame, 4);
  assert.equal(child.sample(4, 4.25).layers[0].elapsed, 4.25);
  assert.equal(sequence.items[0].plate.asset.sequence, child);
  const repacked = ViewerProject.packSequence(restored, sequence, restored.edit);
  assert.deepEqual(
    Buffer.from(await repacked.arrayBuffer()),
    Buffer.from(await file.arrayBuffer()),
  );
  child.meta.shutter_deg = null;
  assert.throws(() => ViewerProject.packSequence(restored, sequence, restored.edit), /shutter/);
});
