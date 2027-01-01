import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";

const code = readFileSync(new URL("../shader.js", import.meta.url), "utf8");
const bytes = new Uint8Array(readFileSync(new URL("../../examples/patina.glb", import.meta.url)));
const sample = { name: "patina.glb", bytes, sample: "patina", sceneIndex: 2 };

// Use the bundled example, the real controller and synchronous scene rebinding.
// A small DOM stand-in keeps the GLB and history tests independent of Chromium.
function setup() {
  const elements = new Map();
  const $ = (id) => elements.get(id);
  let downloaded;
  const element = () => ({
    children: [],
    style: {},
    validity: { valid: true },
    set innerHTML(markup) {
      for (const [, id] of markup.matchAll(/id="(\w+)"/g)) elements.set(id, element());
    },
    get valueAsNumber() {
      return Number(this.value);
    },
    get childElementCount() {
      return this.children.length;
    },
    append(...items) {
      this.children.push(...items);
    },
    replaceChildren(...items) {
      this.children = items;
    },
    setAttribute(name, value) {
      this[name] = value;
    },
    toggleAttribute(name, enabled) {
      this[name] = enabled;
    },
    showModal() {
      this.open = true;
    },
    close() {
      this.open = false;
      this.onclose();
    },
    reportValidity() {
      return true;
    },
    click() {
      downloaded = this.download;
    },
    focus() {},
  });
  for (const id of ["shaderEdit", "shaderDialog"]) elements.set(id, element());
  const Shader = runInNewContext(code + "\nShaderPanel", {
    TextEncoder,
    TextDecoder,
    Uint8Array,
    Blob,
    Option: class {
      constructor(name, value) {
        Object.assign(this, { name, value });
      }
    },
    document: { createElement: element },
    URL: { createObjectURL: () => "blob:local", revokeObjectURL() {} },
    setTimeout(fn) {
      fn();
    },
  });
  const applied = [];
  const panel = new Shader($, (model) => {
    applied.push(model);
    panel.bind({ ...model, sceneIndex: 3 });
  });
  const submit = () => $("shaderForm").onsubmit({ preventDefault() {} });
  const all = (el) => [el, ...el.children.flatMap(all)];
  const input = (name, value) => {
    const el = ["shaderRamp", "shaderSockets"]
      .flatMap((id) => all($(id)))
      .find((el) => el["aria-label"] === name);
    assert.ok(el, "Missing control " + name);
    if (value !== undefined) {
      el.value = value;
      el.oninput();
    }
    return el;
  };
  const pick = (id, index) => {
    $(id).value = index;
    $(id).onchange();
  };
  return { Shader, panel, $, applied, submit, input, pick, filename: () => downloaded };
}

test("GLB round trip preserves non-graph metadata and every following chunk byte", () => {
  const { Shader } = setup();
  const padded = new Uint8Array(bytes.length + 18);
  padded.set(bytes, 9);
  const doc = Shader.read(padded.subarray(9, bytes.length + 9));
  doc.json.asset.extras = { name: "Brûlé 🧰", retained: [3, 4] };
  doc.materials[0].graph.nodes[2].scale = 12.345;
  const result = Shader.write(doc);
  const view = new DataView(result.buffer);
  assert.equal(view.getUint32(8, true), result.length);
  assert.equal(view.getUint32(12, true) % 4, 0);
  const copy = Shader.read(result);
  assert.equal(JSON.stringify(copy.json), JSON.stringify(doc.json));
  assert.deepEqual(copy.tail, doc.tail);
  assert.ok(doc.tail.length > 1000);
  assert.equal(Shader.read(bytes).materials[0].graph.nodes[2].scale, 9);
});

