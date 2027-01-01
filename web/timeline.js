// Store an editing rate as an integer ratio. Playback interpolates between
// absolute frame boundaries. Encoders and audio round those boundaries once.
class FrameRate {
  constructor(n, d = 1) {
    if (![n, d].every((x) => Number.isSafeInteger(x) && x > 0))
      throw RangeError("Use a positive frame rate or fraction, such as 30000/1001.");
    let a = n,
      b = d;
    while (b) [a, b] = [b, a % b];
    this.n = n / a;
    this.d = d / a;
    this.fps = this.n / this.d;
    Object.freeze(this);
  }
  static from(value) {
    if (value instanceof FrameRate) return value;
    if (Array.isArray(value) && value.length === 2) return new FrameRate(value[0], value[1]);
    if (Number.isFinite(value) && !Number.isInteger(value)) {
      const n = Math.round(value * 1001);
      return n / 1001 === value ? new FrameRate(n, 1001) : FrameRate.parse(String(value));
    }
    return new FrameRate(value);
  }
  static read(doc, prefix = "", fallback) {
    const fps = doc[prefix + "fps"];
    const pair = doc[prefix + "rate"];
    if (pair != null && fps != null)
      throw Error("Choose either " + prefix + "fps or " + prefix + "rate.");
    if (
      pair != null &&
      (!Array.isArray(pair) ||
        pair.length !== 2 ||
        !pair.every((x) => Number.isInteger(x) && x > 0 && x <= 0xffffffff))
    )
      throw Error(
        "Expected " + prefix + "rate as [numerator, denominator] with positive 32-bit integers.",
      );
    if (fps != null && !Number.isInteger(fps))
      throw Error("Use a whole " + prefix + "fps value or an exact " + prefix + "rate pair.");
    return FrameRate.from(pair ?? fps ?? fallback).checked();
  }
  static parse(text) {
    const value = text.trim();
    const ntsc = new Map([
      ["23.976", 24000],
      ["29.97", 30000],
      ["47.952", 48000],
      ["59.94", 60000],
      ["119.88", 120000],
    ]);
    if (ntsc.has(value)) return new FrameRate(ntsc.get(value), 1001);
    if (/^\d+\s*\/\s*\d+$/.test(value))
      return FrameRate.from(value.split("/").map(Number)).checked();
    if (!/^\d+(?:\.\d{1,9})?$/.test(value))
      throw RangeError("Enter a rate such as 24 or 30000/1001.");
    const [whole, part = ""] = value.split(".");
    return new FrameRate(Number(whole + part), 10 ** part.length).checked();
  }
  checked(max = 240) {
    if (this.fps < 1 || this.fps > max)
      throw RangeError("Choose a frame rate from 1 to " + max + " fps.");
    if (this.n > 0xffffffff || this.d > 0xffffffff)
      throw RangeError("Use a frame rate with a numerator and denominator up to 4,294,967,295.");
    return this;
  }
  fields(prefix = "") {
    return this.d === 1 ? { [prefix + "fps"]: this.n } : { [prefix + "rate"]: [this.n, this.d] };
  }
  toString() {
    return this.d === 1 ? String(this.n) : this.n + "/" + this.d;
  }
  scaled(speed, step = 1) {
    // Transport speeds are multiples of one quarter.
    return new FrameRate(this.n * (speed * 4), this.d * 4 * step);
  }
  seconds(frame) {
    return (frame * this.d) / this.n;
  }
  ticks(frame, frequency, mode = "nearest") {
    const n = BigInt(this.n);
    const bias = mode === "ceil" ? n - 1n : mode === "floor" ? 0n : n / 2n;
    return Number((BigInt(frame) * BigInt(frequency) * BigInt(this.d) + bias) / n);
  }
  framesForSamples(samples, frequency) {
    const period = BigInt(frequency) * BigInt(this.d);
    return Number((BigInt(samples) * BigInt(this.n) + period - 1n) / period);
  }
}

// Supply timestamps from the same clock, e.g. performance.now() and RAF.
class Timeline {
  #length;
  #fps;
  #speed = 1;
  #position = 0;
  #anchor = 0;
  #start = null;
  #last = 0;
  #duration = null;
  loop = true;

