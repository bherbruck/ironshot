// Browser plates are always local. A clip owns timing and placement,
// while its immutable asset may be shared by many shots and tracks.
class PlateAsset {
  static formats = new Map([
    ["png", "image/png"],
    ["jpg", "image/jpeg"],
    ["jpeg", "image/jpeg"],
    ["hdr", "image/vnd.radiance"],
    ["exr", "image/x-exr"],
    ["webm", "video/webm"],
    ["mp4", "video/mp4"],
    ["m4v", "video/mp4"],
    ["mov", "video/quicktime"],
  ]);

  static accepts(name) {
    return this.formats.has(name?.split(".").at(-1)?.toLowerCase());
  }

  static async open(name, bytes) {
    const asset = new PlateAsset(name, bytes);
    if (asset.linear) {
      const metadata = JSON.parse(wasm_bindgen.LinearPlate.inspect(asset.linear, bytes));
      Object.assign(asset, metadata, { duration: null });
      asset.planes = new Map();
      asset.defaultPass = metadata.groups[0] ?? metadata.channels[0];
      return asset;
    }
    if (!asset.video) asset.#inspectStill();
    const decoder = await asset.decoder();
    try {
      const { source } = decoder;
      const width = asset.video ? source.videoWidth : source.width;
      const height = asset.video ? source.videoHeight : source.height;
      this.#checkSize(width, height);
      if (asset.video && (!Number.isFinite(source.duration) || source.duration <= 0))
        throw Error("Use a seekable movie with a known duration.");
      asset.width = width;
      asset.height = height;
      asset.duration = asset.video ? source.duration : null;
    } finally {
      decoder.close();
    }
    return asset;
  }

