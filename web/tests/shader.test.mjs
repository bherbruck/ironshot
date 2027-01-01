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
  assert.throws(() => Shader.read({ byteLength: 32 * 1024 * 1024 + 1 }), /32 MiB/);
  assert.throws(() => Shader.write({ json: {}, tail: { length: 32 * 1024 * 1024 } }), /32 MiB/);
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
