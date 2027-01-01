// Inspect local container timestamps only. Decoding and seeking stay with
// the browser. A ramp needs one presentation time per output-rate picture.
class MovieClock {
  static #cache = new WeakMap();
  static #maxFrames = 1_000_000;

  static frames(asset, rate) {
    const clock = FrameRate.from(rate).checked();
    const times = this.presentation(asset);
    const info = this.#cache.get(asset.bytes);
    if (info.rate !== clock.toString()) {
      for (let i = 0; i < times.length; i++)
        if (Math.abs(times[i] - times[0] - clock.seconds(i)) >= 0.00051)
          throw Error("A ramp requires a constant-rate movie at the timeline rate.");
      info.rate = clock.toString();
    }
    return times.length;
  }

  // A picture clock can address variable-rate movies by ordinal. Preserve
  // the container origin so browser seeks still reach the selected picture.
  static presentation(asset) {
    let info = this.#cache.get(asset.bytes);
    if (!info?.times) {
      info = new MovieClock(asset).#read(true);
      this.#cache.set(asset.bytes, info);
    }
    return info.times;
  }

  static start(asset) {
    return this.presentation(asset)[0];
  }

  // A malformed or unfamiliar container is not proof that sound is absent.
  static hasAudio(asset) {
    try {
      const prior = this.#cache.get(asset.bytes);
      if (prior) return prior.audio;
      const info = new MovieClock(asset).#read(false);
      this.#cache.set(asset.bytes, info);
      return info.audio;
    } catch {
      return null;
    }
  }

  constructor({ bytes, type }) {
    if (!bytes?.byteLength || bytes.byteLength > 64 << 20)
      throw Error("Expected local movie bytes up to 64 MiB.");
    this.data = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    this.webm = type === "video/webm";
    this.budget = 2_000_000;
  }

