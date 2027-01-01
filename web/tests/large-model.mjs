// Full-detail browser import, preview and export above the original limits.
// Run with node web/tests/large-model.mjs dist/ironshot.html (or the Pages URL).
import { chromium } from "playwright-core";
import assert from "node:assert/strict";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

// A curved grid crosses both the old 32 MiB input limit and the new GPU
// upload chunk boundary. The second chunk must be visible in the result.
function grid(nx, ny) {
  const bytes = Buffer.alloc(84 + 100 * nx * ny);
  bytes.writeUInt32LE(nx * ny * 2, 80);
  const points = Array.from({ length: nx + 1 }, (_, i) => Math.sin(12 * i / nx));
  let at = 84;
  function point(x, y) {
    bytes.writeFloatLE(x / nx - 0.5, at);
    bytes.writeFloatLE(y / ny - 0.5, at + 4);
    bytes.writeFloatLE(points[x] * 0.05, at + 8);
    at += 12;
  }
  for (let y = 0; y < ny; y++) {
    for (let x = 0; x < nx; x++) {
      at += 12;
      point(x, y); point(x + 1, y); point(x, y + 1);
      at += 14;
      point(x, y + 1); point(x + 1, y); point(x + 1, y + 1);
      at += 2;
    }
  }
  return bytes;
}

// A single densely indexed GLB. The vertex data fits in a smaller buffer
// than the per-face GPU preview, which has to retain picking labels.
function glb(nx, ny) {
  const points = (nx + 1) * (ny + 1);
  const indices = nx * ny * 6;
  const positions = points * 12;
  const length = positions + indices * 4;
  const json = JSON.stringify({
    asset: {version:"2.0"},
    buffers: [{byteLength:length}],
    bufferViews: [{buffer:0,byteLength:positions},{buffer:0,byteOffset:positions,byteLength:indices * 4}],
    accessors: [
      {bufferView:0,componentType:5126,type:"VEC3",count:points,min:[0,0,0],max:[nx,ny,0]},
      {bufferView:1,componentType:5125,type:"SCALAR",count:indices},
    ],
    meshes:[{primitives:[{attributes:{POSITION:0},indices:1}]}],
    nodes:[{mesh:0}], scenes:[{nodes:[0]}],
  });
  const padded = json.padEnd(Math.ceil(json.length / 4) * 4);
  const data = Buffer.alloc(28 + padded.length + length);
  const header = [0x46546c67, 2, data.length, padded.length, 0x4e4f534a];
  header.forEach((v, i) => data.writeUInt32LE(v, 4 * i));
  data.write(padded, 20);
  data.writeUInt32LE(length, 20 + padded.length);
  data.writeUInt32LE(0x004e4942, 24 + padded.length);
  let at = 28 + padded.length;
  for (let y = 0; y <= ny; y++) for (let x = 0; x <= nx; x++) {
    data.writeFloatLE(x, at);
    data.writeFloatLE(y, at + 4);
    at += 12;
  }
  const row = nx + 1;
  const offsets = [0, 1, row, row, 1, row + 1];
  for (let y = 0; y < ny; y++) for (let x = 0; x < nx; x++) {
    for (const i of offsets) {
      data.writeUInt32LE(y * row + x + i, at);
      at += 4;
    }
  }
  return data;
}

// Reuse one indexed mesh across 10,000 placements. All 720,000 triangles
// are drawn, with no independent vertex allocations for the copies.
function assembly() {
  const bytes = Buffer.alloc(12 * 49 + 72 * 3 * 2);
  let at = 0;
  for (let i = 0; i < 49; i++) {
    bytes.writeFloatLE(i % 7, at);
    bytes.writeFloatLE(Math.floor(i / 7), at + 4);
    at += 12;
  }
  for (let y = 0; y < 6; y++) for (let x = 0; x < 6; x++) {
    for (const i of [0, 1, 7, 7, 1, 8]) {
      bytes.writeUInt16LE(y * 7 + x + i, at);
      at += 2;
    }
  }
  const nodes = Array.from({length:10000}, (_,i) => ({
    mesh: 0, translation: [8 * (i % 100), 8 * Math.floor(i / 100), 0],
  }));
  return JSON.stringify({
    asset: {version:"2.0"},
    buffers: [{byteLength: bytes.length, uri:"data:application/octet-stream;base64," + bytes.toString("base64")}],
    bufferViews: [{buffer:0,byteLength:588},{buffer:0,byteOffset:588,byteLength:432}],
    accessors: [
      {bufferView:0,componentType:5126,type:"VEC3",count:49,min:[0,0,0],max:[6,6,0]},
      {bufferView:1,componentType:5123,type:"SCALAR",count:216},
    ],
    meshes:[{primitives:[{attributes:{POSITION:0},indices:1}]}],
    nodes, scenes:[{nodes:nodes.map((_,i) => i)}],
  });
}