test("reject broken, truncated and oversized GLB data and hide unsupported models", () => {
  const { Shader, panel, $ } = setup();
  for (const offset of [0, 4, 8, 12, 16, 20 + new DataView(bytes.buffer).getUint32(12, true)]) {
    const bad = bytes.slice();
    bad[offset] ^= 1;
    assert.throws(() => Shader.read(bad));
    panel.bind({ ...sample, bytes: bad });
    assert.equal($("shaderEdit").hidden, true);
  }
  assert.throws(() => Shader.read(bytes.subarray(0, 19)));
  assert.throws(() => Shader.read({ byteLength: 128 * 1024 * 1024 + 1 }), /128 MiB/);
  assert.throws(() => Shader.write({ json: {}, tail: { length: 128 * 1024 * 1024 } }), /128 MiB/);
  const doc = Shader.read(bytes);
  doc.json.materials = [{ name: "Plain" }];
  panel.bind({ ...sample, bytes: Shader.write(doc) });
  assert.equal($("shaderEdit").hidden, true);
  panel.bind(sample);
  assert.equal($("shaderEdit").hidden, false);
  panel.bind(null);
  assert.equal($("shaderEdit").hidden, true);
});

test("every sRGB byte round trips and display conversion clips only the preview", () => {
  const { Shader } = setup();
  assert.equal(Shader.hex([-5, 0.5, 2]), "#00bcff");
  for (let i = 0; i < 256; i++) {
    const hex = "#" + i.toString(16).padStart(2, "0").repeat(3);
    assert.equal(Shader.hex(Shader.linear(hex)), hex);
  }
  assert.throws(() => Shader.linear("#zzzzzz"));
});

test("patina opens on its ramp and an edit only changes requested sockets", () => {
  const { Shader, panel, $, applied, input, pick, submit } = setup();
  panel.bind(sample);
  $("shaderEdit").onclick();
  assert.equal($("shaderNode").value, 4);
  assert.equal(input("Stop 1 position").valueAsNumber, 0.31);
  input("Stop 1 color", "#0080ff");
  input("Stop 2 position", "0.42");
  pick("shaderNode", 2);
  input("Scale", "16");
  pick("shaderNode", 1);
  input("Scale Z", "2.5");
  submit();
  assert.equal($("shaderDialog").open, false);
  assert.equal(applied.length, 1);
  assert.equal(applied[0].sample, "patina");
  const expected = Shader.read(bytes);
  const nodes = expected.materials[0].graph.nodes;
  nodes[1].scale[2] = 2.5;
  nodes[2].scale = 16;
  nodes[4].stops[0].splice(1, 3, ...Shader.linear("#0080ff"));
  nodes[4].stops[1][0] = 0.42;
  assert.equal(JSON.stringify(Shader.read(applied[0].bytes).json), JSON.stringify(expected.json));
});

test("socket links navigate upstream and downstream without discarding the draft", () => {
  const { panel, $, input } = setup();
  panel.bind(sample);
  panel.open();
  input("Stop 1 hex color", "#0ab67f");
  const destination = $("shaderFeeds").children.find((child) =>
    child.textContent?.includes("Base color"),
  );
  assert.ok(destination);
  destination.onclick();
  assert.equal($("shaderNode").value, -1);
  const baseColor = $("shaderSockets").children[0];
  const source = baseColor.children[1].children[0];
  assert.match(source.textContent, /Color ramp/);
  source.onclick();
  assert.equal(input("Stop 1 color").value, "#0ab67f");
});

test("draft cancellation, validation failure, undo and reset preserve the active revision", () => {
  const { panel, $, input, applied, submit } = setup();
  panel.bind(sample);
  panel.open();
  input("Stop 1 position", 0.11);
  $("shaderCancel").onclick();
  assert.equal(applied.length, 0);
  panel.open();
  assert.equal(input("Stop 1 position").valueAsNumber, 0.31);
  input("Stop 1 position", 0.12);
  const success = panel.onApply;
  panel.onApply = () => {
    throw Error("Rejected by importer");
  };
  submit();
  assert.equal(panel.model.bytes, bytes);
  assert.equal($("shaderDialog").open, true);
  assert.match($("shaderStatus").textContent, /Rejected/);
  panel.onApply = success;
  submit();
  panel.open();
  assert.equal($("shaderUndo").disabled, false);
  input("Stop 1 position", 0.13);
  submit();
  assert.equal(applied[1].sceneIndex, 3);
  panel.open();
  $("shaderUndo").onclick();
  assert.equal(applied[2].bytes, applied[0].bytes);
  panel.open();
  assert.equal($("shaderUndo").disabled, true);
  $("shaderReset").onclick();
  assert.equal(applied[3].bytes, bytes);
});

