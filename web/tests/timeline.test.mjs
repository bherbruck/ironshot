import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";

const source = ["timeline.js", "sequence.js"]
  .map((file) => readFileSync(new URL("../" + file, import.meta.url), "utf8"))
  .join("\n");
const ShotSequence = runInNewContext(source + "\nShotSequence");
const Timeline = runInNewContext(source + "\nTimeline");
const CameraTrack = runInNewContext(source + "\nCameraTrack");
const ViewerProject = runInNewContext(source + "\nViewerProject", {
  Blob,
  TextEncoder,
  TextDecoder,
});
const home = {
  yaw: 0,
  pitch: 0,
  zoom: 1,
  panX: 0,
  panY: 0,
  roll: 0,
  focus: 100,
  aperture: 0,
  ortho: false,
};

const projectState = {
  scene: "local",
  model: "assembly.glb",
  hdr: "studio.hdr",
  clip: null,
  frame: 12,
  seconds: null,
  loop: true,
  speed: "1",
  camera: home,
  draft: false,
  track: new CameraTrack(191),
  otherTracks: [],
  studio: {
    light: "hdri",
    finish: "steel",
    part: 1,
    parts: [[1, "copper"]],
    floor: true,
    angle: -45,
    strength: 0.85,
    ev: 1.2,
    bounces: 3,
  },
  output: {
    backend: "cpu",
    quality: "128",
    format: "gif",
    resolution: "0",
    frameStep: "1",
    animationSamples: "0",
    gifSize: "320",
    movieSize: "640",
  },
};

test("project sections round trip as raw bytes and reject damage", async () => {
  const model = Uint8Array.from([0, 1, 127, 128, 255, 0]);
  const hdr = Uint8Array.of(250, 230, 9);
  const file = ViewerProject.pack(projectState, model, hdr);
  const loaded = await ViewerProject.unpack(file);
  assert.equal(JSON.stringify(loaded.state), JSON.stringify(projectState));
  assert.deepEqual([...loaded.model], [...model]);
  assert.deepEqual([...loaded.hdr], [...hdr]);
  await assert.rejects(ViewerProject.unpack(file.slice(0, -1)), /truncated/);
  const bytes = new Uint8Array(await file.arrayBuffer());
  bytes[bytes.length - 1] ^= 128;
  await assert.rejects(ViewerProject.unpack(new Blob([bytes])), /checksum/);
  bytes[8] = 42;
  await assert.rejects(ViewerProject.unpack(new Blob([bytes])), /version/);
});

test("path guiding budgets round trip and reject unsupported values", async () => {
  const open = (guiding) =>
    ViewerProject.unpack(
      ViewerProject.pack(
        { ...projectState, studio: { ...projectState.studio, guiding } },
        Uint8Array.of(1),
        Uint8Array.of(2),
      ),
    );
  for (const paths of [0, 4096, 16384, 65536]) {
    assert.equal((await open(paths)).state.studio.guiding, paths);
  }
  for (const paths of [null, -1, "4096", 1000000]) {
    await assert.rejects(open(paths), /guiding/);
  }
});

test("portable projects keep optional GPU denoising strictly boolean", async () => {
  const open = async (patch) => {
    const state = { ...projectState, studio: { ...projectState.studio, ...patch } };
    const file = ViewerProject.pack(state, Uint8Array.of(1), Uint8Array.of(2));
    return (await ViewerProject.unpack(file)).state.studio;
  };
  assert.ok(!Object.hasOwn(await open({}), "denoise"), "legacy settings stay untouched");
  for (const denoise of [true, false]) {
    assert.equal((await open({ denoise })).denoise, denoise);
  }
  for (const denoise of [null, "false", 0, 1, [], {}]) {
    await assert.rejects(open({ denoise }), /denois/i);
  }
});

