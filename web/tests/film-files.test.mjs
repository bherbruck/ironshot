import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("../film.js", import.meta.url), "utf8");
const FilmFiles = runInNewContext(source + "\nFilmFiles", {
  Timeline: class {},
  PlateAsset: {
    accepts: (name) => /\.(png|mp4)$/.test(name),
    open: async (name, bytes) => ({ name, bytes }),
  },
});

function json(path, raw) {
  const text = typeof raw === "string" ? raw : JSON.stringify(raw);
  return {
    name: path.split("/").at(-1),
    webkitRelativePath: path.includes("/") ? path : "",
    size: Buffer.byteLength(text),
    reads: 0,
    async text() {
      this.reads++;
      return text;
    },
  };
}
function binary(path, value, size = 1) {
  return {
    name: path.split("/").at(-1),
    webkitRelativePath: path.includes("/") ? path : "",
    size,
    reads: 0,
    async arrayBuffer() {
      this.reads++;
      return Uint8Array.of(value).buffer;
    },
  };
}
function v1(...paths) {
  const media = Object.fromEntries(paths.map((path, i) => ["clip" + i, { type: "comp", path }]));
  return { version: 1, size: [32, 16], rate: "24", clips: [], media };
}

test("the motion example finds its parent in any order without opening media", async () => {
  const projects = ["fan.json", "motion.json", "alloy.json", "assembly.json"].map((name) =>
    json(name, readFileSync(new URL("../../examples/bloodshot/" + name, import.meta.url), "utf8")),
  );
  const unrelated = binary("unrelated.mp4", 7, 1024 ** 3);
  for (let i = 0; i < projects.length; i++) {
    const pool = new FilmFiles([unrelated, ...projects]);
    const [root, assembly, alloy, fan] = await Promise.all([
      pool.manifest(),
      pool.child("assembly.json"),
      pool.child("alloy.json"),
      pool.child("fan.json"),
    ]);
    assert.equal(pool.project.name, "motion.json");
    assert.equal(root.media.assembly.path, assembly.project.name);
    assert.equal((await assembly.manifest()).media.studio, "coupling.mp4");
    assert.equal((await alloy.manifest()).media.studio, "openpbr.png");
    assert.equal((await fan.manifest()).media.studio, "airflow.mp4");
    assert.equal(unrelated.reads, 0);
    assert.ok(projects.every((file) => file.reads === i + 1));
    projects.push(projects.shift());
  }
});

test("duplicate links read one file but never share an editable JSON tree", async () => {
  const root = json("parent.json", v1("./scene.json", "scene.json"));
  const child = json("scene.json", v1());
  const pool = new FilmFiles([root, child]);
  const a = await pool.child("./scene.json");
  const b = await pool.child("scene.json");
  assert.equal(a, b);
  const one = await a.manifest();
  one.size[0] = 100;
  one.media.injected = "changed";
  const two = await b.manifest();
  assert.equal(two.size[0], 32);
  assert.equal(two.media.injected, undefined);
  (await pool.manifest()).media.clip0.path = "changed.json";
  assert.equal((await pool.manifest()).media.clip0.path, "./scene.json");
  assert.equal(root.reads, 1);
  assert.equal(child.reads, 1);
  await assert.rejects(pool.child("wrong/scene.json"), /No linked/);
  await assert.rejects(a.child("parent.json"), /No linked/);
});

test("relative media use the child's directory and cache concurrent reads across scopes", async () => {
  const shots = ["left", "right"];
  const plate = binary("folder/shared/p.png", 42);
  const pool = new FilmFiles([
    json("folder/story/film.json", v1("../left/shot.json", "../right/shot.json")),
    ...shots.map((s) => json("folder/" + s + "/shot.json", v1())),
    ...shots.map((s, i) => binary("folder/" + s + "/model.obj", i + 1)),
    plate,
  ]);
  const left = await pool.child("../left/shot.json");
  const right = await pool.child("../right/shot.json");
  assert.equal(left.directory.join("/"), "folder/left");
  assert.equal((await left.model("model.obj")).bytes[0], 1);
  assert.equal((await right.model("model.obj")).bytes[0], 2);
  const assets = await Promise.all(
    [left, right, pool].map((scope) => scope.plate("../shared/p.png")),
  );
  assert.equal(assets[0], assets[1]);
  assert.equal(assets[0], assets[2]);
  assert.equal(plate.reads, 1);
  await assert.rejects(left.model("../../model.obj"), /folder/);
});

