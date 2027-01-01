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