test("portable caustic controls omit defaults and validate the GPU photon and radius limits", async () => {
  const open = (patch) =>
    ViewerProject.unpack(
      ViewerProject.pack(
        { ...projectState, studio: { ...projectState.studio, ...patch } },
        Uint8Array.of(1),
        Uint8Array.of(2),
      ),
    );
  assert.equal(JSON.stringify(ViewerProject.causticSettings()), "{}");
  assert.equal(JSON.stringify(ViewerProject.causticSettings(0)), '{"caustics":0}');
  assert.equal(Object.hasOwn((await open({})).state.studio, "caustics"), false);
  for (const count of [1, 16384, 65536, 77777, 262144, 1048576, 10000000]) {
    for (const radius of [undefined, 0.002, 100]) {
      const settings = ViewerProject.causticSettings(count, radius);
      const { state } = await open(settings);
      assert.equal(state.studio.caustics, count);
      assert.equal(state.studio.causticRadius, radius);
      assert.equal(ViewerProject.webPhotons(count), Math.min(count, 1048576));
    }
  }
  for (const caustics of [-1, "65536", null, true, 0.5, 10000001])
    await assert.rejects(open({ caustics }), /caustics/);
  for (const causticRadius of [-1, 0, "1", null, 1e-22, 1e20])
    await assert.rejects(open({ caustics: 65536, causticRadius }), /radius/);
  await assert.rejects(open({ causticRadius: 0.1 }), /caustics/);
  await assert.rejects(open({ caustics: 0, causticRadius: 0.1 }), /radius/);
  assert.throws(() => ViewerProject.causticSettings(65536, NaN), /radius/);
});

test("project reader applies byte budgets before reading asset sections", async () => {
  const bytes = new Uint8Array(await ViewerProject.pack(projectState).arrayBuffer());
  for (const [field, pattern] of [
    [12, /settings exceed/],
    [16, /Model exceeds/],
    [20, /HDR exceeds/],
  ]) {
    const header = bytes.slice(0, 28);
    new DataView(header.buffer).setUint32(field, 0xffffffff, true);
    await assert.rejects(ViewerProject.unpack(new Blob([header])), pattern);
  }
  for (const patch of [
    { model: "../model.glb" },
    { hdr: null },
    { frame: -1 },
    { camera: { ...home, zoom: 0 } },
    { studio: { ...projectState.studio, angle: -999 } },
    { output: { ...projectState.output, format: "unknown" } },
  ]) {
    const file = ViewerProject.pack(
      { ...projectState, ...patch },
      Uint8Array.of(1),
      Uint8Array.of(2),
    );
    await assert.rejects(ViewerProject.unpack(file));
  }
});

test("camera keys ease in frame space, retain full spins and switch projection at the key", () => {
  const camera = new CameraTrack(95);
  assert.equal(camera.sample(0), undefined);
  camera.set(80, {
    ...home,
    yaw: Math.PI * 2,
    zoom: 4,
    aperture: 4,
    focus: 60,
    panX: 40,
    ortho: true,
  });
  camera.set(0, home);
  assert.equal(camera.sample(20).panX, 6.25);
  assert.equal(camera.sample(40).yaw, Math.PI);
  assert.equal(camera.sample(40).zoom, 2);
  assert.equal(camera.sample(40).focus, 80);
  assert.equal(camera.sample(40).aperture, 2);
  assert.equal(camera.sample(79).ortho, false);
  assert.equal(camera.sample(80).ortho, true);
  assert.equal(camera.sample(95).yaw, Math.PI * 2);
  camera.set(0, home, "hold");
  assert.equal(camera.sample(79).panX, 0);
  camera.set(0, home, "linear");
  assert.equal(camera.sample(20).panX, 10);
  assert.equal(camera.keys.length, 2);
  assert.throws(() => camera.move(80, 0), /already/);
  assert.throws(() => camera.move(80, 96), /outside/);
  assert.equal(camera.at(80).zoom, 4);
  camera.move(80, 40);
  assert.equal(camera.at(80), undefined);
  assert.equal(camera.sample(20).panX, 20);
  camera.remove(0);
  assert.equal(camera.sample(0).panX, 40);
});