const input = process.argv[2] ?? "dist/ironshot.html";
const url = /^https?:/.test(input) ? input : pathToFileURL(resolve(input)).href;
const dir = await mkdtemp(join(tmpdir(), "ironshot-large-"));
const browser = await chromium.launch({executablePath: process.env.CHROMIUM});
try {
  await writeFile(join(dir, "surface.stl"), grid(1024,512));
  await writeFile(join(dir, "panel.glb"), glb(1600,1000));
  await writeFile(join(dir, "assembly.gltf"), assembly());
  for (const backend of ["gpu", "cpu"]) {
    const page = await browser.newPage({ viewport: { width: 980, height: 690 } });
    page.setDefaultTimeout(90000);
    const errors = [];
    page.on("pageerror", e => errors.push(String(e)));
    page.on("console", msg => { if (msg.type() === "error") errors.push(msg.text()); });
    if (backend === "cpu") await page.addInitScript(() => Object.defineProperty(navigator, "gpu", {value: undefined}));
    await page.goto(url);
    await page.waitForSelector("body[data-ready=true]");
    for (const [name, count, parts] of [
      ["surface.stl", "1,048,576 triangles", "1 part"],
      ["panel.glb", "3,200,000 triangles", "1 part"],
      ["assembly.gltf", "720,000 triangles", "10,000 parts"],
    ]) {
      await page.setInputFiles("#file", join(dir,name));
      await page.waitForFunction(n => document.querySelector("#tris").textContent === n ||
        !document.querySelector("#notice").hidden, count);
      assert.equal(await page.textContent("#tris"), count, await page.textContent("#notice"));
      assert.equal(await page.textContent("#parts"), parts);
      const pending = page.waitForEvent("download");
      await page.click("#export");
      const png = await readFile(await (await pending).path());
      assert.equal(await page.getAttribute("body","data-backend"),backend);
      const coverage = await page.evaluate(async base64 => {
        const data = Uint8Array.from(atob(base64), c => c.charCodeAt(0));
        const bitmap = await createImageBitmap(new Blob([data], {type:"image/png"}));
        const {width:w,height:h} = bitmap;
        const ctx = new OffscreenCanvas(w,h).getContext("2d");
        ctx.drawImage(bitmap,0,0);
        const pixels = ctx.getImageData(0,0,w,h).data;
        let n = 0;
        for (let i = 0; i < pixels.length; i += 4)
          if (Math.abs(pixels[i] - pixels[0]) > 8 || Math.abs(pixels[i+1] - pixels[1]) > 8) n++;
        return n / (w*h);
      }, png.toString("base64"));
      console.log(backend, name, count, parts, coverage);
      assert.ok(coverage > (name === "assembly.gltf" ? 0.08 : 0.134));
      if (backend === "gpu" && name === "surface.stl") {
        await page.click("#studio summary");
        await page.selectOption("#quality", "32");
        await page.waitForFunction(() => {
          const progress = document.querySelector("#progress");
          return !progress.hidden && /Tracing · [1-9]|Path traced/.test(progress.value);
        });
        console.log("Full-resolution mesh traced", await page.textContent("#progress"));
        await page.selectOption("#quality", "0");
        await page.click("#studio summary");
      }
      if (backend === "gpu" && name === "panel.glb") {
        await page.click("#studio summary");
        const save = page.waitForEvent("download");
        await page.click("#saveProject");
        const project = await readFile(await (await save).path());
        const start = 28 + project.readUInt32LE(12);
        const original = await readFile(join(dir, name));
        assert.equal(project.readUInt32LE(16), original.length);
        assert.ok(project.subarray(start, start + original.length).equals(original));
        console.log("Saved project retains all", original.length, "original GLB bytes");
        await page.click("#studio summary");
      }
    }
    assert.deepEqual(errors, []);
    await page.close();
  }
} finally {
  await browser.close();
  await rm(dir, {recursive:true,force:true});
}
