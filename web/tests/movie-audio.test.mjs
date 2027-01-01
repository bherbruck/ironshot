import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { runInNewContext } from "node:vm";

const source = ["timeline", "audio", "movie-audio"]
  .map((file) => readFileSync(new URL("../" + file + ".js", import.meta.url), "utf8"))
  .join("\n");

function load(OfflineAudioContext, hasAudio) {
  return runInNewContext(source + "\n({MovieAudio, WaveAsset, Soundtrack})", {
    OfflineAudioContext,
    MovieClock: hasAudio && { hasAudio },
  });
}

function movie() {
  return {
    name: "shot.webm",
    video: true,
    duration: 1,
    bytes: Buffer.from([99, 1, 2, 3, 99]).subarray(1, 4),
  };
}

function decoded(...channels) {
  return {
    length: channels[0].length,
    numberOfChannels: channels.length,
    sampleRate: 48000,
    getChannelData: (i) => Float32Array.from(channels[i]),
  };
}

function samples(wave) {
  return Array.from({ length: wave.frames * wave.channels }, (_, i) => wave.read(i));
}

// Two WebM blocks with the usual 312-frame OpusHead lookahead. Both timing
// fields describe the same delay. FFmpeg reports the first packet at -7 ms.
function opusMovie({ skip = 312, padding = 13500000, gain = 0, toc = 0xfc } = {}) {
  const element = (id, ...parts) => {
    const bytes = Buffer.concat(parts);
    assert.ok(bytes.length < 127);
    return Buffer.concat([Buffer.from(id, "hex"), Buffer.of(128 + bytes.length), bytes]);
  };
  const head = Buffer.alloc(19);
  head.write("OpusHead");
  head[8] = 1;
  head[9] = 2;
  head.writeUInt16LE(skip, 10);
  head.writeUInt32LE(48000, 12);
  head.writeInt16LE(gain * 256, 16);
  const delay = Buffer.alloc(4);
  delay.writeUInt32BE(6500000);
  const pad = Buffer.alloc(8);
  pad.writeBigInt64BE(BigInt(padding));
  const track = element(
    "ae",
    element("83", Buffer.of(2)),
    element("d7", Buffer.of(2)),
    element("86", Buffer.from("A_OPUS")),
    element("63a2", head),
    element("56aa", delay),
  );
  const segment = element(
    "18538067",
    element("1654ae6b", track),
    element(
      "1f43b675",
      element("e7", Buffer.of(0)),
      element("a3", Buffer.of(0x81, 0, 0, 0x80, 1)),
      element("a3", Buffer.of(0x82, 0, 0, 0x80, toc, 0)),
      element("a0", element("a1", Buffer.of(0x82, 0, 20, 0, toc, 0)), element("75a2", pad)),
    ),
  );
  const bytes = Buffer.concat([Buffer.of(99), segment]).subarray(1);
  return { ...movie(), type: "video/webm", bytes };
}

function packetDecoder() {
  const clock = readFileSync(new URL("../movie-clock.js", import.meta.url), "utf8");
  class AudioDecoder {
    static async isConfigSupported(config) {
      assert.deepEqual({ ...config }, { codec: "opus", sampleRate: 48000, numberOfChannels: 2 });
      return { supported: true };
    }
    constructor({ output }) {
      this.output = output;
    }
    configure() {}
    count = 0;
    decode({ timestamp, data }) {
      assert.equal(timestamp, this.count * 20000);
      assert.deepEqual([...data], [0xfc, 0]);
      this.output({
        sampleRate: 48000,
        numberOfFrames: 960,
        numberOfChannels: 2,
        copyTo(dest, { planeIndex, format }) {
          assert.equal(format, "f32-planar");
          dest[311] = 1;
          dest[312] = planeIndex ? -0.25 : 0.75;
        },
        close() {},
      });
      this.count++;
    }
    async flush() {
      assert.equal(this.count, 2);
    }
    close() {}
  }
  class EncodedAudioChunk {
    constructor(chunk) {
      Object.assign(this, chunk);
    }
  }
  return runInNewContext(clock + "\n" + source + "\nMovieAudio", {
    AudioDecoder,
    EncodedAudioChunk,
  });
}

test("WebM Opus uses exact lookahead and end padding once, even with rounded packet times", async () => {
  for (const skip of [312, 0]) {
    const wave = await packetDecoder().decode(opusMovie({ skip }));
    assert.equal(wave.frames, 960);
    assert.deepEqual(samples(wave).slice(0, 4), [0.75, -0.25, 0, 0]);
    assert.deepEqual(samples(wave).slice(-2), [1, 1]);
  }
});

test("negative DiscardPadding trims the beginning of its block and Opus gain is honored", async () => {
  const wave = await packetDecoder().decode(opusMovie({ padding: -6500000, gain: -6 }));
  assert.equal(wave.frames, 1296);
  const gain = 10 ** (-6 / 20);
  for (const frame of [0, 648]) {
    assert.equal(wave.read(2 * frame), Math.fround(0.75 * gain));
    assert.equal(wave.read(2 * frame + 1), Math.fround(-0.25 * gain));
  }
});

test("invalid packet lengths and excessive padding reject before submitting WebCodecs work", async () => {
  await assert.rejects(packetDecoder().decode(opusMovie({ padding: 30000000 })), /discard padding/);
  await assert.rejects(packetDecoder().decode(opusMovie({ toc: 0xff })), /packet duration/);
});

