// Run from any directory with Node 20+, Rust and the pinned wasm-bindgen CLI.
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { notices } from "./notices.mjs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { readFileSync, writeFileSync, mkdirSync } from "node:fs";

const root = fileURLToPath(new URL("../", import.meta.url));
const target = resolve(process.env.CARGO_TARGET_DIR ?? join(root, "target"));
const out = join(target, "viewer");
const bindgen = process.env.WASM_BINDGEN || "wasm-bindgen";
const version = execFileSync(bindgen, ["--version"], { encoding: "utf8" }).trim();
if (version !== "wasm-bindgen 0.2.129")
  throw new Error("Install wasm-bindgen-cli 0.2.129 for this lockfile");
// Avoid embedding developer-specific checkout and registry paths in panic strings.
const flags =
  process.env.CARGO_ENCODED_RUSTFLAGS?.split("\x1f") ??
  process.env.RUSTFLAGS?.split(/\s+/).filter(Boolean) ??
  [];
flags.push(
  "--remap-path-prefix=" + homedir() + "=/user",
  "--remap-path-prefix=" + root + "=/ironshot/",
);
const run = (command, args) =>
  execFileSync(command, args, {
    stdio: "inherit",
    cwd: root,
    env: { ...process.env, CARGO_TARGET_DIR: target, CARGO_ENCODED_RUSTFLAGS: flags.join("\x1f") },
  });
run("cargo", [
  "rustc",
  "--crate-type",
  "cdylib",
  "--locked",
  "--release",
  "--lib",
  "--target",
  "wasm32-unknown-unknown",
  "--no-default-features",
  "--features",
  "browser",
]);
mkdirSync(out, { recursive: true });
run(bindgen, [
  "--target",
  "no-modules",
  "--no-typescript",
  "--out-dir",
  out,
  join(target, "wasm32-unknown-unknown/release/ironshot.wasm"),
]);
const source = (file) => readFileSync(join(root, "web", file), "utf8");
const js = [
  readFileSync(join(out, "ironshot.js"), "utf8"),
  ...[
    "timeline.js",
    "gestures.js",
    "audio.js",
    "movie.js",
    "movie-clock.js",
    "movie-audio.js",
    "plate.js",
    "retime.js",
    "fonts.js",
    "graphics.js",
    "events.js",
    "cues.js",
    "sequence.js",
    "bloodshot.js",
    "film.js",
    "passes.js",
    "shader.js",
    "app.js",
  ].map(source),
].join("\n");
const wasm = readFileSync(join(out, "ironshot_bg.wasm")).toString("base64");
const template = source("index.html");
const titles = JSON.parse(readFileSync(join(root, "examples/bloodshot/coating.json"), "utf8"));
titles.media.hub = "coated.webm";
// MP4 support varies by browser. The standalone studies use VP9 proxies
// with the same canvas, cadence and frame count as their source movies.
const motion = ["motion", "shutter", "retime", "events", "assembly", "alloy", "fan", "pin", "weave"].map((name) => {
  const file = name + ".json";
  const project = JSON.parse(readFileSync(join(root, "examples/bloodshot", file), "utf8"));
  if (name === "assembly") project.media.studio = "coupling.webm";
  if (name === "retime" || name === "events") project.media.assembly = "coupling.webm";
  if (name === "fan") project.media.studio = "airflow.webm";
  return [file, Buffer.from(JSON.stringify(project)).toString("base64"), "application/json"];
});
for (const name of ["deck.track", "weave.track"])
  motion.push([name, readFileSync(join(root, "examples/bloodshot", name)).toString("base64"), "application/json"]);
for (const name of ["coupling.webm", "airflow.webm"])
  motion.push([name, readFileSync(join(root, "web", name)).toString("base64"), "video/webm"]);
motion.push([
  "openpbr.png",
  readFileSync(join(root, "examples/bloodshot/openpbr.png")).toString("base64"),
  "image/png",
]);
// The two exported material studies share all geometry and animation bytes.
function splitAssembly(name) {
  const glb = readFileSync(join(root, "examples", name + ".glb"));
  const end = 20 + glb.readUInt32LE(12);
  return { header: glb.subarray(0, end), data: glb.subarray(end) };
}
const plain = splitAssembly("coupling");
const coated = splitAssembly("coated");
if (!plain.data.equals(coated.data)) throw Error("Re-export both coupling variants together");
const html = template
  .replace("/* style */", () => ["style.css", "shader.css", "cues.css"].map(source).join("\n"))
  .replace("/* script */", () => js.replace(/<\/script/gi, "<\\/script"))
  .replace("__WASM__", () => wasm)
  .replace("__TITLE_EDIT__", () => Buffer.from(JSON.stringify(titles)).toString("base64"))
  .replace('"__MOTION_FILES__"', () => JSON.stringify(motion))
  .replace("__TITLE_PLATE__", () => readFileSync(join(root, "web/coated.webm")).toString("base64"))
  .replace("__FONT_LICENSE__", () =>
    readFileSync(join(root, "web/fonts/LICENSE.txt")).toString("base64"),
  )
  .replace("__FONT_REGULAR__", () =>
    readFileSync(join(root, "web/fonts/DejaVuSans.ttf")).toString("base64"),
  )
  .replace("__FONT_BOLD__", () =>
    readFileSync(join(root, "web/fonts/DejaVuSans-Bold.ttf")).toString("base64"),
  )
  .replace("__FONT_MONO__", () =>
    readFileSync(join(root, "web/fonts/DejaVuSansMono.ttf")).toString("base64"),
  )
  .replace("__COUPLING__", () => plain.header.toString("base64"))
  .replace("__PATINA__", () => readFileSync(join(root, "examples/patina.glb")).toString("base64"))
  .replace("__FLUX__", () => readFileSync(join(root, "examples/flux.glb")).toString("base64"))
  .replace("__LENS__", () => readFileSync(join(root, "examples/lens.glb")).toString("base64"))
  .replace("__COATED__", () => coated.header.toString("base64"))
  .replace("__ASSEMBLY__", () => plain.data.toString("base64"))
  .replace("__LICENSE__", () => notices(root));
const output = join(out, "index.html");
writeFileSync(output, html);
console.log("Open", output);
