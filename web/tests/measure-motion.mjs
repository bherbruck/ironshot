// Compare complete PNG sequences from the three renderers. Print CSV on stdout.
import { execFileSync } from "node:child_process";
import { readdirSync } from "node:fs";
import { join } from "node:path";
import assert from "node:assert/strict";

const [root, cli = "ironshot"] = process.argv.slice(2);
assert(root, "Supply the folder containing native, browser and reference sequences.");
const images = Array.from({ length: 144 }, (_, n) => "f" + String(n).padStart(6, "0") + ".png");
for (const source of ["native", "browser", "reference"]) {
  const files = readdirSync(join(root, source))
    .filter((f) => f.endsWith(".png"))
    .sort();
  assert.deepEqual(files, images, source + " must contain the complete motion edit.");
}
function measure(name, source, against) {
  const args = ["measure", join(root, source, name), join(root, against, name)];
  const { difference: d, metrics } = JSON.parse(execFileSync(cli, args, { encoding: "utf8" }));
  assert.equal(metrics.width, 960);
  assert.equal(metrics.height, 540);
  assert.equal(d.pixels, 960 * 540);
  assert.equal(d.alpha_mae, 0);
  return d;
}
const fixed = (n) => Number(n.toFixed(6));
const summary = (d) => [fixed(d.mae), fixed(d.rmse), d.peak, fixed(d.block_ssim)];
console.log(
  "frame,native_mae,native_rmse,native_peak,native_ssim,browser_mae,browser_rmse,browser_peak,browser_ssim,browser_vs_native_mae,browser_vs_native_peak",
);
for (const [frame, name] of images.entries()) {
  const native = measure(name, "native", "reference");
  const browser = measure(name, "browser", "reference");
  const pair = measure(name, "browser", "native");
  console.log(
    [frame, ...summary(native), ...summary(browser), fixed(pair.mae), pair.peak].join(","),
  );
}