test("camera JSON round trips exactly and rejects broken or incompatible keys", () => {
  const camera = new CameraTrack(191);
  camera.turntable = false;
  camera.set(11, home, "linear");
  camera.set(110, { ...home, pitch: 0.6, zoom: 3.2, roll: -54, panY: 22 });
  const text = JSON.stringify(camera);
  const loaded = CameraTrack.read(text, 191);
  assert.equal(JSON.stringify(loaded), text);
  for (let i = 0; i <= 191; i++) assert.deepEqual(loaded.sample(i), camera.sample(i));
  assert.throws(() => CameraTrack.read(text, 95), /timeline/);
  for (const patch of [
    { frame: 110 },
    { frame: 222 },
    { frame: 0.25 },
    { zoom: 0 },
    { roll: Infinity },
    { pitch: null },
    { ortho: 0 },
    { ease: "unknown" },
  ]) {
    const invalid = JSON.parse(text);
    Object.assign(invalid.keys[0], patch);
    assert.throws(() => CameraTrack.read(JSON.stringify(invalid), 191));
  }
  assert.throws(() => CameraTrack.read("{}", 191));
});

test("clips preserve authored duration, partial frames and the final pose", () => {
  const t = Timeline.clip(1.03);
  assert.equal(t.maxFrame, 25);
  assert.equal(t.length, 25);
  t.seekSeconds(0.515);
  assert.equal(t.phase(), 0.5);
  assert.equal(t.frame, 12);
  t.seek(t.maxFrame);
  assert.equal(t.phase(), 1);
  assert.equal(t.seconds(), 1.03);
  t.play(0);
  assert.equal(t.frame, 0);
  t.tick(1545);
  assert.ok(Math.abs(t.phase() - 0.5) < 1e-6);
  t.loop = false;
  t.tick(2100);
  assert.equal(t.playing, false);
  assert.equal(t.phase(), 1);
  const plan = runInNewContext(source + "\nanimationPlan");
  assert.equal(plan(t, 2).frames, 13);
  assert.ok(t.phase(24) < 1);
});

test("single-pose clips never advance or divide by zero", () => {
  const t = Timeline.clip(0);
  t.play(0);
  t.seek(1);
  t.tick(100);
  assert.equal(t.playing, false);
  assert.equal(t.maxFrame, 0);
  assert.equal(t.phase(), 0);
  assert.equal(t.seconds(), 0);
});

test("starts paused and advances only at frame boundaries", () => {
  const t = new Timeline(96, 24);
  assert.equal(t.playing, false);
  assert.equal(t.length, 96);
  assert.equal(t.speed, 1);
  assert.equal(t.tick(50), false);
  assert.equal(t.frame, 0);
  t.play(100);
  assert.equal(t.tick(141), false);
  assert.equal(t.tick(100 + 1000 / 24), true);
  assert.equal(t.frame, 1);
  assert.equal(t.tick(150), false);
});

test("dropped draws skip frames and multiple loops without drift", () => {
  const t = new Timeline(96, 24);
  t.play(0);
  assert.equal(t.tick(3999), true);
  assert.equal(t.frame, 95);
  assert.equal(t.tick(4000), true);
  assert.equal(t.frame, 0);
  assert.equal(t.tick(20_000), false);
  assert.equal(t.tick(121_250), true);
  assert.equal(t.frame, 30);
});

test("pause and resume retain fractional progress", () => {
  const t = new Timeline(96, 24);
  t.play(0);
  t.tick(125); // Three frames.
  t.tick(150); // Another 0.6 frames.
  t.pause();
  assert.equal(t.tick(800), false);
  assert.equal(t.frame, 3);
  t.play(1000);
  t.play(1010);
  assert.equal(t.tick(1017), true);
  assert.equal(t.frame, 4);
});

test("seeking wraps in either direction and resets the playback anchor", () => {
  const t = new Timeline(96, 24);
  t.seek(-1);
  assert.equal(t.frame, 95);
  t.play(100);
  t.tick(150);
  assert.equal(t.frame, 0);
  t.seek(102);
  assert.equal(t.frame, 6);
  assert.equal(t.tick(190), false);
  assert.equal(t.tick(192), true);
  assert.equal(t.frame, 7);
});