  constructor(length, fps) {
    if (!Number.isSafeInteger(length) || length < 1) {
      throw new RangeError("Expected a positive integer frame count");
    }
    this.clock = FrameRate.from(fps).checked();
    this.#length = length;
    this.#fps = this.clock.fps;
  }

  // Authored time is continuous. Keep the terminal pose available for
  // scrubbing, separate from the half-open interval used for loop exports.
  static clip(seconds) {
    if (!Number.isFinite(seconds) || seconds < 0) throw RangeError("Invalid animation duration");
    const frames = Math.max(1, Math.ceil(seconds * 24 - 1e-5));
    const timeline = new Timeline(frames, 24);
    timeline.#duration = seconds;
    return timeline;
  }

  get duration() {
    return this.#duration;
  }
  get maxFrame() {
    if (this.#duration === null) return this.#length - 1;
    return this.#duration === 0 ? 0 : this.#length;
  }
  seconds(frame) {
    const value = this.clock.seconds(frame ?? this.#position);
    return this.#duration === null ? value : Math.min(value, this.#duration);
  }
  phase(frame) {
    if (this.#duration === null) return (frame ?? this.frame) / this.#length;
    return this.#duration === 0 ? 0 : this.seconds(frame) / this.#duration;
  }
  seekSeconds(seconds) {
    if (this.#duration === null || !Number.isFinite(seconds)) throw RangeError("Invalid clip time");
    this.#position = this.#anchor = Math.max(0, Math.min(seconds, this.#duration)) * this.#fps;
    if (this.playing) this.#start = this.#last;
  }

  get length() {
    return this.#length;
  }
  get frame() {
    if (this.#duration !== null && this.#position >= this.#duration * this.#fps)
      return this.maxFrame;
    return Math.floor(this.#position);
  }
  get playing() {
    return this.#start !== null;
  }
  get speed() {
    return this.#speed;
  }
  get fps() {
    return this.#fps;
  }

  play(nowMs) {
    if (this.playing || !this.maxFrame) return;
    if (this.#duration !== null && this.frame === this.maxFrame) this.seek(0);
    this.#start = this.#last = nowMs;
    this.#anchor = this.#position;
  }

  // Freeze the last displayed sample, preserving any sub-frame progress.
  pause() {
    this.#start = null;
  }

  seek(frame) {
    if (!Number.isSafeInteger(frame)) throw new RangeError("Expected an integer frame");
    if (this.#duration !== null) {
      if (frame < 0 || frame === this.maxFrame) return this.seekSeconds(this.#duration);
      if (frame > this.maxFrame) frame = 0;
    }
    this.#position = this.#anchor = this.#wrap(frame);
    if (this.playing) this.#start = this.#last;
  }

  setSpeed(speed, nowMs) {
    if (!Number.isFinite(speed)) throw new RangeError("Expected a finite speed");
    if (this.playing) {
      this.tick(nowMs);
      this.#anchor = this.#position;
      this.#start = this.#last;
    }
    this.#speed = speed;
  }

  tick(nowMs) {
    if (!this.playing || nowMs <= this.#last) return false;
    const previous = this.frame;
    this.#last = nowMs;
    // Compute from a fixed anchor so skipped draws and timer jitter never
    // accumulate into playback drift. Snap floating-point noise at boundaries.
    const rate = (this.#fps * this.#speed) / 1000;
    const position =
      this.#anchor + ((nowMs - this.#start) * this.clock.n * this.#speed) / (1000 * this.clock.d);
    const nearest = Math.round(position);
    const epsilon = 4 * Number.EPSILON * Math.max(1, Math.abs(nowMs * rate), Math.abs(position));
    if (!this.loop && this.#duration !== null && position >= this.#duration * this.#fps) {
      this.pause();
      this.seekSeconds(this.#duration);
      return true;
    }
    this.#position = this.#wrap(Math.abs(position - nearest) <= epsilon ? nearest : position);
    return this.frame !== previous;
  }

  #wrap(position) {
    const period = this.#duration === null ? this.#length : this.#duration * this.#fps;
    if (!period) return 0;
    const remainder = position % period;
    if (remainder === 0) return 0;
    return remainder < 0 ? remainder + period : remainder;
  }
}

// The same immutable key data drives timeline scrubbing and offline renders.
// Angles are unwrapped so a deliberate multi-turn orbit remains a full spin.
class CameraTrack {
  #keys = [];
  #lastFrame;
  turntable = true;
  linearZoom = false;
  static #channels = {
    yaw: [-1e6, 1e6],
    pitch: [-2, 1.1],
    zoom: [0.35, 4.5],
    panX: [-75, 75],
    panY: [-75, 75],
    roll: [-180, 180],
    aperture: [0, 12],
    focus: [10, 200],
  };

  constructor(lastFrame) {
    this.#lastFrame = lastFrame;
  }

  get keys() {
    return this.#keys;
  }

  at(frame) {
    return this.#keys.find((key) => key.frame === frame);
  }

  set(frame, camera, ease = "smooth") {
    if (!Number.isSafeInteger(frame) || frame < 0 || frame > this.#lastFrame)
      throw RangeError("Keyframe is outside this timeline.");
    if (!["smooth", "linear", "hold"].includes(ease) || typeof camera?.ortho !== "boolean")
      throw TypeError("Invalid camera or easing mode.");
    const key = { frame, ease, ortho: camera.ortho };
    for (const [field, [min, max]] of Object.entries(CameraTrack.#channels)) {
      const value = camera[field];
      if (!Number.isFinite(value) || value < min || value > max)
        throw RangeError(`Invalid camera value for ${field}.`);
      key[field] = value;
    }
    const index = this.#keys.findIndex((other) => other.frame >= frame);
    const replace = this.#keys[index]?.frame === frame;
    if (!replace && this.#keys.length >= 2048) throw RangeError("Use at most 2048 camera keys.");
    this.#keys.splice(index < 0 ? this.#keys.length : index, replace ? 1 : 0, Object.freeze(key));
  }

  remove(frame) {
    this.#keys = this.#keys.filter((key) => key.frame !== frame);
  }

  move(from, to) {
    const key = this.at(from);
    if (!key) throw RangeError("Choose a camera key to move.");
    if (from === to) return;
    if (!Number.isSafeInteger(to) || to < 0 || to > this.#lastFrame)
      throw RangeError("Keyframe is outside this timeline.");
    if (this.at(to)) throw RangeError("There is already a key at that frame.");
    this.remove(from);
    this.set(to, key, key.ease);
  }

  sample(frame) {
    const next = this.#keys.findIndex((key) => key.frame > frame);
    if (next === -1) return this.#keys.at(-1);
    if (!next) return this.#keys[0];
    const a = this.#keys[next - 1],
      b = this.#keys[next];
    if (a.frame === frame || a.ease === "hold") return a;
    const t = (frame - a.frame) / (b.frame - a.frame);
    const s = a.ease === "smooth" ? t * t * (3 - 2 * t) : t;
    const camera = { ortho: a.ortho };
    for (const name of Object.keys(CameraTrack.#channels)) {
      // Constant relative magnification produces a steady zoom.
      camera[name] =
        name === "zoom" && !this.linearZoom
          ? a.zoom * (b.zoom / a.zoom) ** s
          : a[name] + (b[name] - a[name]) * s;
    }
    return camera;
  }

  toJSON() {
    return {
      format: "ironshot.camera",
      version: 1,
      lastFrame: this.#lastFrame,
      turntable: this.turntable,
      ...(this.linearZoom ? { linearZoom: true } : {}),
      keys: this.#keys,
    };
  }

  static read(text, lastFrame) {
    return CameraTrack.fromObject(JSON.parse(text), lastFrame);
  }

  static fromObject(file, lastFrame) {
    if (
      file?.format !== "ironshot.camera" ||
      file.version !== 1 ||
      typeof file.turntable !== "boolean" ||
      !Array.isArray(file.keys) ||
      file.keys.length > 2048
    )
      throw TypeError("Choose an Ironshot camera JSON file.");
    if (file.lastFrame !== lastFrame)
      throw RangeError("Camera file requires a matching timeline length.");
    const track = new CameraTrack(lastFrame);
    track.turntable = file.turntable;
    track.linearZoom = file.linearZoom === true;
    for (const key of file.keys) {
      if (!key || !key.ease || track.at(key.frame))
        throw TypeError("Invalid or duplicate camera key.");
      track.set(key.frame, key, key.ease);
    }
    return track;
  }
}

// A viewer project has a small UTF-8 manifest and optional uncompressed
// model and HDR sections. Reading the header first bounds all allocations.
class ViewerProject {
  static #magic = "IRONSHOT";
  static #headerSize = 28;
  static #limits = [2 << 20, 128 << 20, 16 << 20];
  static #crcTable = Uint32Array.from({ length: 256 }, (_, n) => {
    for (let bit = 0; bit < 8; bit++) n = (n >>> 1) ^ (n & 1 ? 0xedb88320 : 0);
    return n;
  });

  // A preset may mix panel shapes and spreads. Preserve omitted fields
  // across native and portable saves instead of flattening those defaults.
  static panelSettings(light, { spread, light_shape }) {
    if (spread === undefined && light_shape === undefined) return {};
    if (!["strip", "focus", "catalog", "film-softbox"].includes(light))
      throw Error("Choose a native film studio to adjust light panels.");
    const settings = {};
    if (spread !== undefined) {
      if (!Number.isFinite(spread) || spread <= 0 || spread > 180)
        throw Error("Use a light spread above 0° and at most 180°.");
      settings.spread = spread;
    }
    if (light_shape !== undefined) {
      if (!["ellipse", "rectangle"].includes(light_shape))
        throw Error("Use ellipse or rectangle for the light shape.");
      settings.light_shape = light_shape;
    }
    return settings;
  }

  // Keep CPU film budgets intact for export. Only cap launches at the
  // device boundary, including for restored and background shots.
  static photonLimit = 1048576;
  static webPhotons(photons = 0) {
    return Math.min(photons, this.photonLimit);
  }

  // An omitted budget inherits native renderer settings. Explicit zero
  // disables the pass. The shader uses the squared radius in f32.
  static denoiseSettings(denoise) {
    if (denoise === undefined) return {};
    if (typeof denoise !== "boolean") throw Error("Use true or false for denoise.");
    return { denoise };
  }
  static causticSettings(caustics, causticRadius) {
    if (caustics === undefined && causticRadius === undefined) return {};
    if (!Number.isSafeInteger(caustics) || caustics < 0 || caustics > 10000000)
      throw Error("Invalid caustics photon count.");
    if (causticRadius !== undefined) {
      const squared = Math.fround(Math.fround(causticRadius) ** 2);
      if (
        !caustics ||
        !Number.isFinite(causticRadius) ||
        causticRadius <= 0 ||
        !Number.isFinite(squared) ||
        squared < 2 ** -126
      )
        throw Error("Use a positive caustic radius in scene units, or leave it blank.");
      return { caustics, causticRadius };
    }
    return { caustics };
  }

  static checksum(sections) {
    let crc = 0xffffffff;
    for (const bytes of sections)
      for (let i = 0; i < bytes.length; i++)
        crc = (crc >>> 8) ^ this.#crcTable[(crc ^ bytes[i]) & 255];
    return (crc ^ 0xffffffff) >>> 0;
  }

  static #checkSizes(sizes, version) {
    const factor = version >= 2 ? 2 : 1;
    for (let i = 0; i < this.#limits.length; i++) {
      if (sizes[i] > this.#limits[i] * factor)
        throw RangeError(
          ["Project settings exceed ", "Model exceeds ", "HDR exceeds "][i] +
            ((this.#limits[i] * factor) >> 20) +
            " MiB.",
        );
    }
    if (!sizes[0]) throw Error("Missing project settings.");
    if ((version === 3 && !sizes[3]) || sizes[3] > 64 << 20)
      throw Error("Expected 1 byte to 64 MiB of audio.");
    if ((version === 4 && !sizes[4]) || sizes[4] > 128 << 20)
      throw Error("Expected 1 byte to 128 MiB of plates.");
    if ((version === 5 && !sizes[5]) || sizes[5] > 64 << 20)
      throw Error("Expected 1 byte to 64 MiB of film resources.");
  }

  static pack(state, model, hdr) {
    return this.#write(1, state, model ? [model] : [], hdr ? [hdr] : []);
  }

  // Version 2 keeps a pool of assets, so duplicating a shot or changing
  // clips in one model does not duplicate the GLB or panorama in the file.
  static packSequence(source, sequence, edit, soundtrack) {
    const models = [],
      hdrs = [];
    const index = (list, bytes) => {
      if (!bytes?.length) return null;
      const id = list.indexOf(bytes);
      return id < 0 ? list.push(bytes) - 1 : id;
    };
    const reference = ({ state, model, hdr }) => ({
      state,
      model: index(models, model),
      hdr: index(hdrs, hdr),
    });
    const plates = [],
      names = [];
    const plateId = (file) => {
      const id = index(plates, file.bytes);
      names[id] = file.name;
      return id;
    };
    ShotSequence.checkAssets(sequence);
    const shots = (items) =>
      items.map(({ project, plate, ...shot }) => {
        if (!plate) return { ...shot, project: reference(project) };
        const { asset, settings } = plate;
        if (asset.composition)
          return { ...shot, plate: { composition: asset.composition, ...settings } };
        if (asset.solid) return { ...shot, plate: { solid: asset.solid, ...settings } };
        const id = asset.frames ? asset.frames.map(plateId) : plateId(asset);
        return { ...shot, plate: { asset: id, ...settings } };
      });
    // Version 6 shares the v5 section layout. Each film has its own names
    // pointing into one resource pool, just as its shots share the plate pool.
    const children = sequence.meta.compositions;
    const resources = [];
    const metadata = (meta) => {
      ShotSequence.shutter(meta);
      const film = { ...meta };
      if (film.resources) {
        film.resources = film.resources.map(({ name, bytes }) => {
          if (children) return { name, asset: index(resources, bytes) };
          resources.push(bytes);
          return { name, size: bytes.length };
        });
      }
      return film;
    };
    const film = metadata(sequence.meta);
    if (children) {
      film.compositions = Object.fromEntries(
        Object.entries(children).map(([id, child]) => [
          id,
          { ...child.clock.fields(), film: metadata(child.meta), shots: shots(child.items) },
        ]),
      );
    }
    const manifest = {
      source: reference(source),
      edit: {
        ...edit,
        fps: undefined,
        rate: undefined,
        ...sequence.clock.fields(),
        film,
      },
      shots: shots(sequence.items),
      models: models.map((asset) => asset.length),
      hdrs: hdrs.map((asset) => asset.length),
    };
    const wavs = [];
    if (soundtrack?.clips.length) {
      // Reuse a picture's movie for native JSON export. The waveform itself
      // stays portable even if the source is audio-only or the shot was cut.
      manifest.sound = soundtrack.pack(wavs, (movie) => {
        const id = movie?.type?.startsWith("video/") ? plates.indexOf(movie.bytes) : -1;
        return id < 0 ? null : id;
      });
    }
    if (plates.length)
      manifest.plates = plates.map((data, i) => ({ size: data.length, name: names[i] }));
    if (children) manifest.resources = resources.map((bytes) => bytes.length);
    return this.#write(
      children ? 6 : resources.length ? 5 : plates.length ? 4 : wavs.length ? 3 : 2,
      manifest,
      models,
      hdrs,
      wavs,
      plates,
      resources,
    );
  }

  static #write(version, state, models, hdrs, wavs = [], plates = [], resources = []) {
    const manifest = new TextEncoder().encode(JSON.stringify(state));
    const length = (assets) => assets.reduce((n, bytes) => n + bytes.length, 0);
    const sizes = [manifest.length, length(models), length(hdrs)];
    if (version >= 3) sizes.push(length(wavs));
    if (version >= 4) sizes.push(length(plates));
    if (version >= 5) sizes.push(length(resources));
    this.#checkSizes(sizes, version);
    const sections = [manifest, ...models, ...hdrs, ...wavs, ...plates, ...resources];
    const header = new Uint8Array(this.#headerSize + 4 * (sizes.length - 3));
    header.set(new TextEncoder().encode(this.#magic));
    const words = new DataView(header.buffer);
    words.setUint32(8, version, true);
    sizes.forEach((length, i) => words.setUint32((i >= 3 ? 16 : 12) + 4 * i, length, true));
    words.setUint32(24, this.checksum(sections), true);
    return new Blob([header, ...sections], { type: "application/octet-stream" });
  }

  static async unpack(file) {
    if (file.size < this.#headerSize) throw Error("Incomplete Ironshot project header.");
    const header = await file.slice(0, 40).arrayBuffer();
    if (new TextDecoder().decode(header.slice(0, 8)) !== this.#magic)
      throw Error("Choose a viewer project saved as .ironshot.");
    const words = new DataView(header);
    const version = words.getUint32(8, true);
    if (![1, 2, 3, 4, 5, 6].includes(version))
      throw Error(`Unsupported viewer project version ${version}.`);
    const sizes = this.#limits.map((_, i) => words.getUint32(12 + i * 4, true));
    const headerSize = this.#headerSize + 4 * Math.max(0, Math.min(version, 5) - 2);
    if (header.byteLength < headerSize) throw Error("Incomplete Ironshot project header.");
    if (version >= 3) sizes.push(words.getUint32(28, true));
    if (version >= 4) sizes.push(words.getUint32(32, true));
    if (version >= 5) sizes.push(words.getUint32(36, true));
    this.#checkSizes(sizes, version);
    if (file.size !== sizes.reduce((sum, n) => sum + n, headerSize))
      throw Error("The project is truncated or contains extra data.");
    const sections = [];
    let offset = headerSize;
    for (const size of sizes) {
      sections.push(new Uint8Array(await file.slice(offset, offset + size).arrayBuffer()));
      offset += size;
    }
    if (this.checksum(sections) !== words.getUint32(24, true))
      throw Error("The project checksum does not match. The file may be damaged.");
    const [manifest, model, hdr] = sections;
    let state;
    try {
      state = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(manifest));
    } catch {
      throw Error("Invalid project settings. Expected UTF-8 JSON.");
    }
    if (version >= 2) {
      if (version === 5) {
        const film = state.edit?.film;
        if (!Array.isArray(film?.resources) || film.resources.length > 256)
          throw Error("Missing or oversized film resource table.");
        let offset = 0;
        const data = sections[5];
        film.resources = film.resources.map((file) => {
          const { name, size } = file ?? {};
          if (!Number.isInteger(size) || size < 1 || size > data.length - offset)
            throw Error("Invalid film resource size.");
          const bytes = data.subarray(offset, offset + size);
          offset += size;
          return { name, bytes };
        });
        if (offset !== data.length) throw Error("Incomplete film resource table.");
        ShotSequence.checkResources(film.resources);
      }
      const plates = sizes[4] ? await PlateAsset.unpack(state.plates, sections[4]) : [];
      if (!sizes[4] && state.plates) throw Error("Missing project plate section.");
      const project = this.#sequence(state, model, hdr, plates, version === 6 ? sections[5] : null);
      if (sizes[3]) {
        project.soundtrack = Soundtrack.unpack(state.sound, sections[3], (id) => {
          if (!Number.isInteger(id) || !plates[id]?.video)
            throw Error("Invalid movie reference for project audio.");
          return plates[id];
        });
      } else if (state.sound) throw Error("Missing project WAV section.");
      return project;
    }
    this.#validate(state, model.length, hdr.length);
    return { state, model, hdr };
  }

  static #sequence(manifest, modelBytes, hdrBytes, plates, resourceBytes) {
    const { source, shots, edit } = manifest;
    if (!Array.isArray(shots) || !shots.length || shots.length > 32)
      throw Error("Expected a sequence of 1 to 32 shots.");
    const split = (bytes, sizes, limit, count = shots.length + 1) => {
      if (!Array.isArray(sizes) || sizes.length > count)
        throw Error("Invalid asset list.");
      let offset = 0;
      const assets = sizes.map((size) => {
        if (!Number.isInteger(size) || size < 1 || size > limit || offset + size > bytes.length)
          throw Error("Invalid sequence asset size.");
        const start = offset;
        offset += size;
        return bytes.subarray(start, offset);
      });
      if (offset !== bytes.length) throw Error("Incomplete sequence asset table.");
      return assets;
    };
    const models = split(modelBytes, manifest.models, this.#limits[1]);
    const hdrs = split(hdrBytes, manifest.hdrs, this.#limits[2]);
    const resolve = (assets, id) => {
      if (id === null) return new Uint8Array();
      if (!Number.isInteger(id) || id < 0 || id >= assets.length)
        throw Error("Missing sequence asset.");
      return assets[id];
    };
    const project = (ref) => {
      const model = resolve(models, ref.model),
        hdr = resolve(hdrs, ref.hdr);
      this.#validate(ref.state, model.length, hdr.length);
      return { state: ref.state, model, hdr };
    };
    const plateAsset = (settings, children) => {
      const { solid, asset, composition } = settings;
      if ([solid, asset, composition].filter((v) => v != null).length !== 1)
        throw Error("Expected one project plate reference.");
      if (composition != null) {
        if (typeof composition !== "string" || !children || !Object.hasOwn(children, composition))
          throw Error("Missing or nested composition reference.");
        return PlateAsset.composition(composition, children[composition]);
      }
      if (solid != null) return PlateAsset.solid(solid);
      if (Array.isArray(asset)) {
        if (asset.length > 256 || !asset.every(Number.isInteger))
          throw Error("Invalid sequence references.");
        return PlateAsset.series(
          asset.map((i) => plates[i]),
          FrameRate.read(settings, "plate_"),
        );
      }
      if (!Number.isInteger(asset)) throw Error("Invalid project plate reference.");
      return plates[asset];
    };
    const restore = (items, clock, film, child = false) => {
      if (!Array.isArray(items) || !items.length || items.length > 32)
        throw Error("Expected a sequence of 1 to 32 shots.");
      const clips = items.map((shot) => {
        if (!shot.plate) {
          if (child) throw Error("Child compositions support plate shots only.");
          return { ...shot, project: project(shot.project) };
        }
        if (shot.project) throw Error("Invalid project plate reference.");
        const asset = plateAsset(shot.plate, film?.compositions);
        return { ...shot, plate: new PlateClip(asset, shot.plate) };
      });
      return new ShotSequence(clips, FrameRate.read(clock, "", 24), film);
    };
    const film = edit?.film;
    if (resourceBytes) {
      const pool = split(resourceBytes, manifest.resources, 64 << 20, 256);
      const resolveResources = (meta) => {
        if (meta.resources == null) return;
        if (!Array.isArray(meta.resources) || meta.resources.length > 256)
          throw Error("Invalid film resource references.");
        meta.resources = meta.resources.map(({ name, asset }) => ({
          name,
          bytes: resolve(pool, asset),
        }));
      };
      const children = ShotSequence.compositionEntries(film?.compositions);
      resolveResources(film);
      film.compositions = Object.fromEntries(
        children.map(([id, child]) => {
          if (!child?.film || Object.hasOwn(child.film, "compositions"))
            throw Error("Only one level of compositions is supported.");
          if (child.sound || child.film.sound) throw Error("Child compositions must be silent.");
          resolveResources(child.film);
          return [id, restore(child.shots, child, child.film, true)];
        }),
      );
    } else if (film?.compositions !== undefined) {
      throw Error("Compositions need a version 6 viewer project.");
    }
    const sequence = restore(shots, edit ?? {}, film);
    if (
      !Number.isInteger(edit?.selected) ||
      edit.selected < 0 ||
      edit.selected >= shots.length ||
      !Number.isInteger(edit.frame) ||
      edit.frame < 0 ||
      edit.frame >= sequence.length ||
      ![".25", ".5", "1", "2"].includes(edit.speed) ||
      typeof edit.preview !== "boolean" ||
      typeof edit.open !== "boolean"
    )
      throw Error("Invalid sequence playhead or selection.");
    return { ...project(source), sequence, edit };
  }

  static #validate(state, modelSize, hdrSize) {
    const require = (ok, name) => {
      if (!ok) throw Error(`Invalid project setting for ${name}.`);
    };
    const integer = (v, max = Number.MAX_SAFE_INTEGER) =>
      Number.isSafeInteger(v) && v >= 0 && v <= max;
    const asset = (name, size) =>
      size
        ? typeof name === "string" &&
          name.length > 0 &&
          name.length <= 1024 &&
          !/[\\/\x00-\x1f]/.test(name)
        : name === null;
    require(["local", "bearing", "planetary", "celadon"].includes(state?.scene), "scene");
    require((state.scene === "local") === Boolean(modelSize) &&
      asset(state.model, modelSize), "model");
    require(asset(state.hdr, hdrSize), "HDR file");
    require(state.clip === null || integer(state.clip), "clip");
    for (const id of ["gltfScene", "gltfCamera"])
      require(state[id] == null || (state.scene === "local" && integer(state[id], 32767)), id);
    require(integer(state.frame), "frame");
    require(state.seconds === null ||
      (Number.isFinite(state.seconds) && state.seconds >= 0), "clip time");
    require(typeof state.loop === "boolean" &&
      [".25", ".5", "1", "2"].includes(state.speed), "playback");
    require(typeof state.draft === "boolean" && Array.isArray(state.otherTracks), "camera tracks");
    new CameraTrack(0).set(0, state.camera);
    const look = state.studio;
    require([
      "original",
      "softbox",
      "warm",
      "strips",
      "hdri",
      "strip",
      "focus",
      "catalog",
      "film-softbox",
    ].includes(look?.light) &&
      (look.light !== "hdri" || hdrSize), "lighting");
    ViewerProject.panelSettings(look.light, look);
    require(!Object.hasOwn(look, "guiding") || [0, 4096, 16384, 65536].includes(look.guiding), "guiding");
    ViewerProject.causticSettings(look.caustics, look.causticRadius);
    ViewerProject.denoiseSettings(look.denoise);
    require(typeof look.floor === "boolean" &&
      typeof look.finish === "string" &&
      integer(look.part, 0xffffffff) &&
      Array.isArray(look.parts) &&
      look.parts.length <= 65536, "materials");
    for (const pair of look.parts)
      require(Array.isArray(pair) &&
        pair.length === 2 &&
        integer(pair[0], 0xffffffff) &&
        typeof pair[1] === "string", "part finish");
    require(!look.part || look.parts.some(([id]) => id === look.part), "selected part");
    for (const [name, low, high, scale] of [
      ["angle", -180, 180, 1],
      ["strength", 0, 4, 20],
      ["ev", -3, 3, 10],
      ["bounces", 0, 12, 1],
    ]) {
      const value = look[name];
      require(Number.isFinite(value) &&
        value >= low &&
        value <= high &&
        Math.abs(value * scale - Math.round(value * scale)) < 1e-6, name);
    }
    for (const [name, options] of Object.entries({
      backend: ["cpu", "gpu"],
      quality: ["0", "32", "64", "128", "256", "512"],
      format: ["png", "webm", "gif"],
      resolution: ["0", "960", "1280", "1920", "2560", "3840"],
      frameStep: ["1", "2"],
      animationSamples: ["0", "4", "16", "32"],
      gifSize: ["320", "640", "960"],
      movieSize: ["320", "640", "1280", "1920"],
    }))
      require(options.includes(state.output?.[name]), name);
  }
}

// Submit at most one new sample per display refresh, after controls settle.
// Rendering owns GPU backpressure and returns the actual accumulated count.
class IdleTrace {
  samples = 0;
  #timer = 0;
  #raf = 0;

  cancel() {
    clearTimeout(this.#timer);
    cancelAnimationFrame(this.#raf);
    this.samples = 0;
  }

  start(limit, refine, report, failed, delay = 280) {
    this.cancel();
    if (!limit) return;
    const tick = () => {
      try {
        const samples = refine();
        if (samples !== this.samples) {
          this.samples = samples;
          report(samples, limit);
        }
        if (samples < limit) this.#raf = requestAnimationFrame(tick);
      } catch (error) {
        this.cancel();
        failed(error);
      }
    };
    this.#timer = setTimeout(() => {
      this.#raf = requestAnimationFrame(tick);
    }, delay);
  }
}

// Match viewport framing and respect the WebGPU accumulation buffer budget.
function outputSize(width, height, edge) {
  const scale = Math.min(edge / Math.max(width, height), Math.sqrt(8388608 / (width * height)));
  const w = Math.max(1, Math.round(width * scale));
  const h = Math.max(1, Math.round(height * scale));
  return [w, Math.min(h, Math.floor(8388608 / w))];
}

// Offline output samples fixed timeline indices, independent of RAF cadence.
// A step of two halves the output rate. Keep a trailing unpaired frame.
function animationPlan(timeline, step, movie = false) {
  const frames = Math.ceil(timeline.length / step);
  if (!Number.isInteger(step) || step < 1 || !Number.isInteger(frames) || frames < 1) {
    throw new RangeError("Unsupported animation frame step or speed");
  }
  const clock = timeline.clock.scaled(timeline.speed, step);
  const max = movie ? 240 : 50;
  if (clock.fps < 1 || clock.fps > max)
    throw RangeError(
      "Choose a speed and frame step giving 1–" + max + " fps for " + (movie ? "WebM." : "GIF."),
    );
  clock.checked(max);
  return { fps: clock.fps, clock, frames, step };
}
