import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("../timeline.js", import.meta.url), "utf8");
const Timeline = runInNewContext(source + "\nTimeline");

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
