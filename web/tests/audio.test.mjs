import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

const source = ["timeline", "audio", "plate", "sequence", "film"]
  .map((file) => readFileSync(new URL("../" + file + ".js", import.meta.url), "utf8"))
  .join("\n");
const { WaveAsset, Soundtrack, SoundEditor, FilmProject, ViewerProject } = runInNewContext(
  source + "\n({WaveAsset,Soundtrack,SoundEditor,FilmProject,ViewerProject})",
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

test("signed sample offsets lock a 48 kHz in-point, including explicit zero", () => {
  const bytes = pcm(2, 48000);
  for (let i = 0; i < 4; i++) {
    bytes.writeInt16LE(4096 * (i + 1), 44 + i * 4);
    bytes.writeInt16LE(-4096 * (i + 1), 46 + i * 4);
  }
  const strip = {
    asset: new WaveAsset("pulse.wav", bytes),
    start: 2,
    end: 6,
    offset: 1 / 48000,
    keys: [
      [0, 1.5 / 48000],
      [4, 0.75],
    ],
  };
  const at = (audio_offset_samples) => new Soundtrack([{ ...strip, audio_offset_samples }]);
  const rate = [30000, 1001];
  // The output starts at ceil(3203.2), source 2.5 rounds to even sample 2.
  assert.deepEqual(
    Array.from(at(-3).render(3203, 4, rate, 6)),
    [0, 0, 0, 0, 0.125, -0.125, 0.25, -0.25],
  );
  assert.deepEqual(Array.from(at(0).render(3204, 2, rate, 6)), [0.375, -0.375, 0.5, -0.5]);
  assert.equal(at(1).render(3204, 1, rate, 6)[0], 0.5);
  assert.equal(at(480000).render(3204, 1, rate, 6)[0], 0);
  assert.equal(at(-480000).render(3204, 1, rate, 6)[0], 0);
  for (const bad of [null, 480001, -480001, 0.5, "2"])
    assert.throws(() => at(bad), /audio_offset_samples/);
});

test("native gain curves evaluate in dB on absolute samples, independently of seeks", () => {
  const gain_db = [
    { at: -1, value: -40, audio_range: { quiet: -60, loud: 0 } },
    { at: 1, value: 0, ease: "hold" },
    { at: 2, value: -20, ease: "smooth" },
    { at: 3, value: 0, ease: "bezier", bezier: [1, 0, 0, 1] },
    { at: 4, value: -40 },
  ];
  const clip = { asset, start: 1, end: 8, gain_db };
  const track = new Soundtrack([clip]);
  for (const [at, db] of [
    [2000, -20],
    [5999, 0],
    [6000, -20],
    [6500, -16.875],
    [9000, -20],
    [14000, -40],
    [3000, -10],
  ]) {
    const sample = track.render(at, 1, 24, 8)[0];
    assert.ok(Math.abs(sample - 0.25 * 10 ** (db / 20)) < 1e-7, String(at));
  }
  const all = track.render(0, 16000, 24, 8);
  assert.deepEqual(track.render(8803, 977, 24, 8), all.slice(8803 * 2, 9780 * 2));
  const fader = new Soundtrack([{ ...clip, gain_keys: [[0, -6]], pan_keys: [[0, 1]] }]);
  const [left, right] = fader.render(6000, 1, 24, 8);
  assert.equal(left, 0);
  assert.ok(Math.abs(right - 0.25 * 10 ** (-26 / 20)) < 1e-7);
});

test("gain keys use nearest-even boundaries independently of legacy ceil automation", () => {
  const strip = { asset, start: 0, end: 4 };
  const track = new Soundtrack([
    {
      ...strip,
      gain_db: [
        { at: 0, value: 0, ease: "hold" },
        { at: 1, value: -20, ease: "hold" },
        { at: 3, value: 0 },
      ],
    },
  ]);
  const sample = (n) => track.render(n, 1, [256, 3], 4)[0];
  assert.equal(sample(561), 0.25);
  assert.ok(Math.abs(sample(562) - 0.025) < 1e-7);
  assert.ok(Math.abs(sample(1687) - 0.025) < 1e-7);
  assert.equal(sample(1688), 0.25);
  assert.equal(track.render(562, 1, 24, 4)[0], 0.25);
  assert.ok(Math.abs(sample(562) - 0.025) < 1e-7);
});

test("equal power spans include both endpoints and preserve summed squared gain", () => {
  const clip = { asset, start: 1, end: 8, equal_power_fades: true, fade_in: 1, fade_out: 1 };
  const track = new Soundtrack([clip]);
  const level = (n) => track.render(n, 1, 24, 8)[0] / 0.25;
  assert.equal(level(2000), 0);
  assert.equal(level(3999), 1);
  assert.equal(level(14000), 1);
  assert.equal(level(15999), 0);
  const x = level(3000),
    y = level(15000);
  assert.ok(Math.abs(x * x + y * y - 1) < 1e-6);
  assert.ok(Math.abs(x - Math.SQRT1_2) < 0.001);
  assert.throws(() => new Soundtrack([{ ...clip, fade_in: 7 }]), /fades/);
  assert.throws(() => new Soundtrack([{ ...clip, equal_power_fades: 1 }]), /equal_power/);
});

test("long source remaps stay seekable across all 72,000 frames", async () => {
  const keys = Array.from({ length: 72001 }, (_, i) => [i, i % 2 ? 0.75 : 0.25]);
  const strip = { input: "sample.wav", start: 0, end: 72000, keys };
  const track = await Soundtrack.fromFilm([[strip]], async () => asset);
  for (const frame of [71999, 3, 52016, 0, 8192]) {
    assert.equal(track.render(frame * 48000, 1, 1, 72000)[0], frame % 2 ? -0.5 : 0.25);
  }
  const tail = track.render(71998 * 48000, 96000, 1, 72000);
  assert.deepEqual(track.render(71999 * 48000, 48, 1, 72000), tail.slice(96000, 96096));
  assert.equal(track.film((name) => name)[0][0].keys.length, 72001);
});

test("native curves, explicit offsets and linked movie WAVs survive portable saves", async () => {
  const movie = { name: "source.webm" };
  const decoded = new WaveAsset("source.wav", pcm(2, 48000));
  decoded.movie = movie;
  decoded.generated = true;
  const strip = {
    input: movie.name,
    start: 0,
    end: 12,
    audio_offset_samples: 0,
    equal_power_fades: true,
    fade_in: 2,
    fade_out: 3,
    gain_db: [
      { at: -2, value: -9, ease: "smooth", audio_range: { quiet: -24, loud: 0 } },
      { at: 6, value: -3, ease: "bezier", bezier: [0.2, 0.1, 0.7, 1] },
      { at: 16, value: -18 },
    ],
    gain_keys: [[1, -2]],
  };
  const rows = [[strip], [{ ...strip, audio_offset_samples: -5 }]];
  let calls = 0;
  const track = await Soundtrack.fromFilm(rows, async () => {
    calls++;
    return decoded;
  });
  assert.equal(calls, 1);
  assert.equal(track.clips[0].asset, decoded);
  const buffers = [];
  const manifest = track.pack(buffers, (source) => (source === movie ? 0 : null));
  assert.equal(buffers.length, 1);
  assert.equal(manifest.assets[0].movie, 0);
  const restored = Soundtrack.unpack(manifest, buffers[0], (id) => (id === 0 ? movie : null));
  const exported = restored.film((name, bytes, source, generated) => {
    assert.equal(source, movie);
    assert.equal(generated, true);
    return source.name;
  });
  assert.deepEqual(JSON.parse(JSON.stringify(exported)), rows);
  assert.deepEqual(restored.render(375, 1000, 24, 12), track.render(375, 1000, 24, 12));
  const unlinked = track.pack([], () => null);
  assert.equal("movie" in unlinked.assets[0], false);
  assert.equal(Soundtrack.unpack(unlinked, buffers[0]).clips[0].asset.generated, true);
  assert.throws(() => Soundtrack.unpack(manifest, buffers[0], () => null), /movie reference/);
});

test("malformed native gain keys fail before playback", () => {
  const key = { at: 0, value: -6 };
  for (const bad of [
    [],
    null,
    {},
    [[0, 0]],
    [key, key],
    [{ ...key, at: 0.1 }],
    [{ ...key, value: 37 }],
    [{ ...key, ease: "hold", bezier: [0, 0, 0, 1] }],
    [{ ...key, ease: "bezier" }],
    [{ ...key, ease: "bezier", bezier: [2, 0, 1, 0] }],
    [{ ...key, ease: "linear", audio_range: null }],
    [key, { ...key, at: 1, audio_range: { quiet: -120, loud: 0 } }],
    [{ ...key, unknown: {} }],
  ])
    assert.throws(() => Soundtrack.validateGain(bad), /gain/i);
});

test("numeric gain edits preserve imported automation and one-level undo", () => {
  const fields = new Map();
  const $ = (id) => {
    if (!fields.has(id)) fields.set(id, {});
    return fields.get(id);
  };
  const editor = {
    frame: 5,
    jumpTo(at) {
      this.frame = at;
    },
  };
  const sound = new SoundEditor($, editor);
  const gain_db = [
    { at: 0, value: -10 },
    { at: 3, value: -4, ease: "hold" },
  ];
  const track = new Soundtrack([{ asset, start: 2, end: 10, gain_db }]);
  sound.restore(track);
  const edit = (value) => {
    $("soundGain").valueAsNumber = value;
    $("soundGain").onchange();
  };
  edit(-6);
  assert.equal(sound.track.clips[0].gain_db[1].value, -6);
  assert.equal(sound.track.clips[0].gain_db[1].ease, "hold");
  assert.equal(track.clips[0].gain_db[1].value, -4);
  $("soundUndo").onclick();
  assert.equal(sound.track, track);
  editor.frame = 6;
  edit(-8);
  assert.equal(sound.track.clips[0].gain_db.length, 3);
  assert.equal(sound.track.clips[0].gain_db[2].at, 4);
  sound.replaceTrack(track);
  assert.equal(sound.track, track);
});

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
