import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";

// Exercise the real handlers, including selection, validation, commit and undo.
function element() {
  return {
    get valueAsNumber() {
      return Number(this.value);
    },
    parentElement: {},
    dataset: {},
    style: {},
    classList: { toggle() {} },
    append() {},
    replaceChildren() {},
    toggleAttribute() {},
    setAttribute() {},
    scrollIntoView() {},
    showModal() {},
    close() {
      this.onclose();
    },
  };
}

// The integration suite loads Wasm. These editor fixtures use constant
// speeds and test that Wasm receives exactly the intended domain and phase.
function rampClock(json, n, d, first, length) {
  const { keys, offset = 0 } = JSON.parse(json);
  if (offset + length > keys.at(-1).at) throw Error("Window exceeds the curve");
  if (keys.some((key) => key.speed !== keys[0].speed)) throw Error("Expected a constant speed");
  const [num, den = 1] = keys[0].speed.split("/").map(Number);
  const table = [first + Math.ceil((keys.at(-1).at * num) / den)];
  for (let i = 0; i <= length; i++) {
    const x = first + ((offset + i) * num) / den;
    table.push(Math.floor(x), (x * d) / n);
  }
  return Float64Array.from(table);
}

const source = ["timeline", "film", "audio", "plate", "sequence", "retime"]
  .map((name) => readFileSync(new URL("../" + name + ".js", import.meta.url), "utf8"))
  .join("\n");
const { SequenceEditor, ShotSequence, PlateAsset, PlateClip, Soundtrack, WaveAsset, SpeedRamp } =
  runInNewContext(
    source +
      "\n({SequenceEditor,ShotSequence,PlateAsset,PlateClip,Soundtrack,WaveAsset,SpeedRamp})",
    {
      document: { body: element(), createElement: element },
      Option: class {},
      CuePanel: class {
        bind() {}
        show() {}
      },
      ResizeObserver: class {
        observe() {}
      },
      wasm_bindgen: { ramp_clock: rampClock },
      FilmGraphics: { validate() {} },
      MovieClock: { frames: () => 240, start: () => 0 },
    },
  );

const movie = Object.assign(new PlateAsset("test.webm", Uint8Array.of(5)), {
  duration: 10,
  width: 32,
  height: 32,
});
const wave = Object.assign(Object.create(WaveAsset.prototype), { movie, bytes: Uint8Array.of(7) });
const clock = (first, speed = [1, 1]) => ({ first, speed, rate: [24, 1] });
const keys = (at, speed) => [
  { at: 0, speed },
  { at, speed },
];

function edit(settings = {}, shot = {}, audioKeys) {
  const controls = new Map();
  const $ = (id) => {
    if (!controls.has(id)) controls.set(id, element());
    return controls.get(id);
  };
  const editor = new SequenceEditor($, {
    switchView() {},
    notify(error) {
      throw error;
    },
  });
  const plate = new PlateClip(movie, { fps: 24, length: 240, ...settings });
  editor.sequence = new ShotSequence([
    { first: 0, last: 23, rate: 1, transition: "cut", overlap: 4, name: "Shot", plate, ...shot },
  ]);
  if (audioKeys)
    editor.sound.track = new Soundtrack([
      { asset: wave, start: 0, end: editor.sequence.length, keys: audioKeys },
    ]);
  $("editRamp").onclick();
  const apply = (speed) => {
    if (speed)
      for (const key of [0, 1]) {
        $("rampKey").value = key;
        $("rampKey").onchange();
        $("rampSpeed").value = speed;
        $("rampSpeed").oninput();
      }
    assert.equal($("rampApply").disabled, false, $("rampStatus").textContent);
    $("rampForm").onsubmit({ preventDefault() {} });
    assert.equal($("rampApply").disabled, false, $("rampStatus").textContent);
    return editor.sequence.items[0];
  };
  return { $, editor, apply };
}

test("Add preserves exact speeds and the original picture at integer boundaries", () => {
  const ramp = { keys: keys(12, "1/3") };
  const { $, apply } = edit({ length: 12, plate_clock: clock(0), plate_ramp: ramp }, { last: 11 });
  $("rampAdd").onclick();
  assert.equal($("rampSpeed").value, "1/3");
  const { plate } = apply();
  assert.equal(ramp.keys.length, 2);
  assert.equal(plate.settings.plate_ramp.keys[1].at, 6);
  for (const i of [3, 6, 9]) assert.equal(plate.frameTime(i), i / 3 / 24);
});