test("movie imports preserve the image buffer and stereo float samples through bundle reload", async () => {
  const asset = movie();
  const { MovieAudio, WaveAsset, Soundtrack } = load(
    class {
      constructor(...args) {
        assert.deepEqual(args, [2, 1, 48000]);
      }
      async decodeAudioData(buffer) {
        assert.deepEqual([...new Uint8Array(buffer)], [1, 2, 3]);
        structuredClone(buffer, { transfer: [buffer] });
        return decoded([1.25, 0, -1e-7], [0, -0.25, 0]);
      }
    },
    (plate) => {
      assert.equal(plate, asset);
      return true;
    },
  );

  const wave = await MovieAudio.decode(asset);
  assert.deepEqual([...asset.bytes], [1, 2, 3]);
  assert.ok(wave instanceof WaveAsset);
  assert.equal(wave.name, "shot.webm.wav");
  assert.equal(wave.rate, 48000);
  assert.equal(wave.channels, 2);
  assert.equal(wave.frames, 3);
  assert.equal(wave.seconds, 3 / 48000);
  const bytes = Buffer.from(wave.bytes);
  assert.equal(bytes.readUInt32LE(4), bytes.length - 8);
  assert.equal(bytes.readUInt16LE(20), 3);
  assert.equal(bytes.toString("ascii", 38, 42), "fact");
  assert.equal(bytes.readUInt32LE(46), wave.frames);

  const track = new Soundtrack([{ asset: wave, start: 0, end: 1 }]);
  const buffers = [];
  const saved = track.pack(buffers);
  const restored = Soundtrack.unpack(saved, buffers[0]).clips[0].asset;
  assert.deepEqual(samples(restored), [1.25, 0, 0, -0.25, Math.fround(-1e-7), 0]);
});

test("mono uses equal-power centering, including movies without timing metadata", async () => {
  for (const hasAudio of [undefined, () => null]) {
    const { MovieAudio } = load(
      class {
        async decodeAudioData() {
          return decoded([0.75, 0]);
        }
      },
      hasAudio,
    );
    const asset = movie();
    asset.name = "x".repeat(235) + ".webm";
    const wave = await MovieAudio.decode(asset);
    assert.ok(wave.name.endsWith(".wav") && wave.name.length <= 240);
    const peak = Math.fround(0.75 * Math.SQRT1_2);
    assert.deepEqual(samples(wave), [peak, peak, 0, 0]);
  }
});

test("silent movies skip the decoder, but unreadable tracks report errors", async () => {
  const silent = load(undefined, () => false);
  assert.equal(await silent.MovieAudio.decode({ ...movie(), duration: 200 }), null);
  await assert.rejects(load().MovieAudio.decode(movie()), /Web Audio is unavailable/);
  const cause = Error("EncodingError");
  const { MovieAudio } = load(
    class {
      async decodeAudioData() {
        throw cause;
      }
    },
    () => null,
  );
  await assert.rejects(MovieAudio.decode(movie()), {
    message: /shot\.webm.*codec.*separate WAV/,
    cause,
  });
});

test("both duration and actual decode length must fit a 32 MiB float WAV", async () => {
  let calls = 0;
  const { MovieAudio } = load(
    class {
      async decodeAudioData() {
        calls++;
        return {
          ...decoded([0], [0]),
          length: Math.floor(((32 << 20) - 58) / 8) + 1,
        };
      }
    },
  );
  await assert.rejects(MovieAudio.decode({ ...movie(), duration: 90 }), /32 MiB/);
  assert.equal(calls, 0);
  await assert.rejects(MovieAudio.decode(movie()), /32 MiB/);
  assert.equal(calls, 1);
});

test("invalid inputs and empty or corrupt decoder output cannot silently mute a clip", async () => {
  let output;
  const { MovieAudio } = load(
    class {
      async decodeAudioData() {
        return output;
      }
    },
  );
  await assert.rejects(MovieAudio.decode({ ...movie(), video: false }), /local movie/);
  await assert.rejects(MovieAudio.decode({ ...movie(), duration: Infinity }), /known duration/);
  output = decoded([]);
  await assert.rejects(MovieAudio.decode(movie()), /No readable audio/);
  output = decoded([NaN]);
  await assert.rejects(MovieAudio.decode(movie()), /non-finite/);
  output = { ...decoded([0]), sampleRate: 44100 };
  await assert.rejects(MovieAudio.decode(movie()), /resample/);
  output = decoded([0], [0], [1]);
  await assert.rejects(MovieAudio.decode(movie()), /Unsupported channel layout/);
});

test("5.1 tracks route through a full-length stereo offline context", async () => {
  const surround = decoded([0, 0], [0, 0], [1, 0], [0, 0], [0, 0], [0, 0]);
  const contexts = [];
  let started = false;
  const { MovieAudio } = load(
    class {
      constructor(...args) {
        contexts.push(args);
        this.destination = {};
      }
      async decodeAudioData() {
        return surround;
      }
      createBufferSource() {
        const destination = this.destination;
        return {
          connect(node) {
            assert.equal(node, destination);
          },
          start() {
            assert.equal(this.buffer, surround);
            started = true;
          },
        };
      }
      async startRendering() {
        assert.ok(started);
        return decoded([0.5, 0], [0.5, 0]);
      }
    },
  );
  const wave = await MovieAudio.decode(movie());
  assert.deepEqual(contexts, [
    [2, 1, 48000],
    [2, 2, 48000],
  ]);
  assert.deepEqual(samples(wave), [0.5, 0.5, 0, 0]);
});