test("rate changes use the old speed up to the change instant", () => {
  const t = new Timeline(96, 24);
  t.play(0);
  t.setSpeed(0.5, 250);
  assert.equal(t.frame, 6);
  assert.equal(t.speed, 0.5);
  t.tick(500);
  assert.equal(t.frame, 9);
  t.setSpeed(1.5, 625); // 10.5 frames.
  t.tick(750);
  assert.equal(t.frame, 15);
  t.setSpeed(-1, 750);
  t.tick(1750);
  assert.equal(t.frame, 87);
});

function idleFixture() {
  const tasks = new Map();
  let id = 0;
  const enqueue = (callback) => {
    tasks.set(++id, callback);
    return id;
  };
  const cancel = (task) => tasks.delete(task);
  const trace = runInNewContext(source + "\nnew IdleTrace()", {
    setTimeout: enqueue,
    clearTimeout: cancel,
    requestAnimationFrame: enqueue,
    cancelAnimationFrame: cancel,
  });
  const advance = () => {
    assert.equal(tasks.size, 1);
    const [[key, job]] = tasks;
    tasks.delete(key);
    job();
  };
  return { trace, tasks, advance };
}

test("refinement waits for idle, respects GPU backpressure, and stops at the sample limit", () => {
  const { trace, tasks, advance } = idleFixture();
  const samples = [1, 1, 2, 3];
  const reports = [];
  trace.start(
    3,
    () => samples.shift(),
    (n) => reports.push(n),
    assert.fail,
  );
  advance();
  assert.equal(trace.samples, 0);
  for (let i = 0; i < 4; i++) advance();
  assert.equal(tasks.size, 0);
  assert.deepEqual(reports, [1, 2, 3]);
});

test("movement cancels both pending and active refinement, and device errors stop the loop", () => {
  const { trace, tasks, advance } = idleFixture();
  trace.start(0, assert.fail, assert.fail, assert.fail);
  assert.equal(tasks.size, 0);
  trace.start(32, assert.fail, assert.fail, assert.fail);
  trace.cancel();
  assert.equal(tasks.size, 0);
  trace.start(
    32,
    () => 1,
    () => {},
    assert.fail,
  );
  advance();
  advance();
  assert.equal(trace.samples, 1);
  trace.cancel();
  assert.equal(tasks.size, 0);
  assert.equal(trace.samples, 0);
  let message;
  trace.start(
    32,
    () => {
      throw Error("device lost");
    },
    assert.fail,
    (error) => {
      message = error.message;
    },
  );
  advance();
  advance();
  assert.equal(message, "device lost");
  assert.equal(tasks.size, 0);
});

test("still dimensions preserve the viewport aspect within the eight megapixel budget", () => {
  const size = runInNewContext(source + "\noutputSize");
  for (const [w, h] of [
    [1600, 900],
    [1920, 1080],
    [540, 1080],
    [1900, 1900],
    [1215, 945],
  ]) {
    const [width, height] = size(w, h, 3840);
    assert.ok(width * height <= 8388608);
    assert.ok(Math.max(width, height) <= 3840);
    assert.ok(Math.abs((width * h) / w - height) < 2);
  }
  assert.deepEqual([...size(1600, 900, 3840)], [3840, 2160]);
  assert.deepEqual([...size(600, 800, 1920)], [1440, 1920]);
});

