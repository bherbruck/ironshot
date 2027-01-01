// The browser encodes VP8 frames. This small WebM writer places each frame
// in its own cluster so timestamps can use exact WebCodecs microseconds
// without overflowing the signed 16-bit offset in a SimpleBlock.
function webm(width, height, fps, frames) {
  const uint = (value, bytes = 1) => {
    while (value >= 256 ** bytes) bytes++;
    const out = new Uint8Array(bytes);
    for (let i = bytes - 1; i >= 0; i--) {
      out[i] = value % 256;
      value = Math.floor(value / 256);
    }
    return out;
  };
  const element = (id, ...parts) => {
    const data = new Blob(parts);
    // EBML sizes have a leading length bit. All ones means unknown size.
    let marker = 128;
    while (data.size >= marker - 1) marker *= 128;
    return new Blob([uint(id), uint(marker + data.size), data]);
  };
  const number = (id, value) => element(id, uint(value));
  const header = element(
    0x1a45dfa3,
    number(0x4286, 1),
    number(0x42f7, 1),
    number(0x42f2, 4),
    number(0x42f3, 8),
    element(0x4282, "webm"),
    number(0x4287, 4),
    number(0x4285, 2),
  );
  const duration = new DataView(new ArrayBuffer(8));
  duration.setFloat64(0, (frames.length * 1e6) / fps);
  const info = element(
    0x1549a966,
    number(0x2ad7b1, 1000),
    element(0x4489, duration),
    element(0x4d80, "Ironshot"),
    element(0x5741, "Ironshot"),
  );
  const track = element(
    0xae,
    number(0xd7, 1),
    number(0x73c5, 1),
    number(0x83, 1),
    number(0x9c, 0),
    number(0x23e383, Math.round(1e9 / fps)),
    element(0x86, "V_VP8"),
    element(0xe0, number(0xb0, width), number(0xba, height)),
  );
  const tracks = element(0x1654ae6b, track);
  const keys = [];
  let offset = info.size + tracks.size;
  const clusters = frames.map(({ timestamp, key, data }) => {
    if (key) keys.push({ timestamp, offset });
    const block = element(0xa3, Uint8Array.of(0x81, 0, 0, key ? 0x80 : 0), data);
    const cluster = element(0x1f43b675, number(0xe7, timestamp), block);
    offset += cluster.size;
    return cluster;
  });
  // Put the seek index before the clusters. Fixed-width cluster offsets keep
  // its size unchanged when shifting positions to account for the index.
  const cues = (shift) =>
    element(
      0x1c53bb6b,
      ...keys.map(({ timestamp, offset }) =>
        element(
          0xbb,
          number(0xb3, timestamp),
          element(0xb7, number(0xf7, 1), element(0xf1, uint(offset + shift, 4))),
        ),
      ),
    );
  const segment = element(0x18538067, info, tracks, cues(cues(0).size), ...clusters);
  return new Blob([header, segment], { type: "video/webm" });
}

class WebMovie {
  #frames = [];
  #bytes = 0;
  #error = null;
  #encoder;
  #config;

  static async supported() {
    if (!globalThis.VideoEncoder || !globalThis.VideoFrame) return false;
    try {
      const result = await VideoEncoder.isConfigSupported({
        codec: "vp8",
        width: 640,
        height: 360,
        framerate: 24,
        bitrate: 2000000,
      });
      return result.supported;
    } catch {
      return false;
    }
  }

  constructor(width, height, fps) {
    this.#config = {
      codec: "vp8",
      width,
      height,
      framerate: fps,
      bitrate: Math.min(24000000, Math.max(800000, Math.round(width * height * fps * 0.22))),
      latencyMode: "quality",
    };
    this.#encoder = new VideoEncoder({
      output: (chunk) => {
        if (this.#error) return;
        this.#bytes += chunk.byteLength;
        if (this.#bytes > 128 * 1024 * 1024) {
          this.#error = Error("WebM exceeded 128 MiB. Choose a smaller movie size.");
          return;
        }
        const data = new Uint8Array(chunk.byteLength);
        chunk.copyTo(data);
        this.#frames.push({ data, timestamp: chunk.timestamp, key: chunk.type === "key" });
      },
      error: (error) => (this.#error = error),
    });
    this.#encoder.configure(this.#config);
  }

  get busy() {
    if (this.#error) throw this.#error;
    return this.#encoder.encodeQueueSize >= 4;
  }

  push(canvas, index) {
    const fps = this.#config.framerate;
    const timestamp = Math.round((index * 1e6) / fps);
    const duration = Math.round(((index + 1) * 1e6) / fps) - timestamp;
    const frame = new VideoFrame(canvas, { timestamp, duration });
    try {
      this.#encoder.encode(frame, { keyFrame: index % (2 * fps) === 0 });
    } finally {
      frame.close();
    }
  }

  async finish(count) {
    await this.#encoder.flush();
    if (this.#error) throw this.#error;
    const { width, height, framerate } = this.#config;
    if (
      !this.#frames[0]?.key ||
      this.#frames.length !== count ||
      this.#frames.some((frame, i) => frame.timestamp !== Math.round((i * 1e6) / framerate))
    )
      throw Error("The VP8 encoder skipped a frame. Try a smaller movie size.");
    return webm(width, height, framerate, this.#frames);
  }

  free() {
    if (this.#encoder.state !== "closed") this.#encoder.close();
    this.#frames = [];
  }
}
