import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";

const source = readFileSync(new URL("../movie.js", import.meta.url), "utf8");

// Read EBML element boundaries independently of the writer, including
// multi-byte sizes at the reserved unknown-length values.
function elements(buffer) {
  const result = [];
  for (let start = 0; start < buffer.length;) {
    const idLength = Math.clz32(buffer[start]) - 23;
    const id = buffer.readUIntBE(start, idLength);
    const sizeAt = start + idLength;
    const sizeLength = Math.clz32(buffer[sizeAt]) - 23;
    const marker = 2 ** (7 * sizeLength);
    const size = buffer.readUIntBE(sizeAt, sizeLength) - marker;
    const offset = sizeAt + sizeLength;
    assert.ok(size >= 0 && size < marker - 1);
    assert.ok(offset + size <= buffer.length);
    result.push({ id, start, data: buffer.subarray(offset, offset + size) });
    start = offset + size;
  }
  return result;
}

test("WebM seek entries point to keyframe clusters and preserve exact VP8 packets", async () => {
  const mux = runInNewContext(source + "\nwebm", { Blob });
  const frames = [122, 123, 124, 16378, 16379, 16380].map((size, i) => ({
    data: Buffer.alloc(size, i),
    key: i % 2 === 0,
    timestamp: Math.round((i * 1e6) / 24),
  }));
  const movie = mux(640, 360, 24, frames);
  assert.equal(movie.type, "video/webm");
  const [header, segment] = elements(Buffer.from(await movie.arrayBuffer()));
  assert.equal(header.id, 0x1a45dfa3);
  assert.equal(segment.id, 0x18538067);
  const [info, tracks, cues, ...clusters] = elements(segment.data);
  assert.equal(elements(info.data)[1].data.readDoubleBE(), 250000);
  assert.ok(tracks.data.includes("V_VP8"));
  const points = elements(cues.data);
  assert.equal(points.length, 3);
  assert.equal(clusters.length, frames.length);
  for (const [index, cluster] of clusters.entries()) {
    const frame = frames[index];
    const [timestamp, block] = elements(cluster.data);
    assert.equal(timestamp.data.readUIntBE(0, timestamp.data.length), frame.timestamp);
    assert.equal(block.data[3] === 0x80, frame.key);
    assert.deepEqual(block.data.subarray(4), frame.data);
    if (frame.key) {
      const [, position] = elements(points[index / 2].data);
      assert.equal(elements(position.data)[1].data.readUInt32BE(), cluster.start);
    }
  }
});

test("NTSC WebCodecs timestamps, cue spacing and muxed duration use absolute boundaries", async () => {
  const timeline = readFileSync(new URL("../timeline.js", import.meta.url), "utf8");
  let index = 0;
  class VideoFrame {
    constructor(canvas, timing) {
      const at = (i) => Math.round((i * 1001000) / 30);
      assert.equal(timing.timestamp, at(index));
      assert.equal(timing.duration, at(index + 1) - at(index));
      this.timestamp = timing.timestamp;
    }
    close() {}
  }
  class VideoEncoder {
    constructor({ output }) {
      this.output = output;
    }
    configure(config) {
      assert.equal(config.framerate, 30000 / 1001);
    }
    encode(frame, { keyFrame }) {
      assert.equal(keyFrame, index % 60 === 0);
      this.output({
        type: keyFrame ? "key" : "delta",
        timestamp: frame.timestamp,
        byteLength: 1,
        copyTo() {},
      });
      index++;
    }
    async flush() {}
    close() {}
  }
  const { FrameRate, WebMovie } = runInNewContext(
    source + "\n" + timeline + "\n({FrameRate,WebMovie})",
    { VideoEncoder, VideoFrame, Blob },
  );
  const movie = new WebMovie(320, 180, new FrameRate(30000, 1001));
  for (let i = 0; i < 300; i++) movie.push({}, i);
  const blob = await movie.finish(300);
  movie.free();
  const [, segment] = elements(Buffer.from(await blob.arrayBuffer()));
  const [info, tracks, cues, ...clusters] = elements(segment.data);
  assert.equal(elements(info.data)[1].data.readDoubleBE(), 10010000);
  const duration = elements(elements(tracks.data)[0].data).find((e) => e.id === 0x23e383).data;
  assert.equal(duration.readUIntBE(0, duration.length), 33366667);
  assert.equal(elements(cues.data).length, 5);
  assert.equal(clusters.length, 300);
});