test("manual selection resolves unique basenames and preserves child path depth", async () => {
  const pool = new FilmFiles([
    json("root.json", v1("sub/child.json")),
    json("child.json", v1()),
    binary("model.glb", 9),
  ]);
  const child = await pool.child("sub/child.json");
  assert.equal((await child.model("../model.glb")).bytes[0], 9);
  await assert.rejects(child.model("../../model.glb"), /folder/);
  await assert.rejects(
    new FilmFiles([
      json("a.json", v1("one/b.json", "two/b.json")),
      json("b.json", v1()),
    ]).manifest(),
    /Ambiguous composition/,
  );
});

test("all child pools share the model, WAV and plate limits", async () => {
  for (const [ext, limit, message] of [
    ["obj", 128, /models exceed/],
    ["wav", 32, /WAV files exceed/],
    ["png", 64, /plates exceed/],
  ]) {
    const files = ["a", "b", "c"].map((id) => binary(id + "." + ext, 1, limit << 20));
    const root = new FilmFiles([
      json("main.json", v1("child.json")),
      json("child.json", v1()),
      ...files,
    ]);
    const child = await root.child("child.json");
    const read = (scope, file) =>
      ext === "png" ? scope.plate(file.name) : scope.model(file.name, ext === "wav");
    await Promise.all([read(root, files[0]), read(child, files[0]), read(child, files[1])]);
    await assert.rejects(read(root, files[2]), message);
    assert.deepEqual(
      files.map((f) => f.reads),
      [1, 1, 0],
    );
  }
});

test("native inline compositions stay in one JSON file and competing roots are rejected", async () => {
  const native = json("film.json", { tracks: [], compositions: { detail: { tracks: [] } } });
  const doc = await new FilmFiles([native]).manifest();
  assert.ok(Array.isArray(doc.compositions.detail.tracks));
  await assert.rejects(
    new FilmFiles([native, json("other.json", v1())]).manifest(),
    /Ambiguous film/,
  );
  assert.throws(() => new FilmFiles([]), /one film JSON/);
  await assert.rejects(new FilmFiles([json("bad.json", "[")]).manifest(), /valid JSON/);
  const huge = json("huge.json", v1());
  huge.size = (4 << 20) + 1;
  const root = json("root.json", v1("huge.json"));
  await assert.rejects(new FilmFiles([root, huge]).manifest(), /4 MiB/);
  assert.equal(root.reads + huge.reads, 0);
  assert.throws(() => new FilmFiles(Array(6).fill(huge)), /at most four/);
});

test("preflight rejects missing, invalid, cyclic and nested child links", async () => {
  const check = (links, error) =>
    assert.rejects(
      new FilmFiles(links.map(([name, raw]) => json(name + ".json", raw))).manifest(),
      error,
    );
  await check([["a", v1("no.json")]], /Missing composition/);
  await check([["a", v1("a.json")]], /cycle/);
  await check(
    [
      ["a", v1("b.json")],
      ["b", v1("a.json")],
    ],
    /cycle/,
  );
  await check(
    [
      ["a", v1("b.json")],
      ["b", v1("c.json")],
      ["c", v1()],
    ],
    /one level/,
  );
  await check(
    [
      ["a", v1("b.json")],
      ["b", { tracks: [] }],
    ],
    /v1 project/,
  );
  await check(
    [
      ["a", v1("b.json")],
      ["b", v1()],
      ["b", v1()],
    ],
    /Ambiguous composition/,
  );
  await check(
    [
      ["a", v1(...Array(5).fill("b.json"))],
      ["b", v1()],
    ],
    /at most four/,
  );
  for (const invalid of [
    null,
    1,
    "",
    "/b.json",
    "C:\\b.json",
    "..\\b.json",
    "https://x/b.json",
    "b.png",
    "x\0/b.json",
  ])
    await check(
      [
        ["a", v1(invalid)],
        ["b", v1()],
      ],
      /relative|folder/,
    );
});
