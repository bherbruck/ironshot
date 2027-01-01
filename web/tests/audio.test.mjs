import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

const source = ["timeline", "audio", "plate", "sequence", "film"]
  .map((file) => readFileSync(new URL("../" + file + ".js", import.meta.url), "utf8"))
  .join("\n");
const { WaveAsset, Soundtrack, FilmProject, ViewerProject } = runInNewContext(
  source + "\n({WaveAsset,Soundtrack,FilmProject,ViewerProject})",
  { Blob, TextEncoder, TextDecoder },
);
const output = {
  backend: "cpu",
  quality: "0",
  format: "webm",
  resolution: "0",
  frameStep: "1",
  animationSamples: "0",
  gifSize: "320",
  movieSize: "320",
};

function pcm(channels = 2, rate = 8000, bits = 16, codec = 1) {
  const stride = (channels * bits) / 8;
  const data = Buffer.alloc(44 + rate * stride);
  data.write("RIFF", 0);
  data.writeUInt32LE(data.length - 8, 4);
  data.write("WAVEfmt ", 8);
  data.writeUInt32LE(16, 16);
  data.writeUInt16LE(codec, 20);
  data.writeUInt16LE(channels, 22);
  data.writeUInt32LE(rate, 24);
  data.writeUInt32LE(rate * stride, 28);
  data.writeUInt16LE(stride, 32);
  data.writeUInt16LE(bits, 34);
  data.write("data", 36);
  data.writeUInt32LE(data.length - 44, 40);
  for (let i = 0; i < rate * channels; i++) {
    const value = i < (rate * channels) / 2 ? 0.25 : -0.5;
    const at = 44 + (i * bits) / 8;
    if (codec === 3) data.writeFloatLE(value, at);
    else if (bits === 8) data.writeUInt8(128 + 128 * value, at);
    else data.writeIntLE(value * 2 ** (bits - 1), at, bits / 8);
  }
  return data;
}
const asset = new WaveAsset("sample.wav", pcm());

test("PCM formats preserve sign, respect view offsets and reject malformed audio", () => {
  for (const bits of [8, 16, 24, 32]) {
    const data = pcm(1, 8000, bits);
    const bytes = Buffer.concat([Buffer.alloc(13), data]).subarray(13);
    const audio = new WaveAsset("sound.WAV", bytes);
    assert.equal(audio.frames, 8000);
    assert.equal(audio.read(0), 0.25);
    assert.equal(audio.read(7999), -0.5);
    assert.throws(() => new WaveAsset("short.wav", bytes.subarray(0, -1)), /Truncated/);
  }
  const float = pcm(2, 44100, 32, 3);
  assert.equal(new WaveAsset("float.wav", float).read(0), 0.25);
  float.writeFloatLE(NaN, 44);
  assert.throws(() => new WaveAsset("bad.wav", float), /non-finite/);
  assert.throws(() => new WaveAsset("mp3.wav", pcm(2, 8000, 16, 55)), /PCM/);
  assert.throws(() => new WaveAsset("folder/file.wav", pcm()), /filename/);
  assert.throws(() => new WaveAsset("f.wav", { length: (32 << 20) + 1 }), /32 MiB/);
});

test("NTSC trims start at the first 48 kHz sample on or after the boundary", () => {
  const track = new Soundtrack([{ asset, start: 1, end: 5 }]);
  const rate = [30000, 1001];
  const mix = track.render(0, 8010, rate, 6);
  assert.equal(mix[1601 * 2], 0);
  assert.equal(mix[1602 * 2], 0.25);
  assert.equal(mix[8007 * 2], 0.25);
  assert.equal(mix[8008 * 2], 0);
  assert.deepEqual(track.render(1550, 6460, rate, 6), mix.slice(1550 * 2));
});

test("sample-exact trims, gain, gaps and seeks are independent of render block size", () => {
  const track = new Soundtrack([
    {
      asset,
      start: 2,
      end: 10,
      offset: 0.5,
      gain_db: 20 * Math.log10(0.5),
      fade_in: 2,
      fade_out: 2,
    },
  ]);
  const mix = track.render(0, 24000, 24, 12);
  assert.equal(mix[4000 * 2], 0);
  assert.equal(mix[6000 * 2], -0.125);
  assert.equal(mix[8000 * 2], -0.25);
  assert.equal(mix[18000 * 2], -0.125);
  assert.equal(mix[20000 * 2], 0);
  assert.deepEqual(track.render(5887, 9123, 24, 12), mix.slice(5887 * 2, 15010 * 2));
  const offset = track.render(0, 30000, 29, 10);
  assert.deepEqual(offset.slice(10241 * 2, 20124 * 2), track.render(10241, 9883, 29, 10));
});

