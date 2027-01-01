// Run from the Ironshot checkout with Bloodshot, Ironshot and ffmpeg on PATH.
// Use --reuse after rendering both image directories on separate machines.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const [, , work, option] = process.argv;
if (!work || (option && option !== "--reuse")) throw Error("Supply a working directory and optionally --reuse");
const output = fileURLToPath(new URL(".", import.meta.url));
const reference = join(work, "bloodshot");
const rust = join(work, "ironshot");
const frames = Array.from({ length: 120 }, (_, i) => i);
const run = (command, args) => execFileSync(command, args, { stdio: "inherit" });
const cli = process.env.IRONSHOT || "ironshot";
if (!option) {
  mkdirSync(work, {recursive: true});
  run("bloodshot", ["demo", "celadon", "--size", "480x270", "--stills", reference,
    "--at", frames.map(i => "f" + i).join(",")]);
  run(cli, ["--project", "examples/celadon.json", "--gpu", "--trace", "48", "--bounces", "5",
    "--width", "480", "--height", "270", "--log-contrast", "1.03", "--vignette", "0.16",
    "--bloom", "0.042", "-o", rust]);
}

const rows = frames.map(i => {
  const source = join(reference, "f" + i + ".png");
  const port = join(rust, "f" + String(i).padStart(6, "0") + ".png");
  const { difference: d, metrics } = JSON.parse(execFileSync(cli, ["measure", port, source]));
  if (metrics.width !== 480 || metrics.height !== 270 || d.pixels !== 129600) throw Error("Wrong frame size");
  return [i, d.mae, d.rmse, d.block_ssim, d.peak, ...d.worst];
});
writeFileSync(join(output, "motion.csv"), "frame,mae,rmse,block_ssim,peak,x,y\n" +
  rows.map(row => row.join(",")).join("\n") + "\n");
const average = i => rows.reduce((sum, row) => sum + row[i], 0) / rows.length;
const sorted = [...rows].sort((a,b) => a[1] - b[1]);
console.log({ mean: average(1), ssim: average(3), best: sorted[0], worst: sorted.at(-1) });
run("ffmpeg", ["-v", "error", "-y", "-framerate", "60", "-i", join(reference,"f%d.png"),
  "-framerate", "60", "-i", join(rust,"f%06d.png"), "-filter_complex", "hstack=inputs=2",
  "-frames:v", "120", "-an", "-c:v", "libx264", "-preset", "slow", "-crf", "13",
  "-pix_fmt", "yuv420p", "-movflags", "+faststart", join(output, "motion.mp4")]);