  #read(clock) {
    const file = { start: 0, end: this.data.byteLength };
    const { audio, times } = this.webm ? this.#matroska(file, clock) : this.#mp4(file, clock);
    if (!clock) return { audio };
    if (!times.length) throw Error("No movie pictures found.");
    // Decode order can differ from presentation order (e.g. H.264 B frames).
    times.sort((a, b) => a - b);
    for (let i = 0; i < times.length; i++)
      if (!Number.isFinite(times[i]) || (i && times[i] <= times[i - 1]))
        throw Error("Expected unique movie timestamps. Use a constant-rate movie.");
    return { audio, times: Object.freeze(times) };
  }

  #check(ok) {
    if (!ok) throw Error("Cannot verify movie timing. Use a standard CFR MP4 or WebM file.");
  }

  // Variable-length EBML elements have a length marker in the first byte.
  #vint(pos, end, id = false) {
    this.#check(pos < end);
    const byte = this.data.getUint8(pos++);
    const width = Math.clz32(byte) - 23;
    this.#check(width <= (id ? 4 : 8) && pos + width - 1 <= end);
    const marker = 1 << (8 - width);
    let value = id ? byte : byte - marker;
    let unknown = !id && value === marker - 1;
    for (let i = 1; i < width; i++) {
      const b = this.data.getUint8(pos++);
      value = value * 256 + b;
      unknown &&= b === 255;
    }
    this.#check(unknown || Number.isSafeInteger(value));
    return { value: unknown ? -1 : value, pos };
  }

  // Walk only known container levels. Never recurse through arbitrary data
  // or allocate an array based on an unchecked element or sample count.
  *#children({ start, end }) {
    while (start < end) {
      this.#check(--this.budget >= 0);
      let id, next;
      if (this.webm) {
        const tag = this.#vint(start, end, true);
        id = tag.value;
        const size = this.#vint(tag.pos, end);
        start = size.pos;
        this.#check(size.value !== -1 || id === 0x18538067);
        next = size.value === -1 ? end : start + size.value;
      } else {
        this.#check(start + 8 <= end);
        const size = this.data.getUint32(start);
        id = String.fromCharCode(
          ...new Uint8Array(this.data.buffer, this.data.byteOffset + start + 4, 4),
        );
        next = size === 0 ? end : start + size;
        if (size === 1) {
          this.#check(start + 16 <= end);
          next = start + Number(this.data.getBigUint64(start + 8));
        }
        start += size === 1 ? 16 : 8;
      }
      this.#check(start <= next && next <= end);
      yield { id, start, end: next };
      start = next;
    }
  }

  #find(box, id, required = true) {
    for (const item of this.#children(box)) if (item.id === id) return item;
    this.#check(!required);
  }

  #uint(box) {
    this.#check(box.end > box.start && box.end - box.start <= 8);
    let n = 0;
    for (let i = box.start; i < box.end; i++) n = n * 256 + this.data.getUint8(i);
    this.#check(Number.isSafeInteger(n));
    return n;
  }

  // Keep Opus in packet order. Container timestamps are rounded to ticks
  // and cannot express the encoder's delay to single-sample precision.
  static opus(asset) {
    if (asset.type !== "video/webm") return null;
    const movie = new MovieClock(asset);
    const segment = movie.#find({ start: 0, end: movie.data.byteLength }, 0x18538067);
    const tracks = movie.#find(segment, 0x1654ae6b);
    for (const track of movie.#children(tracks)) {
      if (track.id !== 0xae || movie.#uint(movie.#find(track, 0x83)) !== 2) continue;
      const id = movie.#find(track, 0x86);
      const text = (p, n) =>
        String.fromCharCode(...new Uint8Array(movie.data.buffer, movie.data.byteOffset + p, n));
      if (
        id.end - id.start !== 6 ||
        text(id.start, 6) !== "A_OPUS" ||
        movie.#find(track, 0x6d80, false)
      )
        return null;
      const { start, end } = movie.#find(track, 0x63a2); // CodecPrivate
      movie.#check(end - start >= 19 && text(start, 8) === "OpusHead");
      const channels = movie.data.getUint8(start + 9);
      if (movie.data.getUint8(start + 18) !== 0 || (channels !== 1 && channels !== 2)) return null;
      const number = movie.#uint(movie.#find(track, 0xd7));
      const delay = movie.#find(track, 0x56aa, false);
      return {
        channels,
        preSkip: movie.data.getUint16(start + 10, true),
        delayNs: delay ? movie.#uint(delay) : 0,
        gainDb: movie.data.getInt16(start + 16, true) / 256,
        packets: movie.#opusPackets(segment, number),
      };
    }
    return null;
  }

  *#opusPackets(segment, number) {
    for (const cluster of this.#children(segment)) {
      if (cluster.id !== 0x1f43b675) continue;
      for (const item of this.#children(cluster)) {
        const group = item.id === 0xa0;
        if (!group && item.id !== 0xa3) continue;
        const block = group ? this.#find(item, 0xa1) : item;
        const { value, pos } = this.#vint(block.start, block.end);
        this.#check(pos + 3 < block.end && value > 0);
        if (value !== number) continue;
        // Leave lacing to the browser's container decoder.
        if (this.data.getUint8(pos + 2) & 6) {
          yield null;
          return;
        }
        let paddingNs = 0;
        const field = group && this.#find(item, 0x75a2, false);
        if (field) {
          this.#check(field.end > field.start && field.end - field.start <= 8);
          paddingNs = this.data.getInt8(field.start);
          for (let p = field.start + 1; p < field.end; p++)
            paddingNs = paddingNs * 256 + this.data.getUint8(p);
          this.#check(Number.isSafeInteger(paddingNs));
        }
        const data = new Uint8Array(
          this.data.buffer,
          this.data.byteOffset + pos + 3,
          block.end - pos - 3,
        );
        yield { data, paddingNs };
      }
    }
  }

  #matroska(file, clock) {
    const segment = this.#find(file, 0x18538067);
    const tracks = this.#find(segment, 0x1654ae6b);
    let audio = false,
      video = 0;
    for (const track of this.#children(tracks)) {
      if (track.id !== 0xae) continue;
      const type = this.#uint(this.#find(track, 0x83));
      if (type === 2) audio = true;
      if (type !== 1) continue;
      if (clock) {
        this.#check(!video && !this.#find(track, 0x23314f, false));
        for (const id of [0x537f, 0x56aa]) {
          const field = this.#find(track, id, false);
          this.#check(!field || this.#uint(field) === 0);
        }
      }
      video = this.#uint(this.#find(track, 0xd7));
      this.#check(video > 0);
    }
    this.#check(video || audio);
    if (!clock) return { audio };
    this.#check(video);
    const info = this.#find(segment, 0x1549a966);
    const scale = this.#find(info, 0x2ad7b1, false);
    const ns = scale ? this.#uint(scale) : 1_000_000;
    this.#check(ns > 0);
    const times = [];
    for (const cluster of this.#children(segment)) {
      if (cluster.id !== 0x1f43b675) continue;
      const base = this.#uint(this.#find(cluster, 0xe7));
      for (let block of this.#children(cluster)) {
        if (block.id === 0xa0) block = this.#find(block, 0xa1);
        else if (block.id !== 0xa3) continue;
        const track = this.#vint(block.start, block.end);
        this.#check(track.pos + 3 < block.end && track.value > 0);
        if (track.value !== video) continue;
        // Laced packets and invisible reference frames do not provide one
        // independently seekable picture per block.
        this.#check((this.data.getUint8(track.pos + 2) & 0x0e) === 0);
        this.#check(times.length < MovieClock.#maxFrames);
        times.push(((base + this.data.getInt16(track.pos)) * ns) / 1e9);
      }
    }
    return { audio, times };
  }

  #scale(box) {
    this.#check(box.start < box.end);
    const version = this.data.getUint8(box.start);
    const offset = box.start + (version === 1 ? 20 : 12);
    this.#check(version <= 1 && offset + 4 <= box.end);
    const scale = this.data.getUint32(offset);
    this.#check(scale > 0);
    return scale;
  }

  #mp4(file, clock) {
    const moov = this.#find(file, "moov");
    let audio = false,
      video;
    for (const track of this.#children(moov)) {
      if (track.id !== "trak") continue;
      const media = this.#find(track, "mdia");
      const handler = this.#find(media, "hdlr");
      this.#check(handler.start + 12 <= handler.end);
      const type = this.data.getUint32(handler.start + 8);
      if (type === 0x736f756e) audio = true; // soun
      if (type === 0x76696465) {
        // vide
        this.#check(!clock || !video);
        video = { track, media };
      }
    }
    this.#check(video || audio);
    if (!clock) return { audio };
    this.#check(video && !this.#find(moov, "mvex", false) && !this.#find(file, "moof", false));
    const { track, media } = video;
    const scale = this.#scale(this.#find(media, "mdhd"));
    const stbl = this.#find(this.#find(media, "minf"), "stbl");
    const edits = this.#find(track, "edts", false);
    let start = 0,
      end = Infinity;
    if (edits) {
      // One unit-rate edit can remove encoder delay and trim either end.
      // Arbitrary lists can insert gaps, repeat pictures or change rate.
      const edit = this.#find(edits, "elst");
      const p = edit.start;
      this.#check(p + 8 <= edit.end && this.data.getUint32(p + 4) === 1);
      const version = this.data.getUint8(p);
      const pos = p + (version === 1 ? 24 : 16);
      this.#check(version <= 1 && pos + 4 <= edit.end && this.data.getUint32(pos) === 65536);
      start = version ? Number(this.data.getBigInt64(p + 16)) : this.data.getInt32(p + 12);
      const length = version ? Number(this.data.getBigUint64(p + 8)) : this.data.getUint32(p + 8);
      this.#check(Number.isSafeInteger(start) && start >= 0 && Number.isSafeInteger(length));
      end = length / this.#scale(this.#find(moov, "mvhd"));
    }
    const times = [];
    let tick = -start;
    for (const [count, delta] of this.#runs(this.#find(stbl, "stts"))) {
      this.#check(delta > 0 && count <= MovieClock.#maxFrames - times.length);
      for (let i = 0; i < count; i++) {
        times.push(tick);
        tick += delta;
      }
      this.#check(Number.isSafeInteger(tick));
    }
    const sizes = this.#find(stbl, "stsz", false) ?? this.#find(stbl, "stz2", false);
    if (sizes)
      this.#check(
        sizes.start + 12 <= sizes.end && this.data.getUint32(sizes.start + 8) === times.length,
      );
    const offsets = this.#find(stbl, "ctts", false);
    if (offsets) {
      let i = 0;
      for (const [count, offset] of this.#runs(offsets)) {
        this.#check(count <= times.length - i);
        for (let k = 0; k < count; k++) times[i++] += offset;
      }
      this.#check(i === times.length);
    }
    // A stream-copy trim can retain reference pictures outside the edit.
    // Check the full sample tables first, then keep only presentation
    // timestamps in the edit's half-open window. Decode order may differ.
    let visible = 0;
    for (const pts of times) {
      const seconds = pts / scale;
      if (!edits || (pts >= 0 && seconds < end)) times[visible++] = seconds;
    }
    times.length = visible;
    return { audio, times };
  }

  *#runs({ start, end, id }) {
    this.#check(start + 8 <= end);
    const version = this.data.getUint8(start);
    this.#check(version === 0 || (version === 1 && id === "ctts"));
    const count = this.data.getUint32(start + 4);
    this.#check(count <= MovieClock.#maxFrames && start + 8 + count * 8 <= end);
    for (let i = 0; i < count; i++) {
      const p = start + 8 + 8 * i;
      const n = this.data.getUint32(p);
      this.#check(n > 0);
      yield [n, version ? this.data.getInt32(p + 4) : this.data.getUint32(p + 4)];
    }
  }
}
