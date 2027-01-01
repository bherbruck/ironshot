// Run with node web/tests/sound-roundtrip.mjs path/to/ironshot and FFmpeg on PATH.
// Compare a synthetic 48 kHz noise fixture before lossy browser video encoding
// to the native mix after a 24-bit WAV round trip.
import { runInNewContext } from "node:vm";
import { readFileSync, writeFileSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { join, resolve } from "node:path";
const exe = process.argv[2] ? resolve(process.argv[2]) : "ironshot";
function fixture() {
  const samples = 48000;
  const data = Buffer.alloc(44 + samples * 2);
  data.write("RIFF", 0);
  data.writeUInt32LE(data.length - 8, 4);
  data.write("WAVEfmt ", 8);
  data.writeUInt32LE(16, 16);
  data.writeUInt16LE(1, 20);
  data.writeUInt16LE(1, 22);
  data.writeUInt32LE(48000, 24);
  data.writeUInt32LE(96000, 28);
  data.writeUInt16LE(2, 32);
  data.writeUInt16LE(16, 34);
  data.write("data", 36);
  data.writeUInt32LE(data.length - 44, 40);
  // The first quarter second is silent. Offset trimming should remove it.
  let seed = 41;
  for (let i = 12000; i < samples; i++) {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    data.writeInt16LE((seed >>> 18) - 8192, 44 + i * 2);
  }
  return { name: "fixture.wav", mimeType: "audio/wav", buffer: data };
}

const { Soundtrack } = runInNewContext(
  ["timeline", "audio"]
    .map((n) => readFileSync(new URL("../" + n + ".js", import.meta.url), "utf8"))
    .join("\n") + "\n({Soundtrack})",
);
const bytes = fixture().buffer;
const root = mkdtempSync(join(tmpdir(), "ironshot-audio-"));
try {
  writeFileSync(join(root, "fixture.wav"), bytes);
  for (const fps of [24, 29, 30]) {
    const input = "fixture.wav";
    const row = { input, start: 6, end: 18, offset: 0.25, gain_db: -6, fade_in: 1, fade_out: 1 };
    const mixes = [
      [[row]],
      [[row], [{ ...row, gain_keys: [[2, -3]], pan_keys: [[2, -0.1]] }]],
      [
        [
          {
            ...row,
            pan: 0.25,
            keys: [
              [0, 11],
              [12, 0],
            ],
            gain_keys: [
              [0, -10],
              [9, -3],
            ],
            pan_keys: [
              [0, -1],
              [12, 1],
            ],
          },
        ],
      ],
      [[row, { ...row, start: 16, end: 24 }]],
    ];
    for (const sound of mixes) {
      const s = await Soundtrack.fromFilm(sound, async (name) => ({ name, bytes }));
      const a = s.render(0, Math.ceil((48000 * 24) / fps), fps, 24);
      writeFileSync(
        join(root, "sync.json"),
        JSON.stringify({ fps, tracks: [[{ start: 0, end: 24 }]], sound: s.film((n) => n) }),
      );
      execFileSync(exe, ["--project", "sync.json", "-o", "test.wav"], { cwd: root });
      const f = execFileSync(
        "ffmpeg",
        ["-loglevel", "error", "-i", "test.wav", "-f", "f32le", "-"],
        { cwd: root },
      );
      const b = new Float32Array(f.buffer, f.byteOffset, f.byteLength / 4);
      assert.equal(b.length, a.length, "stereo sample count");
      let err = 0,
        max = 0,
        at = 0;
      for (let i = 0; i < a.length; i++) {
        const d = Math.abs(a[i] - b[i]);
        err += d;
        if (d > max) {
          max = d;
          at = i;
        }
      }
      const details = {
        fps,
        mix: mixes.indexOf(sound),
        frames: a.length / 2,
        mae: err / a.length,
        peak: max,
        sample: Math.floor(at / 2),
      };
      console.log(details);
      assert.ok(details.mae < 3e-6 && max < 5e-5, JSON.stringify(details));
    }
  }
} finally {
  rmSync(root, { recursive: true, force: true });
}