test("same-row clips crossfade, other tracks add, trims interpolate and native remaps seek", () => {
  const first = { asset, start: 0, end: 8 };
  const second = { asset, start: 4, end: 10, offset: 0.5 };
  const pair = new Soundtrack([first, second]);
  assert.equal(pair.render(12000, 1, 24, 10)[0], -0.125);
  assert.equal(new Soundtrack([first, { ...second, track: 1 }]).render(12000, 1, 24, 10)[0], -0.25);
  const reversed = new Soundtrack([
    {
      ...first,
      keys: [
        [0, 0.75],
        [8, 0],
      ],
    },
  ]);
  assert.equal(reversed.render(0, 1, 24, 10)[0], -0.5);
  assert.equal(reversed.render(14000, 1, 24, 10)[0], 0.25);
  const oneSide = new Soundtrack([{ ...first, pan: -1 }]);
  assert.equal(oneSide.render(0, 1, 24, 8)[1], 0);
  assert.throws(() => new Soundtrack([first, second, { ...first, start: 6, end: 14 }]), /overlap/);
  assert.throws(
    () =>
      new Soundtrack([
        {
          ...first,
          keys: [
            [0, 1],
            [2, 0],
          ],
        },
      ]),
    /remap/,
  );
  assert.throws(() => new Soundtrack([{ ...first, gain_db: 42 }]), /gain/);
  assert.throws(() => new Soundtrack([{ ...first, offset: NaN }]), /offset/);
  assert.throws(() => new Soundtrack([{ ...first, track: 8 }]), /A8/);
});

test("local automation interpolates decibels and stereo balance with held endpoints", () => {
  const item = {
    asset,
    start: 2,
    end: 12,
    gain_keys: [
      [1, -12],
      [5, 0],
    ],
    pan_keys: [
      [1, -1],
      [5, 1],
    ],
  };
  const mix = new Soundtrack([item]);
  const at = (frame) => mix.render(frame * 2000, 1, 24, 12);
  assert.ok(Math.abs(at(2)[0] - 0.25 * 10 ** (-12 / 20)) < 1e-6);
  assert.equal(at(2)[1], 0);
  assert.ok(Math.abs(at(5)[0] - 0.25 * 10 ** (-6 / 20)) < 1e-6);
  assert.equal(at(5)[1], at(5)[0]);
  assert.equal(at(11)[0], 0);
  assert.equal(at(11)[1], 0.25);
  assert.throws(() => new Soundtrack([{ ...item, pan_keys: [[0, 2]] }]), /balance/);
  assert.throws(
    () =>
      new Soundtrack([
        {
          ...item,
          gain_keys: [
            [0, -6],
            [12, -6],
          ],
        },
      ]),
    /Gain/,
  );
});

test("native and portable edits preserve all clips and store shared WAV bytes once", async () => {
  const strip = {
    input: "sample.wav",
    start: 1,
    end: 16,
    offset: 0.1,
    gain_db: -5,
    pan: 0.5,
    fade_in: 2,
    fade_out: 3,
    keys: [
      [0, 0],
      [15, 0.5],
    ],
  };
  const doc = {
    tracks: [[{ start: 0, end: 24 }]],
    sound: [
      [strip],
      [],
      [
        {
          ...strip,
          start: 7,
          end: 22,
          gain_keys: [
            [1, -6],
            [4, 2],
          ],
          pan_keys: [[0, 0]],
        },
      ],
    ],
  };
  const file = { name: asset.name, size: asset.bytes.length, arrayBuffer: async () => asset.bytes };
  const read = (spec) =>
    FilmProject.read(
      [{ name: "demo.json", size: 999, text: async () => JSON.stringify(spec) }, file],
      output,
    );
  const edit = await read(doc);
  const project = ViewerProject.packSequence(edit, edit.sequence, edit.edit, edit.soundtrack);
  const bytes = Buffer.from(await project.arrayBuffer());
  assert.equal(bytes.readUInt32LE(8), 3);
  assert.equal(bytes.readUInt32LE(28), file.size);
  const loaded = await ViewerProject.unpack(project);
  const native = FilmProject.write(loaded.sequence, 1, loaded.soundtrack);
  assert.deepEqual(JSON.parse(new TextDecoder().decode(native.bytes)).sound, doc.sound);
  assert.equal(native.assets.size, 1);
  assert.deepEqual(
    loaded.soundtrack.render(0, 48000, 24, 24),
    edit.soundtrack.render(0, 48000, 24, 24),
  );
  bytes[bytes.length - 1] ^= 128;
  await assert.rejects(ViewerProject.unpack(new Blob([bytes])), /checksum/);
  bytes.writeUInt32LE(0xffffffff, 28);
  await assert.rejects(ViewerProject.unpack(new Blob([bytes])), /64 MiB/);
  await assert.rejects(read({ ...doc, sound: [[{ ...strip, duck: {} }]] }), /native/);
  await assert.rejects(read({ ...doc, sound: [[{ ...strip, input: "remote.mp3" }]] }), /WAV/);
});
