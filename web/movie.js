// The standalone movie API also accepts a numeric rate. In the editor the
// rational clock quantizes every video and sound boundary independently.
function movieTicks(rate, frame, frequency, mode = "nearest") {
  if (typeof rate !== "number") return rate.ticks(frame, frequency, mode);
  const t = (frame * frequency) / rate;
  return mode === "ceil" ? Math.ceil(t) : Math.round(t);
}

// The browser encodes VP8 frames. This small WebM writer places each frame
// in its own cluster so timestamps can use exact WebCodecs microseconds
// without overflowing the signed 16-bit offset in a SimpleBlock.
function webm(width, height, rate, frames, audio) {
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
  duration.setFloat64(0, movieTicks(rate, frames.length, 1e6));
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
    number(0x23e383, movieTicks(rate, 1, 1e9)),
    element(0x86, "V_VP8"),
    element(0xe0, number(0xb0, width), number(0xba, height)),
  );
  const entries = [track];
  if (audio) {
    const frequency = new DataView(new ArrayBuffer(8));
    frequency.setFloat64(0, 48000);
    entries.push(
      element(
        0xae,
        number(0xd7, 2),
        number(0x73c5, 2),
        number(0x83, 2),
        number(0x9c, 0),
        element(0x86, "A_OPUS"),
        element(0x63a2, audio.header),
        number(0x56aa, Math.round((audio.skip * 1e9) / 48000)),
        number(0x56bb, 80000000),
        element(0xe1, element(0xb5, frequency), number(0x9f, 2)),
      ),
    );
  }
  const tracks = element(0x1654ae6b, ...entries);
  const keys = [];
  let offset = info.size + tracks.size;
  const packets = audio
    ? [...frames, ...audio.packets].sort((a, b) => a.timestamp - b.timestamp)
    : frames;
  const clusters = packets.map(({ timestamp, key, data, sound, padding }) => {
    if (key && !sound) keys.push({ timestamp, offset });
    // The last audio packet may extend past the last picture. Matroska's
    // signed DiscardPadding field trims this tail with nanosecond precision.
    const block = padding
      ? element(
          0xa0,
          element(0xa1, Uint8Array.of(0x82, 0, 0, 0), data),
          element(0x75a2, uint(padding, 4)),
        )
      : element(0xa3, Uint8Array.of(sound ? 0x82 : 0x81, 0, 0, key ? 0x80 : 0), data);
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
  const segment = element(0x18538067, info, tracks, cues(cues(0).size), new Blob(clusters));
  return new Blob([header, segment], { type: "video/webm" });
}

class OpusTrack {
  #encoder;
  #source;
  #written = 0;
  #packets = [];
  #header;
  #total;

  constructor(source, rate, record, error) {
    if (!globalThis.AudioEncoder || !globalThis.AudioData)
      throw Error(
        "WebM with audio needs WebCodecs Opus support. Keep the audio in a project or film ZIP.",
      );
    this.#source = source;
    this.#total = movieTicks(rate, source.frames, 48000, "ceil");
    if (this.#total > 600 * 48000)
      throw Error("For audio exports longer than ten minutes use the native renderer.");
    this.#encoder = new AudioEncoder({
      output: (chunk, metadata) => {
        const desc = metadata?.decoderConfig?.description;
        if (desc && !this.#header) {
          const data = ArrayBuffer.isView(desc)
            ? new Uint8Array(desc.buffer, desc.byteOffset, desc.byteLength)
            : new Uint8Array(desc);
          this.#header = data.slice();
        }
        const data = record(chunk);
        if (data)
          this.#packets.push({
            data,
            key: true,
            sound: true,
            timestamp: this.#packets.length * 20000,
          });
      },
      error: (e) => error(Error("Opus encoding failed. " + e.message)),
    });
    this.#encoder.configure({
      codec: "opus",
      sampleRate: 48000,
      numberOfChannels: 2,
      bitrate: 128000,
      opus: { format: "opus", frameDuration: 20000 },
    });
  }
  get busy() {
    return this.#encoder.encodeQueueSize >= 32;
  }

  // Feed one packet at a time as pictures arrive. Never materialize the
  // full stereo mix, even on a long render.
  through(end) {
    const { track, fps, length } = this.#source;
    while (this.#written < end) {
      const data = track.render(this.#written, 960, fps, length);
      const block = new AudioData({
        format: "f32",
        numberOfFrames: 960,
        numberOfChannels: 2,
        sampleRate: 48000,
        timestamp: Math.round((this.#written * 1e6) / 48000),
        data,
      });
      try {
        this.#encoder.encode(block);
      } finally {
        block.close();
      }
      this.#written += 960;
    }
  }

  async finish() {
    // Supply the encoder's lookahead even if the stream ends at an exact
    // packet boundary. Trim to the number of packets actually needed.
    this.through(this.#total + 960);
    await this.#encoder.flush();
    const header = this.#header;
    if (
      !header ||
      header.length < 19 ||
      String.fromCharCode(...header.subarray(0, 8)) !== "OpusHead"
    )
      throw Error("This browser did not supply an Opus header.");
    const skip = header[10] + header[11] * 256;
    const samples = this.#total + skip;
    const count = Math.ceil(samples / 960);
    if (this.#packets.length < count) throw Error("Incomplete Opus audio stream.");
    this.#packets.length = count;
    this.#packets.at(-1).padding = Math.round(((count * 960 - samples) * 1e9) / 48000);
    return { header, skip, packets: this.#packets };
  }
  free() {
    if (this.#encoder.state !== "closed") this.#encoder.close();
    this.#packets = [];
  }
}

class WebMovie {
  #rate;
  #frames = [];
  #bytes = 0;
  #error = null;
  #encoder;
  #config;
  #audio;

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

  constructor(width, height, rate, sound) {
    this.#rate = rate;
    const fps = typeof rate === "number" ? rate : rate.fps;
    this.#config = {
      codec: "vp8",
      width,
      height,
      framerate: fps,
      bitrate: Math.min(24000000, Math.max(800000, Math.round(width * height * fps * 0.22))),
      latencyMode: "quality",
    };
    const record = (chunk) => {
      if (this.#error) return;
      this.#bytes += chunk.byteLength;
      if (this.#bytes > 128 * 1024 * 1024) {
        this.#error = Error("WebM exceeded 128 MiB. Choose a smaller movie size.");
        return;
      }
      const data = new Uint8Array(chunk.byteLength);
      chunk.copyTo(data);
      return data;
    };
    if (sound) this.#audio = new OpusTrack(sound, rate, record, (e) => (this.#error = e));
    try {
      this.#encoder = new VideoEncoder({
        output: (chunk) => {
          const data = record(chunk);
          if (data)
            this.#frames.push({ data, timestamp: chunk.timestamp, key: chunk.type === "key" });
        },
        error: (error) => (this.#error = error),
      });
      this.#encoder.configure(this.#config);
    } catch (error) {
      this.#audio?.free();
      if (this.#encoder && this.#encoder.state !== "closed") this.#encoder.close();
      throw error;
    }
  }

  get busy() {
    if (this.#error) throw this.#error;
    return this.#encoder.encodeQueueSize >= 4 || Boolean(this.#audio?.busy);
  }

  push(canvas, index) {
    const fps = this.#config.framerate;
    this.#audio?.through(movieTicks(this.#rate, index + 1, 48000, "ceil"));
    const timestamp = movieTicks(this.#rate, index, 1e6);
    const duration = movieTicks(this.#rate, index + 1, 1e6) - timestamp;
    const frame = new VideoFrame(canvas, { timestamp, duration });
    try {
      this.#encoder.encode(frame, { keyFrame: index % Math.max(1, Math.round(2 * fps)) === 0 });
    } finally {
      frame.close();
    }
  }

  async finish(count) {
    const [, audio] = await Promise.all([this.#encoder.flush(), this.#audio?.finish()]);
    if (this.#error) throw this.#error;
    const { width, height } = this.#config;
    if (
      !this.#frames[0]?.key ||
      this.#frames.length !== count ||
      this.#frames.some((frame, i) => frame.timestamp !== movieTicks(this.#rate, i, 1e6))
    )
      throw Error("The VP8 encoder skipped a frame. Try a smaller movie size.");
    return webm(width, height, this.#rate, this.#frames, audio);
  }

  free() {
    this.#audio?.free();
    if (this.#encoder.state !== "closed") this.#encoder.close();
    this.#frames = [];
  }
}