test("choose another material, edit default Principled inputs and download the revision", () => {
  const { Shader, panel, $, applied, pick, input, filename } = setup();
  const doc = Shader.read(bytes);
  doc.json.materials[0].extras = { ironshot_shader: { version: 1, size: [8, 8], nodes: [] } };
  panel.bind({ ...sample, bytes: Shader.write(doc) });
  panel.open();
  assert.equal($("shaderMaterial").value, 3);
  pick("shaderMaterial", 0);
  input("Metallic", 0.25);
  $("shaderDownload").onclick();
  assert.equal(filename(), "patina-material.glb");
  const result = Shader.read(applied[0].bytes);
  assert.equal(result.materials[0].graph.outputs.metallic, 0.25);
  assert.deepEqual(result.materials[1].graph, doc.materials[0].graph);
});

const flux = {
  name: "flux.glb",
  bytes: new Uint8Array(readFileSync(new URL("../../examples/flux.glb", import.meta.url))),
};

test("Flux opens at playback time and edits only the selected mapping key", () => {
  const { Shader, panel, $, pick, input, applied } = setup();
  panel.getPlayback = () => ({ clip: 0, duration: 6, time: 1.25 });
  panel.bind(flux);
  panel.open();
  assert.equal($("shaderMotion").open, true);
  assert.equal($("shaderTime").valueAsNumber, 1.25);
  pick("shaderNode", 1);
  const source = Shader.read(flux.bytes);
  const track = source.materials[0].graph.animation.tracks.find(
    (t) => t.path === "nodes.1.location",
  );
  const target = track.keys.find(([t]) => t === 1.25);
  assert.ok(Math.abs(input("Location X").valueAsNumber - target[1][0]) < 1e-6);
  assert.equal($("shaderSocket").value, track.path);
  input("Location X", -0.55);
  $("shaderKeyAdd").onclick();
  $("shaderDownload").onclick();
  target[1][0] = -0.55;
  const saved = Shader.read(applied[0].bytes);
  assert.deepEqual(saved.json, source.json);
  assert.deepEqual(saved.tail, source.tail);
});

test("editing an animated ramp updates its color key without changing its base stop", () => {
  const { Shader, panel, $, pick, input, submit, applied } = setup();
  panel.bind(flux);
  panel.open();
  pick("shaderTime", 0.1);
  input("Stop 1 hex color", "#fc8200");
  assert.equal($("shaderSocket").value, "nodes.4.stops.0");
  submit();
  const before = Shader.read(flux.bytes).materials[0].graph;
  const after = Shader.read(applied[0].bytes).materials[0].graph;
  assert.deepEqual(after.nodes, before.nodes);
  const track = (graph) => graph.animation.tracks.find((t) => t.path === "nodes.4.stops.0");
  const keys = track(after).keys;
  assert.equal(keys.length, track(before).keys.length + 1);
  const i = keys.findIndex(([t]) => t === 0.1);
  assert.ok(keys[i - 1][0] < 0.1 && keys[i + 1][0] > 0.1);
  assert.equal(Shader.hex(keys[i][1].slice(1)), "#fc8200");
});

