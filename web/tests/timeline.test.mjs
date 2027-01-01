import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("../timeline.js", import.meta.url), "utf8");
const Timeline = runInNewContext(source + "\nTimeline");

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