test("Opus clusters interleave with video, account for pre-skip and trim the last packet", async () => {
  const mux = runInNewContext(source + "\nwebm", { Blob });
  const header = Buffer.from([
    79, 112, 117, 115, 72, 101, 97, 100, 1, 2, 56, 1, 128, 187, 0, 0, 0, 0, 0,
  ]);
  const frames = [0, 40000].map((timestamp) => ({ timestamp, data: Buffer.from([1]), key: true }));
  const packets = [0, 20000, 40000, 60000, 80000].map((timestamp) => ({
    timestamp,
    sound: true,
    data: Buffer.from([2]),
    key: true,
  }));
  packets.at(-1).padding = 13500000;
  const blob = mux(320, 180, 25, frames, { header, skip: 312, packets });
  const [, segment] = elements(Buffer.from(await blob.arrayBuffer()));
  const [, tracks, cues, ...clusters] = elements(segment.data);
  const [, audio] = elements(tracks.data);
  const fields = elements(audio.data);
  const data = (id) => fields.find((el) => el.id === id).data;
  const value = (id) => data(id).readUIntBE(0, data(id).length);
  assert.equal(value(0xd7), 2);
  assert.equal(value(0x56aa), 6500000);
  assert.equal(value(0x56bb), 80000000);
  assert.equal(data(0x86).toString(), "A_OPUS");
  assert.deepEqual(data(0x63a2), header);
  assert.equal(elements(data(0xe1))[0].data.readDoubleBE(), 48000);
  assert.deepEqual(
    clusters.map((c) => elements(c.data)[0].data).map((t) => t.readUIntBE(0, t.length)),
    [0, 0, 20000, 40000, 40000, 60000, 80000],
  );
  const [block, pad] = elements(elements(clusters.at(-1).data)[1].data);
  assert.equal(block.data[0], 0x82);
  assert.equal(pad.id, 0x75a2);
  assert.equal(pad.data.readInt32BE(), 13500000);
  const positions = elements(cues.data).map((cue) =>
    elements(elements(cue.data)[1].data)[1].data.readUInt32BE(),
  );
  assert.deepEqual(positions, [clusters[0].start, clusters[3].start]);
});

test("lack of Opus support never produces a silent video for a sound edit", () => {
  const Movie = runInNewContext(source + "\nWebMovie");
  assert.throws(() => new Movie(320, 180, 24, { frames: 24 }), /Opus/);
});

test("the encoder releases every frame, throttles a full queue and rejects missing packets", async () => {
  let closed = 0;
  let duration = 0;
  class VideoFrame {
    constructor(canvas, timing) {
      assert.equal(timing.timestamp, duration);
      duration += timing.duration;
    }
    close() {
      closed++;
    }
  }
  class VideoEncoder {
    encodeQueueSize = 0;
    configure() {}
    encode() {
      this.encodeQueueSize++;
    }
    async flush() {}
    close() {
      this.state = "closed";
    }
  }
  const Movie = runInNewContext(source + "\nWebMovie", { VideoFrame, VideoEncoder });
  const movie = new Movie(320, 176, 24);
  assert.equal(movie.busy, false);
  for (let i = 0; i < 4; i++) movie.push({}, i);
  assert.equal(closed, 4);
  assert.equal(duration, 166667);
  assert.equal(movie.busy, true);
  await assert.rejects(movie.finish(4), /skipped a frame/);
  movie.free();
});
