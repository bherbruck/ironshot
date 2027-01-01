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

  constructor(name, bytes) {
    if (
      typeof name !== "string" ||
      name.length > 240 ||
      /[\\/#\x00-\x1f]/.test(name) ||
      !PlateAsset.accepts(name)
    )
      throw Error(
        "Choose a PNG, JPEG, HDR, EXR, WebM, MP4, M4V or MOV plate. Numbered images need the native renderer.",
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
        // Seek into the requested sample, away from rounded timestamp edges.
        const target = Math.min(time + 0.0001, (time + source.duration) / 2);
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
    if (!Array.isArray(manifest) || !manifest.length || manifest.length > 32)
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

class PlateClip {
  constructor(asset, settings) {
    if (!(asset instanceof PlateAsset)) throw Error("Missing plate asset.");
    const {
      fps,
      length,
      grade = "clip",
      keys = [],
      offset = 0,
      plate_fps = fps,
      scale = 1,
      plate_exposure = 0,
      fit = "contain",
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
    if (!Number.isInteger(plate_fps) || plate_fps < 1 || plate_fps > 240)
      throw Error("Use a whole plate rate from 1 to 240 fps.");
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
    this.asset = asset;
    this.settings = {
      fps,
      length,
      grade,
      keys,
      offset,
      plate_fps,
      scale,
      fit,
      position,
      plate_exposure,
    };
    if (asset.linear) {
      const selected = pass ?? asset.defaultPass;
      this.plane = asset.plane(selected);
      if (selected) this.settings.exr_pass = selected;
    }
    this.timeline = new FilmTimeline({ fps, length, grade, keys, world: false, zUp: false });
  }

  get maxFrame() {
    const { keys, length, fps, offset } = this.settings;
    if (keys.length) return length - 1;
    if (!this.asset.video) return 71999;
    return Math.max(0, Math.min(71999, Math.ceil((this.asset.duration - offset) * fps - 1e-6) - 1));
  }

  frameTime(frame) {
    if (!this.asset.video) return 0;
    const { fps, keys, offset, length, plate_fps } = this.settings;
    const duration = length / fps;
    const local = keys.length
      ? Math.min(duration - 2e-9, this.timeline.phase(frame) * duration)
      : frame / fps;
    return Math.floor((offset + local + 1e-9) * plate_fps) / plate_fps;
  }

  validate(shot) {
    if (!this.asset.video) return;
    const { first, last } = shot;
    const beyond =
      this.frameTime(last) >= this.asset.duration ||
      this.settings.keys.some(
        ([frame]) => frame >= first && frame < last && this.frameTime(frame) >= this.asset.duration,
      );
    if (beyond || this.frameTime(first) >= this.asset.duration)
      throw Error(
        this.asset.name +
          " ends at " +
          this.asset.duration.toFixed(3) +
          " s. Lower Out or the source offset.",
      );
  }

  // A direct native import keeps its original key timing. For trimmed or
  // reversed clips encode a new offset and normalized local output keys.
  film(entry, outputFps, reference) {
    const { shot, length } = entry;
    const { first, last, rate } = shot;
    const { fit, scale, position, plate_fps, offset, keys, fps } = this.settings;
    const spec = {
      plate: reference(this.asset.name, this.asset.bytes),
      fit,
      scale,
      position,
      plate_fps,
    };
    if (this.settings.plate_exposure) spec.plate_exposure = this.settings.plate_exposure;
    if (this.settings.exr_pass) spec.exr_pass = this.settings.exr_pass;
    if (
      !this.asset.video ||
      (rate === 1 &&
        fps === outputFps &&
        (!keys.length || (!first && length === this.settings.length)))
    ) {
      if (offset || first) spec.offset = offset + (this.asset.video ? first / fps : 0);
      if (keys.length && length === this.settings.length) spec.keys = keys;
      return spec;
    }
    const times = Array.from({ length }, (_, i) =>
      this.frameTime(Math.max(first, Math.min(last, (rate < 0 ? last : first) + rate * i))),
    );
    const start = times.reduce((a, b) => Math.min(a, b));
    const duration = length / outputFps;
    const result = [];
    for (let i = 0; i <= length; i++) {
      const t = times[Math.min(i, length - 1)] - start;
      if (t >= duration - 1e-9)
        throw Error(
          "Source span exceeds the output duration. Use a slower speed or save the viewer project.",
        );
      // An interior point protects frame boundaries against duration rounding.
      const value = (t + Math.min(0.25 / plate_fps, (duration - t) * 0.5)) / duration;
      if (result.length >= 2) {
        const [x, a] = result.at(-2),
          [y, b] = result.at(-1);
        if (Math.abs((value - a) * (y - x) - (b - a) * (i - x)) < 1e-10) result.pop();
      }
      result.push([i, value]);
      if (result.length > 8192)
        throw Error("Split the plate before export. It exceeds 8,192 remap keys.");
    }
    return { ...spec, offset: start, keys: result };
  }
}

// At most one seek operates on a decoder. A newer draw supersedes queued
// work, and two simultaneous views of one movie can hold distinct samples.
class PlatePool {
  #cache = new Map();
  #linear = new Map();
  #pending = Promise.resolve();
  #pixels = 0;

  clear() {
    for (const plane of this.#linear.values()) plane.free();
    this.#linear.clear();
    for (const { decoder } of this.#cache.values()) decoder.close();
    this.#cache.clear();
    this.#pixels = 0;
  }

  prepare(plan, current) {
    const task = this.#pending.then(async () => {
      if (!current()) return;
      // Linear sources stay in float storage on the Wasm side. Release each
      // inactive pass before loading the next shot, even across hard cuts.
      const visible = new Set(plan.layers.map((layer) => layer.shot.plate?.plane));
      for (const [decode, plane] of this.#linear) {
        if (visible.has(decode)) continue;
        plane.free();
        this.#linear.delete(decode);
      }
      for (const layer of plan.layers) {
        const plate = layer.shot.plate;
        if (!plate) continue;
        if (!current()) return;
        if (plate.plane) {
          if (!this.#linear.has(plate.plane)) this.#linear.set(plate.plane, plate.plane());
          layer.media = this.#linear.get(plate.plane);
          continue;
        }
        const { asset } = plate;
        layer.media = await this.#frame(asset, plate.frameTime(layer.frame), current);
      }
      if (current()) return plan;
    });
    this.#pending = task.catch(() => {});
    return task;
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