test("NTSC playback and scaled output stay on the same rational clock", () => {
  const { FrameRate, animationPlan } = runInNewContext(source + "\n({FrameRate,animationPlan})");
  for (const [alias, n] of [
    ["23.976", 24000],
    ["29.97", 30000],
    ["47.952", 48000],
    ["59.94", 60000],
    ["119.88", 120000],
  ]) {
    const clock = FrameRate.parse(alias);
    assert.equal(clock.toString(), n + "/1001");
    assert.equal(clock.seconds(n), 1001);
    assert.equal(clock.ticks(n, 48000), 48048000);
    assert.equal(clock.framesForSamples(48048000, 48000), n);
    assert.equal(new Timeline(n, n / 1001).clock.toString(), clock.toString());
    assert.equal(new Timeline(n, Number(alias)).clock.toString(), clock.toString());
    const t = new Timeline(n, [n, 1001]);
    t.play(200);
    t.tick(200 + clock.seconds(n - 1) * 1000);
    assert.equal(t.frame, n - 1);
    t.tick(200 + 1001000);
    assert.equal(t.frame, 0);
    assert.equal(animationPlan(t, 1, true).clock.toString(), n + "/1001");
    if (n > 50000) assert.throws(() => animationPlan(t, 1), /50 fps/);
    t.setSpeed(0.5, 200 + 1001000);
    assert.equal(animationPlan(t, 2).clock.toString(), n / 4 + "/1001");
  }
  assert.equal(FrameRate.parse("60 / 2").toString(), "30");
  assert.equal(FrameRate.parse("12.5").toString(), "25/2");
  for (const text of ["0", "-2", "14/-2", "x", "", "24/0", "1/2", "241", "Infinity"]) {
    assert.throws(() => FrameRate.parse(text));
  }
});

test("movie and GIF plans sample the full loop at every playback speed", () => {
  const plan = runInNewContext(source + "\nanimationPlan");
  const timeline = new Timeline(96, 24);
  for (const speed of [0.25, 0.5, 1, 2]) {
    timeline.setSpeed(speed, 0);
    for (const step of [1, 2]) {
      const { fps, frames } = plan(timeline, step);
      assert.equal(frames * step, 96);
      assert.equal(frames / fps, 4 / speed);
    }
  }
});
const shot = (overrides = {}) => ({
  name: "Sample",
  first: 2,
  last: 7,
  rate: 1,
  transition: "cut",
  overlap: 3,
  project: { state: JSON.parse(JSON.stringify(projectState)) },
  ...overrides,
});

test("a shared GPU applies photon and denoise settings once per traced shot and clears them at cuts", async () => {
  const Renderer = runInNewContext(source + "\nSequenceRenderer", {
    PlatePool: class {},
    FilmGraphics: { required: () => false },
  });
  const project = (settings) => ({
    state: { ...shot().project.state, studio: { ...projectState.studio, ...settings } },
    model: Uint8Array.of(1),
    hdr: Uint8Array.of(2),
  });
  const glass = project({ caustics: 65536, causticRadius: 0.04, bounces: 0, denoise: true });
  const sequence = new ShotSequence([
    shot({ project: glass }),
    shot({ project: project({}) }),
    shot({ project: project({ caustics: 16384, denoise: true }) }),
    shot({ project: project({ caustics: 9999999, denoise: false }) }),
  ]);
  const edit = { frame: 0, selected: 0, speed: "1", preview: true, open: true };
  const restored = await ViewerProject.unpack(ViewerProject.packSequence(glass, sequence, edit));
  const launches = [];
  const denoising = [];
  let spp = 0;
  const gpu = {
    transparent() {},
    bounces() {
      spp = 0;
    },
    guiding() {},
    set_denoise(enabled) {
      denoising.push(enabled);
    },
    caustics(...args) {
      launches.push(args);
    },
    refine() {
      return ++spp;
    },
    capture() {},
  };
  const renderer = new Renderer(
    () => ({
      player: { framing() {}, pose() {}, lens() {}, free() {} },
      timeline: { phase: () => 0 },
      activeTrack: { sample: () => home },
    }),
    { getContext: () => ({ drawImage() {} }) },
    {},
  );
  for (const frame of [0, 6, 12, 18, 0]) {
    const plan = restored.sequence.sample(frame);
    renderer.job(plan, 16, 16, gpu, 0, false, restored.sequence).step();
    const job = renderer.job(plan, 16, 16, gpu, 3, false, restored.sequence);
    assert.deepEqual([job.step(), job.step(), job.step()], [1, 2, 3]);
  }
  assert.deepEqual(launches, [
    [65536, 0.04],
    [0, 0],
    [16384, 0],
    [1048576, 0],
    [65536, 0.04],
  ]);
  assert.deepEqual(denoising, [true, false, true, false, true]);
});