test("linear and held segments split exactly or decline an unrepresentable fraction", () => {
  const a = { at: 0, speed: "1/3" };
  const b = { at: 12, speed: "1/7" };
  assert.equal(SpeedRamp.interpolate(a, b, 3), "2/7");
  assert.equal(SpeedRamp.interpolate(b, { at: 24, speed: "1/3" }, 18), "5/21");
  assert.equal(SpeedRamp.interpolate({ ...a, hold: true }, b, 9), "1/3");
  assert.equal(SpeedRamp.interpolate(a, { at: 2, speed: "999999/1000000" }, 1), null);
});

test("a 24-frame trim on a 240-picture movie can play at double speed", () => {
  const { $, apply } = edit();
  assert.match($("rampDuration").textContent, /^24 frames/);
  const { plate } = apply("2");
  assert.equal(plate.settings.length, 24);
  assert.equal(plate.settings.plate_ramp.keys.at(-1).at, 24);
  assert.equal(plate.frameTime(23), 46 / 24);
});

test("rebased In, matching audio and the original range undo together", () => {
  const { $, editor, apply } = edit({}, { first: 12, last: 35 }, [
    [0, 0.5],
    [24, 1.5],
  ]);
  const original = editor.sequence;
  const sound = editor.sound.track;
  assert.equal($("rampSound").checked, true);
  assert.equal($("rampFirst").valueAsNumber, 12);
  const { plate, first, last } = apply("2");
  assert.equal(first, 0);
  assert.equal(last, 23);
  assert.equal(plate.frameTime(0), 0.5);
  assert.equal(plate.frameTime(23), 58 / 24);
  assert.equal(editor.sound.track.clips[0].keys.at(-1)[1], 60 / 24);
  $("undoShot").onclick();
  assert.equal(editor.sequence, original);
  assert.equal(editor.sound.track, sound);
});

test("an invalid draft cannot mutate the shot and resetting keeps the trimmed In", () => {
  const { $, editor, apply } = edit({}, { first: 216, last: 239 });
  const original = editor.sequence;
  assert.throws(() => apply("2"), /needs 264 pictures/);
  assert.equal(editor.sequence, original);
  $("rampClear").onclick();
  assert.equal(apply().plate.frameTime(0), 9);
});

test("unrelated movie sound stays independent after a picture trim", () => {
  const { $, editor, apply } = edit({}, { first: 12, last: 35 }, [
    [0, 0],
    [24, 1],
  ]);
  const sound = editor.sound.track;
  assert.equal($("rampLink").hidden, true);
  const { plate } = apply("2");
  assert.equal(plate.settings.plate_ramp.sound, undefined);
  assert.equal(editor.sound.track, sound);
});

test("fractional source phase survives a trim with reverse editor playback", () => {
  const { editor, apply } = edit(
    { plate_clock: clock(6, [1, 2]) },
    { first: 3, last: 14, rate: -1 },
  );
  const pictures = () =>
    Array.from({ length: editor.sequence.length }, (_, i) => {
      const { shot, frame } = editor.sequence.sample(i).layers[0];
      // A time-based movie can seek inside the frame. The ramp instead
      // addresses that same picture by ordinal.
      return Math.floor(shot.plate.frameTime(frame) * 24);
    });
  const before = pictures();
  const { plate } = apply();
  assert.equal(plate.settings.plate_clock.first, 7);
  assert.equal(plate.settings.plate_ramp.offset, 1);
  assert.deepEqual(pictures(), before);
});

test("editing an imported crop preserves authored keys, extra trims and sound phase", () => {
  const ramp = { offset: 3, keys: keys(32, "1"), sound: "varispeed" };
  const { $, editor, apply } = edit(
    { length: 24, plate_clock: clock(6), plate_ramp: ramp },
    { first: 2, last: 13 },
    Array.from({ length: 13 }, (_, i) => [i, (11 + i) / 24]),
  );
  assert.equal($("rampSound").checked, true);
  const { plate } = apply("2");
  assert.equal(plate.settings.plate_ramp.offset, 3);
  assert.equal(plate.settings.plate_ramp.keys.at(-1).at, 32);
  const film = plate.film(editor.sequence.entries[0], editor.sequence.clock, (name) => name);
  assert.equal(film.plate_ramp.offset, 5);
  const audio = editor.sound.track.clips[0].keys;
  assert.equal(audio[0][1], 16 / 24);
  assert.equal(audio.at(-1)[1], 40 / 24);
  assert.equal(ramp.keys[0].speed, "1");
});