test("key a static shader, interpolate, delete, undo and reset", () => {
  const { Shader, panel, $, pick, input, submit, applied } = setup();
  let live = { clip: null, duration: 8, time: 0 };
  panel.getPlayback = () => live;
  const seeks = [];
  panel.onSeek = (time, clip) => {
    seeks.push([time, clip]);
    live.time = Math.round(time * 24) / 24;
    panel.syncTime();
  };
  panel.bind(sample);
  panel.open();
  pick("shaderNode", 2);
  pick("shaderSocket", "nodes.2.scale");
  $("shaderKeyAdd").onclick();
  pick("shaderTime", 2);
  input("Scale", 21);
  pick("shaderTime", 1);
  assert.equal(input("Scale").valueAsNumber, 15);
  pick("shaderInterpolation", "STEP");
  assert.equal(input("Scale").valueAsNumber, 9);
  pick("shaderTime", 1.11);
  panel.syncTime();
  assert.equal($("shaderTime").valueAsNumber, 1.11);
  assert.deepEqual(seeks.at(-1), [1.11, 0]);
  live.time = 2;
  panel.syncTime();
  assert.equal(input("Scale").valueAsNumber, 21);
  submit();
  const graph = (model) => Shader.read(model.bytes).materials[0].graph;
  assert.equal(
    JSON.stringify(graph(applied[0]).animation),
    JSON.stringify({
      clip: 0,
      duration: 8,
      tracks: [
        {
          path: "nodes.2.scale",
          keys: [
            [0, 9],
            [2, 21],
          ],
          interpolation: "STEP",
        },
      ],
    }),
  );
  panel.open();
  $("shaderKeyRemove").onclick();
  pick("shaderKeys", "0");
  $("shaderKeyRemove").onclick();
  submit();
  assert.equal(graph(applied[1]).animation, undefined);
  assert.equal(graph(applied[1]).nodes[2].scale, 9);
  panel.open();
  $("shaderUndo").onclick();
  assert.equal(applied[2].bytes, applied[0].bytes);
  panel.open();
  $("shaderReset").onclick();
  assert.equal(applied[3].bytes, bytes);
});

test("component tracks preserve base vectors and merge equivalent f32 timestamps", () => {
  const { Shader, panel, $, pick, input, submit, applied } = setup();
  const doc = Shader.read(bytes);
  const graph = doc.materials[0].graph;
  const start = Math.fround(0.1);
  graph.animation = {
    clip: 2,
    duration: 3,
    tracks: [
      {
        path: "nodes.1.location.0",
        keys: [
          [start, 1],
          [2, 3],
        ],
      },
      {
        path: "nodes.1.location.2",
        keys: [
          [0, 3],
          [2, 1],
        ],
      },
    ],
  };
  panel.getPlayback = () => ({ clip: 0, duration: 8, time: 1 });
  panel.onSeek = () => assert.fail("wrong clip");
  panel.bind({ ...sample, bytes: Shader.write(doc) });
  panel.open();
  assert.equal($("shaderTime").valueAsNumber, 0);
  pick("shaderNode", 1);
  pick("shaderTime", 0.1);
  input("Location X", 4);
  input("Location Y", 5);
  assert.equal($("shaderSocket").value, "nodes.1.location.1");
  $("shaderKeyAdd").onclick();
  submit();
  const edited = Shader.read(applied[0].bytes).materials[0].graph;
  assert.deepEqual([...edited.nodes[1].location], [0, 5, 0]);
  const tracks = edited.animation.tracks;
  assert.equal(edited.animation.clip, 2);
  assert.equal(tracks[0].keys.length, 2);
  assert.deepEqual([...tracks[0].keys[0]], [start, 4]);
  assert.equal(tracks[2].path, "nodes.1.location.1");
  assert.deepEqual([...tracks[2].keys[0]], [0.1, 5]);
});

test("default output sockets are materialized before they receive a track", () => {
  const { Shader, panel, $, pick, input, submit, applied } = setup();
  const doc = Shader.read(bytes);
  delete doc.materials[0].graph.outputs;
  panel.bind({ ...sample, bytes: Shader.write(doc) });
  panel.open();
  pick("shaderNode", -1);
  pick("shaderSocket", "outputs.emission");
  $("shaderKeyAdd").onclick();
  pick("shaderTime", 4);
  input("Emission B", 12);
  submit();
  const graph = Shader.read(applied[0].bytes).materials[0].graph;
  assert.deepEqual([...graph.outputs.emission], [0, 0, 0]);
  assert.deepEqual([...graph.animation.tracks[0].keys[1][1]], [0, 0, 12]);
});