  static #checkSize(width, height) {
    if (!width || !height || width > 8192 || height > 8192 || width * height > 33554432)
      throw Error("Plate dimensions exceed 8,192 per side or 32 megapixels.");
  }

  // Check the encoded dimensions before asking the browser to allocate a
  // bitmap. The decoder still validates the image and reports its orientation.
  #inspectStill() {
    const data = this.bytes;
    const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
    if (this.type === "image/png") {
      if (
        data.length >= 24 &&
        view.getUint32(0) === 0x89504e47 &&
        view.getUint32(4) === 0x0d0a1a0a &&
        view.getUint32(12) === 0x49484452
      )
        return PlateAsset.#checkSize(view.getUint32(16), view.getUint32(20));
    } else if (data[0] === 0xff && data[1] === 0xd8) {
      // JPEG segment sizes include the length field but exclude the marker.
      let p = 2;
      while (data[p] === 0xff) {
        while (data[p] === 0xff) p++;
        const marker = data[p++];
        if (marker === 0xda || marker === 0xd9 || p + 2 > data.length) break;
        const size = view.getUint16(p);
        if (size < 2 || p + size > data.length) break;
        if (marker >= 0xc0 && marker <= 0xcf && ![0xc4, 0xc8, 0xcc].includes(marker) && size >= 8)
          return PlateAsset.#checkSize(view.getUint16(p + 5), view.getUint16(p + 3));
        p += size;
      }
    }
    throw Error("Invalid or truncated image header in " + this.name + ".");
  }

  static color(text) {
    if (typeof text !== "string" || !/^#[0-9a-f]{6}(?:[0-9a-f]{2})?$/i.test(text))
      throw Error("Use #RRGGBB or #RRGGBBAA for a solid.");
    return [1, 3, 5, 7].map((i) => {
      const c = parseInt(text.slice(i, i + 2) || "ff", 16) / 255;
      if (i === 7) return c;
      return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
    });
  }

  get hex() {
    return (
      "#" +
      this.solid
        .slice(0, 3)
        .map((c) => {
          const encoded = c <= 0.0031308 ? 12.92 * c : 1.055 * c ** (1 / 2.4) - 0.055;
          return Math.round(255 * encoded)
            .toString(16)
            .padStart(2, "0");
        })
        .join("")
    );
  }

  static solid(color) {
    return new PlateAsset("Solid", new Uint8Array(), color);
  }

  static composition(id, sequence) {
    if (typeof id !== "string") throw Error("A composition needs an identifier.");
    ShotSequence.checkAssets({ items: [], meta: { compositions: { [id]: sequence } } });
    const [width, height] = sequence.meta.size;
    // The child owns all media. No file or movie decoder belongs to this reference.
    return Object.assign(Object.create(PlateAsset.prototype), {
      name: id,
      composition: id,
      sequence,
      bytes: new Uint8Array(),
      video: true,
      width,
      height,
      duration: sequence.clock.seconds(sequence.length),
    });
  }

  static series(files, clock) {
    const first = files[0];
    if (
      !(first instanceof PlateAsset) ||
      !files.length ||
      files.length > 256 ||
      files.some(
        (f) =>
          !(f instanceof PlateAsset) ||
          f.solid ||
          f.video ||
          f.width !== first.width ||
          f.height !== first.height ||
          f.linear !== first.linear,
      )
    )
      throw Error("Use up to 256 matching stills with the same dimensions and color format.");
    const asset = new PlateAsset(first.name, first.bytes);
    Object.assign(asset, {
      frames: files,
      video: true,
      width: first.width,
      height: first.height,
      duration: clock.seconds(files.length),
    });
    if (first.linear) {
      for (const field of ["groups", "channels"]) {
        asset[field] = first[field].filter((pass) => files.every((f) => f[field].includes(pass)));
      }
      asset.defaultPass = asset.groups[0] ?? asset.channels[0];
      if (asset.defaultPass == null) throw Error("Choose a sequence with a common EXR pass.");
    }
    return asset;
  }

  constructor(name, bytes, solid) {
    if (solid != null) {
      if (
        !Array.isArray(solid) ||
        solid.length !== 4 ||
        !solid.every((x) => Number.isFinite(x) && x >= 0 && x <= 1)
      )
        throw Error("Use four linear RGBA values in [0, 1] for a solid.");
      this.name = name;
      this.bytes = bytes;
      this.solid = solid;
      this.width = this.height = 1;
      this.video = false;
      return;
    }
    if (
      typeof name !== "string" ||
      name.length > 240 ||
      /[\\/#\x00-\x1f]/.test(name) ||
      !PlateAsset.accepts(name)
    )
      throw Error(
        "Choose a PNG, JPEG, HDR, EXR, WebM, MP4, M4V or MOV plate. Import image sequences through film JSON.",
      );
    if (!bytes?.length || bytes.length > 64 << 20) throw Error("Choose a plate up to 64 MiB.");
    this.name = name;
    this.bytes = bytes;
    const format = name.split(".").at(-1).toLowerCase();
    this.linear = format === "hdr" || format === "exr" ? format : null;
    this.type = PlateAsset.formats.get(format);
    this.video = this.type.startsWith("video/");
  }

  // Check each selected plane once before accepting an edit or replacing a
  // project. Keep only a lightweight decoder factory with the immutable asset.
  plane(pass) {
    if (!this.groups.includes(pass) && !this.channels.includes(pass))
      throw Error("No EXR pass or channel “" + pass + "” in " + this.name + ".");
    if (!this.planes.has(pass)) {
      const decode = () => new wasm_bindgen.LinearPlate(this.linear, this.bytes, pass);
      decode().free();
      this.planes.set(pass, decode);
    }
    return this.planes.get(pass);
  }

  async decoder() {
    const blob = new Blob([this.bytes], { type: this.type });
    if (!this.video) {
      try {
        const source = await createImageBitmap(blob);
        return { source, close: () => source.close() };
      } catch {
        throw Error("Cannot decode still plate " + this.name + ". Use a PNG or JPEG.");
      }
    }
    const source = document.createElement("video");
    source.muted = true;
    source.playsInline = true;
    source.preload = "auto";
    const url = URL.createObjectURL(blob);
    let cancel;
    const close = () => {
      cancel?.();
      source.removeAttribute("src");
      source.load();
      URL.revokeObjectURL(url);
    };
    const wait = (event, action) =>
      new Promise((resolve, reject) => {
        const clear = () => {
          cancel = null;
          clearTimeout(timer);
          source.removeEventListener(event, done);
          source.removeEventListener("error", fail);
        };
        const done = () => {
          clear();
          resolve();
        };
        const fail = () => {
          clear();
          reject(
            Error(
              "Cannot decode or seek " + this.name + ". Use a browser-supported SDR video codec.",
            ),
          );
        };
        const timer = setTimeout(fail, 12000);
        cancel = fail;
        source.addEventListener(event, done);
        source.addEventListener("error", fail);
        try {
          action();
        } catch {
          fail();
        }
      });
    try {
      await wait("loadeddata", () => {
        source.src = url;
      });
      const seek = async (time) => {
        if (time >= source.duration)
          throw Error(
            this.name +
              " ends at " +
              source.duration.toFixed(3) +
              " s. Trim the shot or lower its offset.",
          );
        // Containers can quantize a CFR presentation timestamp to the
        // nearest millisecond. Seek past the maximum accepted rounding.
        const inset = 0.00051;
        const target = Math.min(time + inset, (time + source.duration) / 2);
        if (Math.abs(source.currentTime - target) > 1e-6)
          await wait("seeked", () => {
            source.currentTime = target;
          });
      };
      return { source, seek, close };
    } catch (error) {
      close();
      throw error;
    }
  }

  static async unpack(manifest, bytes) {
    if (!Array.isArray(manifest) || !manifest.length || manifest.length > 256)
      throw Error("Invalid plate asset list.");
    let offset = 0;
    const assets = [];
    for (const { name, size } of manifest) {
      if (!Number.isSafeInteger(size) || size <= 0 || offset + size > bytes.length)
        throw Error("Invalid plate asset size.");
      assets.push(await PlateAsset.open(name, bytes.subarray(offset, offset + size)));
      offset += size;
    }
    if (offset !== bytes.length) throw Error("Incomplete plate asset table.");
    return assets;
  }
}

// A native plate_clock maps the displayed frame into a different source
// time base. Keep signed speeds exact, including holds and reverse trims.
class PlateClock {
  constructor(spec, length) {
    const { first, speed, rate } = spec;
    if (
      Object.keys(spec).some((k) => !["first", "speed", "rate", "pictures"].includes(k)) ||
      !Number.isInteger(first) ||
      first < 0 ||
      first > 0xffffffff ||
      !Array.isArray(speed) ||
      speed.length !== 2 ||
      !speed.every(Number.isSafeInteger) ||
      speed[1] < 1 ||
      speed[1] > 0xffffffff ||
      Math.abs(speed[0]) > 64 * speed[1]
    )
      throw Error(
        "plate_clock needs a nonnegative first frame, a signed speed pair and a rate pair.",
      );
    if (spec.pictures != null && typeof spec.pictures !== "boolean")
      throw Error("Use a boolean plate_clock.pictures flag.");
    if (spec.pictures && speed[0] !== speed[1])
      throw Error("Picture-index clocks require speed 1.");
    this.clock = FrameRate.read({ rate });
    this.first = BigInt(first);
    this.step = BigInt(speed[0]);
    this.divisor = BigInt(speed[1]);
    this.time(length - 1);
  }

  time(frame) {
    // A shutter tap need not be on a quarter frame. One billion units per
    // frame preserves integer clocks and editor rates exactly and resolves
    // sub-nanosecond steps at every supported playback rate above 1 fps.
    const position =
      1000000000n * this.first * this.divisor + BigInt(Math.round(frame * 1e9)) * this.step;
    if (position < 0n)
      throw Error("The reverse plate clock reaches before the start of the video.");
    return (position * BigInt(this.clock.d)) / (this.divisor * BigInt(this.clock.n));
  }

  static frameAt(ns, rate) {
    // Invert floor(index * period) <= ns, as in FrameRate::frame_at.
    return Number(((ns + 1n) * BigInt(rate.n) - 1n) / (1000000000n * BigInt(rate.d)));
  }

  sample(frame, rate, offset) {
    const ns = this.time(frame) + BigInt(Math.round(offset * 1e9));
    return rate.seconds(PlateClock.frameAt(ns, rate));
  }

  static #gcd(a, b) {
    while (b) [a, b] = [b, a % b];
    return a < 0n ? -a : a;
  }

  keyRate(rate) {
    const divisor = this.divisor * 4n;
    const step = this.step * BigInt(rate * 4);
    const scale = Number(divisor / PlateClock.#gcd(step, divisor));
    return new FrameRate(this.clock.n * scale, this.clock.d).checked();
  }

  // A movie clock can use a finer time base to represent a fractional
  // origin. A generator evaluates an authored frame number directly.
  retime({ first, last, rate }, length, original, movie = false) {
    const shift = BigInt(rate < 0 ? last : first) * this.step;
    if (!movie && shift % this.divisor !== 0n)
      throw Error("Trim the generator to a whole source frame before exporting.");
    if (this.step !== 0n && Math.abs(rate) * (length - 1) > last - first)
      throw Error("A scalar clock cannot encode a hold at the end of a slow trim.");
    const scale = this.divisor / PlateClock.#gcd(shift, this.divisor);
    const source = new FrameRate(this.clock.n * Number(scale), this.clock.d).checked();
    // Editor rates are signed multiples of a quarter frame.
    const n = this.step * BigInt(rate * 4) * scale;
    const d = this.divisor * 4n;
    const a = PlateClock.#gcd(n, d);
    const clock = {
      ...original,
      first: Number(this.first * scale + (shift * scale) / this.divisor),
      speed: [Number(n / a), Number(d / a)],
      rate: [source.n, source.d],
    };
    new PlateClock(clock, length);
    return clock;
  }
}

class PlateClip {
  #offsetNs;
  #durationNs;
  #rampFrames;
  #pictures;
  #movieOrigin;

  // Keep authored layer controls independent of the asset and of the
  // editor's timing fields. The native renderer validates individual effects,
  // generator kinds, curve ranges, group references and matte routing.
  static #layerFields(settings) {
    const object = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
    const name = (v) => typeof v === "string" && v.trim().length > 0;
    const typed = (v) => object(v) && name(v.type);
    const curve = (v) =>
      Number.isFinite(v) ||
      (Array.isArray(v) &&
        v.length > 0 &&
        v.every((k) => object(k) && Number.isSafeInteger(k.at) && Number.isFinite(k.value)));
    const checks = {
      generator: typed,
      pin: object,
      effects: (v) => Array.isArray(v) && v.every(typed),
      transform: (v) => object(v) && Object.values(v).every(curve),
      blend: name,
      fit_align: (v) => Array.isArray(v) && v.length === 2 && v.every(curve),
      parent: name,
      matte_source: name,
      matte_visible: (v) => typeof v === "boolean",
      track_matte: (v) =>
        object(v) &&
        name(v.clip) &&
        (v.mode === undefined || name(v.mode)) &&
        (v.invert === undefined || typeof v.invert === "boolean"),
    };
    const fields = {};
    for (const [key, check] of Object.entries(checks)) {
      const value = settings[key];
      if (value === undefined) continue;
      if (!check(value)) throw Error("Invalid plate " + key + ".");
      fields[key] = value;
    }
    return fields;
  }

  // Native pin tracks are embedded JSON. Validate the clock and table
  // before compiling the track geometry and loss policy in MotionMixer.
  static #checkPin(pin, length) {
    const pair = (v) =>
      Array.isArray(v) &&
      v.length === 2 &&
      v.every(Number.isSafeInteger) &&
      v[1] > 0 &&
      v[1] <= 1_000_000;
    const rate = (v) => pair(v) && v[0] >= v[1] && v[0] <= 240 * v[1];
    const frames = pin.track?.frames;
    if (
      "path" in pin ||
      "plate" in pin ||
      !Array.isArray(frames) ||
      frames.length < 1 ||
      frames.length > 100_000
    )
      throw Error("A pin requires an embedded track with 1 to 100,000 frames.");
    if (!rate(pin.project_rate)) throw Error("Expected pin.project_rate as a positive rate pair.");
    if ("pictures" in pin) {
      if (
        "rate" in pin ||
        "in" in pin ||
        !Array.isArray(pin.pictures) ||
        pin.pictures.length !== length ||
        !pin.pictures.every((n) => Number.isInteger(n) && n >= 0 && n <= 2147483646)
      )
        throw Error(
          "Use one pin picture per output frame, without an additional rate or in point.",
        );
    } else if (!rate(pin.rate) || ("in" in pin && !pair(pin.in))) {
      throw Error("Use a positive pin rate and an optional signed in point as exact pairs.");
    }
  }

  // Native placement uses local output time, independent of the layer's
  // media clock. Derive the visible pin window without modifying the full
  // track kept for undo, portable projects and later trim extensions.
  pinWindow({ first, last, rate }) {
    const { pin } = this.settings;
    if (!pin) return;
    if (rate !== 1)
      throw Error("Keep pinned shots at 1× speed. Trim the in and out frames instead.");
    if (pin.pictures) {
      if (!first && last + 1 === pin.pictures.length) return pin;
      return { ...pin, pictures: pin.pictures.slice(first, last + 1) };
    }
    if (!first) return pin;
    // in' = in + first * track_rate / project_rate. Reduce before
    // converting back so large fractional NTSC offsets remain exact.
    const [offset, divisor] = (pin.in ?? [0, 1]).map(BigInt);
    const [n, d] = pin.rate.map(BigInt);
    const [pn, pd] = pin.project_rate.map(BigInt);
    const num = offset * d * pn + BigInt(first) * n * pd * divisor;
    const den = divisor * d * pn;
    let a = num < 0n ? -num : num,
      b = den;
    while (b) [a, b] = [b, a % b];
    if (den / a > 1_000_000n || !Number.isSafeInteger(Number(num / a)))
      throw Error("This trim exceeds the precision of the pin clock. Choose another in frame.");
    return { ...pin, in: [Number(num / a), Number(den / a)] };
  }

  constructor(asset, settings) {
    if (!(asset instanceof PlateAsset)) throw Error("Missing plate asset.");
    const {
      length,
      grade = "clip",
      keys = [],
      plate_keys,
      plate_clock,
      plate_ramp,
      offset = 0,
      scale = 1,
      plate_exposure = 0,
      fit = asset.solid ? "stretch" : "contain",
      position = [0.5, 0.5],
    } = settings;
    if (!["contain", "cover", "stretch"].includes(fit))
      throw Error("Choose contain, cover or stretch for the plate.");
    if (
      !Number.isFinite(scale) ||
      scale <= 0 ||
      scale > 100 ||
      !Array.isArray(position) ||
      position.length !== 2 ||
      !position.every((v) => Number.isFinite(v) && Math.abs(v) <= 100)
    )
      throw Error("Choose finite plate coordinates and a positive scale up to 100×.");
    this.clock = FrameRate.read(settings);
    const declared = FrameRate.read(settings, "plate_", this.clock);
    // Native composition plates always sample the child's own cadence.
    this.plateClock = asset.sequence?.clock ?? declared;
    if (settings.composition != null && settings.composition !== asset.composition)
      throw Error("Composition reference does not match the child sequence.");
    if (
      plate_keys != null &&
      (!Array.isArray(plate_keys) || plate_keys.length < 2 || !Array.isArray(keys) || keys.length)
    )
      throw Error("Use either normalized keys or at least two plate_keys in seconds.");
    if (!Number.isFinite(offset) || offset < 0 || offset > 86400)
      throw Error("Use a plate offset from 0 to 86,400 seconds.");
    if (!["clip", "agx"].includes(grade)) throw Error("Unknown plate display transform.");
    if (!Number.isFinite(plate_exposure) || Math.abs(plate_exposure) > 32)
      throw Error("Use a plate exposure from −32 to +32 EV.");
    const pass = settings.exr_pass;
    if (
      pass != null &&
      (asset.linear !== "exr" || typeof pass !== "string" || !pass.length || pass.length > 255)
    )
      throw Error("Use a named EXR pass on an EXR plate.");
    if (asset.frames && asset.duration !== this.plateClock.seconds(asset.frames.length)) {
      if (plate_ramp != null)
        throw Error("A ramp requires an image sequence at the timeline rate.");
      asset = PlateAsset.series(asset.frames, this.plateClock);
    }
    this.asset = asset;
    this.settings = {
      ...PlateClip.#layerFields(settings),
      ...this.clock.fields(),
      length,
      grade,
      keys,
      offset,
      ...this.plateClock.fields("plate_"),
      scale,
      fit,
      position,
      plate_exposure,
    };
    if (this.settings.pin) PlateClip.#checkPin(this.settings.pin, length);
    if (this.settings.generator && (!asset.solid || asset.solid.some((v) => v !== 0)))
      throw Error("A generator cannot share a clip with a plate file or solid color.");
    if (settings.plate_rect != null) {
      const r = settings.plate_rect;
      if (
        !Array.isArray(r) ||
        r.length !== 4 ||
        !r.every(Number.isFinite) ||
        r[2] <= 0 ||
        r[3] <= 0
      )
        throw Error("Expected a finite plate rectangle with positive width and height.");
      this.settings.plate_rect = r;
    }
    if (settings.plate_canvas != null) {
      const size = settings.plate_canvas;
      if (
        !Array.isArray(size) ||
        size.length !== 2 ||
        !size.every((n) => Number.isInteger(n) && n > 0 && n <= 8192)
      )
        throw Error("Expected a two-dimensional plate canvas.");
      this.settings.plate_canvas = size;
    }
    if (asset.solid)
      this.plane = () => wasm_bindgen.LinearPlate.solid(Float32Array.from(asset.solid));
    if (asset.linear) {
      const selected = pass ?? asset.defaultPass;
      if (!asset.frames) this.plane = asset.plane(selected);
      else if (!asset.groups.includes(selected) && !asset.channels.includes(selected))
        throw Error("Choose a pass shared by every sequence frame.");
      else for (const image of asset.frames) image.plane(selected);
      if (selected) this.settings.exr_pass = selected;
    }
    if (plate_keys) this.settings.plate_keys = plate_keys;
    this.timeline = new FilmTimeline(
      { ...this.clock.fields(), length, grade, keys: plate_keys ?? keys, world: false, zUp: false },
      plate_keys != null,
    );
    if (plate_clock != null) {
      if (this.timeline.keys.length || ((this.settings.generator || asset.composition) && offset))
        throw Error("plate_clock replaces remap keys and source offsets.");
      this.settings.plate_clock = plate_clock;
    }
    if (!this.timeline.keys.length)
      this.sampler = new PlateClock(
        plate_clock ?? { first: 0, speed: [1, 1], rate: [this.clock.n, this.clock.d] },
        length,
      );
    this.#offsetNs = BigInt(Math.round(offset * 1e9));
    this.#durationNs = this.clock.ticks(length, 1e9, "floor");
    const movie = asset.video && !asset.frames && !asset.composition;
    if (plate_clock?.pictures) {
      if (!movie || offset || plate_ramp != null)
        throw Error("Picture-index clocks require a movie without offsets or ramps.");
      this.#pictures = MovieClock.presentation(asset);
      if (plate_clock.first + length > this.#pictures.length)
        throw Error("The clip exceeds the available movie pictures.");
    } else if (plate_ramp != null) {
      this.#rampFrames = this.#ramp(plate_ramp);
      this.settings.plate_ramp = plate_ramp;
    } else if (
      movie &&
      plate_clock &&
      this.sampler.clock.toString() === this.plateClock.toString()
    ) {
      // Unlike ordinal clocks, ordinary time seeks still work in containers
      // whose timing tables the browser can decode but we cannot inspect.
      try {
        this.#movieOrigin = MovieClock.start(asset);
      } catch {
        this.#movieOrigin = 0;
      }
    }
    if (asset.composition && plate_clock) this.validate({ first: 0, last: length - 1 });
  }

  #ramp(spec) {
    const { length, plate_clock, offset } = this.settings;
    if (!plate_clock) throw Error("plate_ramp requires plate_clock.");
    if (!this.asset.video || this.asset.composition)
      throw Error("Use a movie or image sequence for plate_ramp.");
    const [n, d] = plate_clock.speed;
    if (n !== 1 || d !== 1 || offset)
      throw Error("plate_ramp requires speed [1, 1] and no source offset.");
    const rate = this.clock;
    for (const source of [this.sampler.clock, this.plateClock])
      if (source.n !== rate.n || source.d !== rate.d)
        throw Error("A ramp requires matching timeline, plate and source clock rates.");
    if (typeof wasm_bindgen === "undefined" || typeof wasm_bindgen.ramp_clock !== "function")
      throw Error("This viewer needs the WebAssembly ramp clock to load plate_ramp.");
    const table = wasm_bindgen.ramp_clock(
      JSON.stringify(spec),
      rate.n,
      rate.d,
      plate_clock.first,
      length,
    );
    // The Rust clock checks the full authored curve, including portions
    // hidden by a trim. Its last boundary is for sound, never a picture.
    const count = this.asset.frames?.length ?? MovieClock.frames(this.asset, rate);
    if (table.length !== 2 * length + 3 || !Number.isSafeInteger(table[0]) || table[0] <= 0)
      throw Error("Invalid WebAssembly ramp clock.");
    if (table[0] > count)
      throw Error(
        "Ramp needs " + table[0] + " source pictures, but only " + count + " are available.",
      );
    const frames = new Uint32Array(length);
    for (let i = 0; i < length; i++) {
      const frame = table[1 + 2 * i];
      if (!Number.isInteger(frame) || frame < 0 || frame >= count)
        throw Error("Ramp picture outside the source.");
      frames[i] = frame;
    }
    return frames;
  }

  get maxFrame() {
    const { length, offset } = this.settings;
    if (this.timeline.keys.length || this.settings.plate_clock || this.settings.pin)
      return length - 1;
    if (!this.asset.video) return 71999;
    if (this.asset.composition) {
      // The child ends at its first excluded timestamp. Leave one additional
      // nanosecond for the native unclocked-plate rounding allowance.
      const end = this.plateClock.ticks(this.asset.sequence.length, 1e9, "floor");
      const last = BigInt(end) - this.#offsetNs - 2n;
      return Math.max(0, Math.min(71999, PlateClock.frameAt(last, this.clock)));
    }
    return Math.max(
      0,
      Math.min(71999, Math.ceil((this.asset.duration - offset) * this.clock.fps - 1e-6) - 1),
    );
  }

  #pictureIndex(frame) {
    const { length, plate_clock, plate_keys } = this.settings;
    if (this.#rampFrames) {
      // The clock already floored the exact integrated position. Rebuilding
      // an ordinal from continuous seconds can advance a picture too early.
      if (!(frame >= 0 && frame < length)) throw Error("Frame outside ramp window.");
      return this.#rampFrames[Math.floor(frame)];
    }
    // ShotSequence supplies the center position for a native plate_clock.
    // Its exact rational source time is independent of the shutter tap.
    if (plate_clock)
      return PlateClock.frameAt(this.sampler.time(frame) + this.#offsetNs, this.plateClock);

    frame = Math.max(0, frame);
    // Native unclocked plates tolerate one nanosecond of truncation. A
    // normalized key may name the exclusive end, while plate_keys name
    // arbitrary seconds in the source, even beyond the output duration.
    let ns = this.sampler
      ? this.sampler.time(frame)
      : BigInt(Math.round(this.timeline.phase(frame) * (plate_keys ? 1e9 : this.#durationNs)));
    ns += 1n;
    if (!plate_keys && (this.timeline.keys.length || frame < length)) {
      const end = BigInt(this.#durationNs - 2);
      if (ns > end) ns = end;
    }
    const index = PlateClock.frameAt(ns + this.#offsetNs, this.plateClock);
    if (
      Number.isInteger(frame) ||
      !Number.isFinite(this.asset.duration) ||
      this.plateClock.seconds(index) < this.asset.duration
    )
      return index;
    // A source may end between two timeline frames. Let the final tap
    // advance through faster pictures but never request a missing picture.
    // Keep integral samples strict so validation still catches bad trims.
    const count = this.asset.sequence?.length ?? this.asset.frames?.length;
    if (count) return count - 1;
    const end = BigInt(Math.floor(this.asset.duration * 1e9));
    return Math.max(0, PlateClock.frameAt(end - 1n, this.plateClock));
  }

  compositionFrame(frame) {
    return this.#pictureIndex(frame);
  }

  // The native edit stores source-relative times. A movie element seeks
  // on its container timeline, which can have a nonzero first video PTS.
  frameTime(frame, container = false) {
    if (!this.asset.video) return 0;
    const { plate_clock, offset } = this.settings;
    if (this.#pictures) {
      const pts = this.#pictures[plate_clock.first + Math.floor(frame)];
      if (pts === undefined) throw Error("Frame outside movie pictures.");
      return container ? Math.max(0, pts) : pts - this.#pictures[0];
    }
    if (this.#movieOrigin != null) {
      // Map once into source seconds. A 48 fps movie at half speed on a
      // 24 fps timeline must advance one picture at every output frame.
      const {
        first,
        speed: [n, d],
      } = plate_clock;
      const time = offset + this.sampler.clock.seconds(first + (frame * n) / d);
      return container ? Math.max(0, time + this.#movieOrigin) : time;
    }
    const time = this.plateClock.seconds(this.#pictureIndex(frame));
    return container && this.#rampFrames && !this.asset.frames
      ? Math.max(0, time + MovieClock.start(this.asset))
      : time;
  }

  validate(shot) {
    if (!this.asset.video) return;
    const { first, last } = shot;
    const outside = this.asset.composition
      ? (frame) => this.compositionFrame(frame) >= this.asset.sequence.length
      : (frame) => this.frameTime(frame) >= this.asset.duration;
    if (
      outside(first) ||
      outside(last) ||
      this.timeline.keys.some(([at]) => at >= first && at < last && outside(at))
    ) {
      if (this.asset.composition)
        throw Error("Clip exceeds composition “" + this.asset.composition + "”.");
      throw Error(
        this.asset.name +
          " ends at " +
          this.asset.duration.toFixed(3) +
          " s. Lower Out or the source offset.",
      );
    }
  }

  // A direct native import keeps its original key timing. For trimmed or
  // reversed clips compose the generator clock or bake movie times in seconds.
  film(entry, outputClock, reference) {
    const { shot, length } = entry;
    const { first, last, rate } = shot;
    const { fit, scale, position, offset, keys, plate_keys, plate_clock, plate_ramp } =
      this.settings;
    const spec = {
      ...PlateClip.#layerFields(this.settings),
      fit,
      scale,
      position,
      ...this.plateClock.fields("plate_"),
    };
    if (spec.pin) spec.pin = entry.pin ?? this.pinWindow(shot);
    // Portable viewer projects use an empty transparent solid as storage for
    // generated layers. Native JSON requires exactly one picture source.
    if (!spec.generator) {
      if (this.asset.composition) spec.composition = this.asset.composition;
      else if (this.asset.solid) spec.solid = this.asset.solid;
      else if (this.asset.frames)
        spec.plate_files = this.asset.frames.map((f) => reference(f.name, f.bytes));
      else spec.plate = reference(this.asset.name, this.asset.bytes);
    }
    if (this.settings.plate_exposure) spec.plate_exposure = this.settings.plate_exposure;
    if (this.settings.plate_rect) spec.plate_rect = this.settings.plate_rect;
    if (this.settings.plate_canvas) spec.plate_canvas = this.settings.plate_canvas;
    if (this.settings.exr_pass) spec.exr_pass = this.settings.exr_pass;
    if (this.#pictures) {
      if (rate !== 1) throw Error("Use speed 1 to export a picture-index movie clock.");
      return { ...spec, plate_clock: { ...plate_clock, first: plate_clock.first + first } };
    }
    if (plate_ramp) {
      // A trim slides the visible window without rebasing the authored curve.
      // Reversed or rescaled edits use the sampled plate_keys path below.
      if (rate === 1 && this.clock.n === outputClock.n && this.clock.d === outputClock.d)
        return {
          ...spec,
          plate_clock,
          plate_ramp: first
            ? { ...plate_ramp, offset: (plate_ramp.offset ?? 0) + first }
            : plate_ramp,
        };
    } else if (plate_clock && !offset && !first && rate === 1) return { ...spec, plate_clock };
    if (this.#movieOrigin != null && !offset && Math.abs(rate) * (length - 1) <= last - first) {
      spec.plate_clock = this.sampler.retime(shot, length, plate_clock, true);
      delete spec.plate_fps;
      spec.plate_rate = spec.plate_clock.rate;
      return spec;
    }
    if (spec.generator && this.sampler && (first || rate !== 1)) {
      spec.plate_clock = this.sampler.retime(shot, length, plate_clock);
      return spec;
    }
    if (
      !this.asset.video ||
      (!plate_clock &&
        rate === 1 &&
        this.clock.n === outputClock.n &&
        this.clock.d === outputClock.d &&
        (!this.timeline.keys.length || (!first && length === this.settings.length)))
    ) {
      if (offset || first)
        spec.offset = offset + (this.asset.video ? this.clock.seconds(first) : 0);
      if (keys.length && length === this.settings.length) spec.keys = keys;
      if (plate_keys && length === this.settings.length) spec.plate_keys = plate_keys;
      return spec;
    }
    // Express an unkeyed retime with a rational clock when the last frame
    // does not need clamping. This also handles long edits without baking.
    if (
      !plate_clock &&
      !offset &&
      !this.timeline.keys.length &&
      (Number.isInteger(rate) ||
        this.asset.frames ||
        this.asset.composition ||
        this.clock.toString() !== this.plateClock.toString()) &&
      Math.abs(rate) * (length - 1) <= last - first
    ) {
      const speed = Number.isInteger(rate) ? [rate, 1] : [Math.sign(rate), 1 / Math.abs(rate)];
      return {
        ...spec,
        plate_clock: { first: rate < 0 ? last : first, speed, rate: [this.clock.n, this.clock.d] },
      };
    }
    const times = Array.from({ length }, (_, i) =>
      this.frameTime(Math.max(first, Math.min(last, (rate < 0 ? last : first) + rate * i))),
    );
    let cadence = this.plateClock;
    if (this.#movieOrigin != null) {
      // A slow editor trim can hold the endpoint, which a constant speed
      // cannot encode. Preserve subframe positions on a finer key grid.
      cadence = this.sampler.keyRate(rate);
      delete spec.plate_fps;
      spec.plate_rate = [cadence.n, cadence.d];
    }
    const start = times.reduce((a, b) => Math.min(a, b));
    const result = [];
    for (let i = 0; i <= length; i++) {
      const t = times[Math.min(i, length - 1)] - start;
      // An interior point protects frame boundaries against duration rounding.
      const value = t + cadence.seconds(0.25);
      if (result.length >= 2) {
        const [x, a] = result.at(-2),
          [y, b] = result.at(-1);
        if (Math.abs((value - a) * (y - x) - (b - a) * (i - x)) < 1e-10) result.pop();
      }
      result.push([i, value]);
      if (result.length > 8192)
        throw Error("Split the plate before export. It exceeds 8,192 remap keys.");
    }
    return { ...spec, offset: start, plate_keys: result };
  }
}

// At most one seek operates on a decoder. A newer draw supersedes queued
// work, and two simultaneous views of one movie can hold distinct samples.
class PlatePool {
  #cache = new Map();
  #linear = new Map();
  #children = new Map();
  #pending = Promise.resolve();
  #pixels = 0;
  #epoch = 0;

  clear() {
    this.#epoch++;
    this.#prune(new Map());
    for (const plane of this.#linear.values()) plane.free();
    this.#linear.clear();
    for (const { decoder } of this.#cache.values()) decoder.close();
    this.#cache.clear();
    this.#pixels = 0;
  }

  prepare(plan, active) {
    const epoch = this.#epoch;
    const current = () => epoch === this.#epoch && active();
    const task = this.#pending.then(async () => {
      if (!current()) return;
      this.#checkExposure(plan);
      if (this.#children.size || plan.meta?.compositions) {
        await this.#resolveChildren(plan, current);
        if (!current()) return;
      }
      await this.#decode(plan, current);
      if (current()) return plan;
    });
    this.#pending = task.catch(() => {});
    return task;
  }

  // An unlocked shutter can cross a cut or need several pictures of the
  // same movie. Check the union before allocating any of its planes.
  #checkExposure(plan) {
    if (!plan.taps) return;
    const pictures = new Map();
    let bytes = 0;
    for (const {
      shot: { plate },
      frame,
    } of plan.layers) {
      if (!plate) continue;
      const { asset, settings } = plate;
      const key =
        asset.composition != null
          ? plate.compositionFrame(frame)
          : asset.frames
            ? Math.round(plate.frameTime(frame) * plate.plateClock.fps)
            : asset.video
              ? plate.frameTime(frame, true)
              : 0;
      const source = asset.frames?.[key] ?? asset;
      const sample = source.linear ? (settings.exr_pass ?? asset.defaultPass) : key;
      if (!pictures.has(source)) pictures.set(source, new Set());
      const seen = pictures.get(source);
      if (seen.has(sample)) continue;
      seen.add(sample);
      bytes += source.width * source.height * (source.linear || asset.composition != null ? 16 : 4);
      if (bytes > 128 << 20)
        throw Error(
          "Shutter pictures exceed 128 MiB. Reduce source dimensions or shutter samples.",
        );
    }
  }

  // A child clock can hold a picture across parent frames. A split screen
  // can also show several times from one child. Retain exactly the set of
  // (sequence, frame) pairs used by this draw, independent of track order.
  #prune(wanted) {
    for (const [sequence, { graphics, frames }] of this.#children) {
      const times = wanted.get(sequence);
      for (const [index, plane] of frames) {
        if (times?.has(index)) continue;
        plane.free();
        frames.delete(index);
      }
      if (!times) {
        graphics.free();
        this.#children.delete(sequence);
      }
    }
  }

  async #resolveChildren(plan, current) {
    const wanted = new Map();
    for (const layer of plan.layers) {
      const plate = layer.shot.plate;
      if (plate?.asset.composition == null) continue;
      const { sequence } = plate.asset;
      const frame = plate.compositionFrame(layer.frame);
      // A playback proxy must never stand in for the child's full exposure.
      const index =
        plan.preview && sequence.meta.shutter_samples > 1 && sequence.meta.shutter_deg > 0
          ? "preview:" + frame
          : frame;
      if (!wanted.has(sequence)) wanted.set(sequence, new Map());
      const times = wanted.get(sequence);
      if (!times.has(index)) times.set(index, { frame, layers: [] });
      times.get(index).layers.push(layer);
    }
    this.#prune(wanted);
    for (const [sequence, times] of wanted) {
      if (!this.#children.has(sequence))
        this.#children.set(sequence, { graphics: new FilmGraphics(sequence), frames: new Map() });
      const { graphics, frames } = this.#children.get(sequence);
      for (const [index, { frame, layers }] of times) {
        if (!frames.has(index)) {
          const child = FilmGraphics.plan(sequence, frame, plan.preview);
          this.#checkExposure(child);
          // Finish this canvas before the next seek can recycle its source
          // planes. Only the linear result has to survive the parent draw.
          await this.#decode(child, current);
          if (!current()) return;
          frames.set(index, graphics.picture(child));
        }
        for (const layer of layers) layer.media = frames.get(index);
      }
    }
  }

  async #decode(plan, current) {
    // Linear sources stay in float storage on the Wasm side. Release each
    // inactive pass before loading the next shot, even across hard cuts.
    const visible = new Set();
    for (const layer of plan.layers) {
      const plate = layer.shot.plate;
      if (!plate || plate.asset.composition != null) continue;
      const { asset } = plate;
      const time = plate.frameTime(layer.frame, true);
      const image = asset.frames ? asset.frames[Math.round(time * plate.plateClock.fps)] : asset;
      if (!image) throw Error("Frame outside the supplied image sequence.");
      layer.source = image;
      layer.time = time;
      layer.decode =
        plate.plane ??
        (image.linear ? image.plane(plate.settings.exr_pass ?? asset.defaultPass) : null);
      if (layer.decode) visible.add(layer.decode);
    }
    for (const [decode, plane] of this.#linear) {
      if (visible.has(decode)) continue;
      plane.free();
      this.#linear.delete(decode);
    }
    const pictures = new Map();
    for (const layer of plan.layers) {
      const plate = layer.shot.plate;
      if (!plate || plate.asset.composition != null) continue;
      if (!current()) return;
      if (layer.decode) {
        if (!this.#linear.has(layer.decode)) this.#linear.set(layer.decode, layer.decode());
        layer.media = this.#linear.get(layer.decode);
        continue;
      }
      const time = layer.source.video ? layer.time : 0;
      if (!pictures.has(layer.source)) pictures.set(layer.source, new Map());
      const samples = pictures.get(layer.source);
      if (!samples.has(time)) samples.set(time, await this.#frame(layer.source, time, current));
      layer.media = samples.get(time);
    }
  }

  async #frame(asset, time, current) {
    let ready = this.#cache.get(asset);
    if (ready) this.#cache.delete(asset);
    else {
      const area = asset.width * asset.height;
      while (this.#cache.size >= 4 || this.#pixels + area > 33554432) {
        const key = this.#cache.keys().next().value;
        this.#cache.get(key).decoder.close();
        this.#pixels -= key.width * key.height;
        this.#cache.delete(key);
      }
      const decoder = await asset.decoder();
      if (!current()) {
        decoder.close();
        return;
      }
      this.#pixels += area;
      ready = { decoder };
    }
    this.#cache.set(asset, ready);
    if (ready.time === time) return ready.pixels;
    if (asset.video) await ready.decoder.seek(time);
    if (!current()) return;
    const { width, height } = asset;
    const canvas = new OffscreenCanvas(width, height);
    const ctx = canvas.getContext("2d", { willReadFrequently: true });
    ctx.drawImage(ready.decoder.source, 0, 0, width, height);
    const data = ctx.getImageData(0, 0, width, height).data;
    canvas.width = canvas.height = 1;
    ready.time = time;
    ready.pixels = new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
    return ready.pixels;
  }
}