test("inclusive trims, fractional and reverse playback sample absolute source frames", () => {
  const sequence = new ShotSequence([
    shot({ rate: -2 }),
    shot({ rate: 0.5 }),
    shot({ rate: 4, last: 2 }),
  ]);
  assert.equal(sequence.length, 16);
  assert.deepEqual(
    Array.from({ length: 16 }, (_, i) => sequence.sample(i).layers[0].frame),
    [7, 5, 3, 2, 2.5, 3, 3.5, 4, 4.5, 5, 5.5, 6, 6.5, 7, 7, 2],
  );
  assert.equal(sequence.sample(0).layers[0].frame, 7);
  for (const frame of [-1, 16, NaN, 1.5]) assert.throws(() => sequence.sample(frame));
});

test("overlap is attached to the incoming shot and never needs three render layers", () => {
  const sequence = new ShotSequence([
    shot(),
    shot({ transition: "wipe" }),
    shot({ transition: "dissolve", overlap: 120 }),
  ]);
  assert.equal(sequence.length, 13);
  assert.equal(sequence.entries[2].mix, 2);
  assert.equal(sequence.sample(2).transition, "cut");
  assert.equal(sequence.sample(3).transition, "wipe");
  assert.equal(sequence.sample(4).mix, 0.5);
  assert.deepEqual(
    Array.from(sequence.sample(4).layers, (layer) => layer.frame),
    [6, 3],
  );
  assert.equal(sequence.sample(6).layers.length, 1);
  assert.equal(sequence.sample(7).transition, "dissolve");
  assert.equal(sequence.sample(9).layers.length, 1);
  assert.equal(sequence.sample(12).layers[0].frame, 7);
});

test("malformed shot lists are rejected before playback", () => {
  for (const bad of [
    { first: -1 },
    { last: 192 },
    { first: 12 },
    { rate: 0 },
    { rate: "1" },
    { transition: "bad" },
    { overlap: 0 },
    { overlap: 241 },
    { overlap: 0.5 },
    { name: " " },
    { project: {} },
  ])
    assert.throws(() => new ShotSequence([shot(bad)]));
  assert.throws(() => new ShotSequence(Array(33).fill(shot())));
  assert.throws(
    () =>
      new ShotSequence([
        shot({ last: 72000, first: 0, project: { state: { track: { lastFrame: 72000 } } } }),
      ]),
  );
});

test("version 2 keeps separate states and shared model and HDR byte ranges", async () => {
  const source = {
    ...shot().project,
    model: Uint8Array.of(0, 255, 100),
    hdr: Uint8Array.of(45, 67),
  };
  const other = {
    ...source,
    model: Uint8Array.of(10, 11),
    state: { ...source.state, model: "two.obj" },
  };
  const sequence = new ShotSequence([
    shot({ project: source }),
    shot({ project: other, transition: "black" }),
  ]);
  const edit = { frame: 4, selected: 1, speed: ".5", preview: true, open: true };
  const file = ViewerProject.packSequence(source, sequence, edit);
  const restored = await ViewerProject.unpack(file);
  assert.equal(restored.sequence.items[0].project.model, restored.model);
  assert.equal(restored.sequence.items[1].project.hdr, restored.hdr);
  assert.deepEqual([...restored.sequence.items[1].project.model], [10, 11]);
  assert.equal(restored.sequence.sample(restored.edit.frame).mix, 0.5);
  assert.equal(restored.edit.speed, ".5");
  for (const invalid of [{ frame: 9 }, { selected: 2 }, { speed: 1 }, { preview: 0 }])
    await assert.rejects(
      ViewerProject.unpack(ViewerProject.packSequence(source, sequence, { ...edit, ...invalid })),
    );
  await assert.rejects(ViewerProject.unpack(file.slice(0, -1)), /truncated/);
});
