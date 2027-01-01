// Lower supported Bloodshot v1 edits to the same film representation used
// by the native importer. Only the local file pool can resolve a media path.
class Bloodshot {
  static #fields(value, names, label) {
    if (!value || typeof value !== "object" || Array.isArray(value))
      throw Error("Expected a " + label + " object.");
    for (const key of Object.keys(value))
      if (!names.includes(key))
        throw Error(label + " field “" + key + "” requires the native renderer.");
  }

  static #id(value) {
    if (typeof value !== "string" || !/^[A-Za-z0-9_.-]{1,128}$/.test(value))
      throw Error(
        "Choose a short identifier using letters, numbers, periods, underscores or hyphens.",
      );
  }

  static fraction(value) {
    const [n, d = 1] =
      typeof value === "string" && /^[+-]?\d+(?:\/\d+)?$/.test(value)
        ? value.split("/").map(Number)
        : [value];
    if (!Number.isSafeInteger(n) || !Number.isInteger(d) || d < 1 || d > 0xffffffff)
      throw Error("Use an integer or fraction string with a positive denominator.");
    return [n, d];
  }

  static #media(value) {
    if (typeof value === "string") {
      if (/\.wav$/i.test(value)) return { input: value };
      if (!PlateAsset.accepts(value))
        throw Error(
          "Choose a PNG, JPEG, HDR, EXR, WebM, MP4, MOV, M4V or WAV. Other media require native rendering.",
        );
      return { plate: value };
    }
    if (["image_sequence", "exr_sequence"].includes(value?.type)) {
      this.#fields(
        value,
        ["type", "files", "pattern", "frame_origin", "count", "rate", "events"],
        "image sequence",
      );
      let { files, pattern, frame_origin = 0, count } = value;
      if (
        files == null &&
        typeof pattern === "string" &&
        pattern.length <= 1024 &&
        Number.isInteger(count) &&
        count >= 1 &&
        count <= 256 &&
        Number.isInteger(frame_origin) &&
        frame_origin >= -2147483648 &&
        frame_origin <= 2147483647
      ) {
        const match = /^([^#%]*)(?:(#+)|%0(\d+)d|%d)([^#%]*)$/.exec(pattern);
        const width = Number(match?.[2]?.length ?? match?.[3] ?? 1);
        if (!match || width < 1 || width > 12)
          throw Error("Use one sequence number, such as #### or %04d.");
        files = Array.from({ length: count }, (_, i) => {
          const n = frame_origin + i;
          return (
            match[1] +
            (n < 0 ? "-" : "") +
            String(Math.abs(n)).padStart(width - (n < 0 ? 1 : 0), "0") +
            match[4]
          );
        });
      } else if (pattern != null || count != null)
        throw Error("Choose files or a pattern with up to 256 frames.");
      const extension = value.type === "exr_sequence" ? /\.exr$/i : /\.(png|jpe?g)$/i;
      if (
        !Array.isArray(files) ||
        !files.length ||
        files.length > 256 ||
        files.some((f) => typeof f !== "string" || !extension.test(f))
      )
        throw Error("Use 1 to 256 EXR or PNG/JPEG sequence files of the declared type.");
      const rate = this.fraction(value.rate);
      FrameRate.read({ rate });
      return { plate_files: files, plate_rate: rate };
    }
    if (
      ["gradient", "path", "text"].includes(value?.type) ||
      (value?.type === "solid" && ("radius" in value || "alpha" in value))
    )
      return { generator: value };
    if (value?.type !== "solid")
      throw Error("Generator “" + (value?.type ?? "unknown") + "” requires the native renderer.");
    this.#fields(value, ["type", "color"], "solid");
    return { solid: PlateAsset.color(value.color ?? "#ffffff") };
  }

  static #canvas(size) {
    if (
      !Array.isArray(size) ||
      size.length !== 2 ||
      !size.every((n) => Number.isInteger(n) && n >= 16 && n <= 7680 && n % 2 === 0) ||
      size[0] * size[1] > 33554432
    )
      throw Error("Use even Bloodshot canvas dimensions from 16 to 7680, up to 32 megapixels.");
    return size[0] * size[1];
  }

  static async #sources(media, pool, child) {
    const sources = new Map(),
      luts = new Map(),
      compositions = new Map(),
      childPools = new Map(),
      names = new Map(),
      warnings = new Set();
    const sizes = new Map();
    let embedded = 0,
      pixels = 0;
    for (const [id, spec] of Object.entries(media)) {
      this.#id(id);
      if (typeof spec === "string" && /\.cube$/i.test(spec)) {
        luts.set(id, spec);
        continue;
      }
      try {
        if (spec?.type === "comp") {
          if (child) throw Error("Only one level of linked compositions is supported.");
          this.#fields(spec, ["type", "path"], "composition");
          if (typeof spec.path !== "string" || !spec.path.trim())
            throw Error("A linked composition needs a local project path.");
          if (compositions.size >= 4) throw Error("Choose at most four linked compositions.");
          const childPool = await pool.child(spec.path);
          const raw = await childPool.manifest();
          if (raw?.version !== 1)
            throw Error("A linked composition must be a Bloodshot v1 project.");
          pixels += this.#canvas(raw.size);
          if (pixels > 3840 * 2160)
            throw Error("Linked compositions exceed 8,294,400 canvas pixels in total.");
          // Files with the same basename in separate child folders must
          // resolve relative to the project that references each one.
          const linked = await this.read(raw, childPool, true);
          childPools.set(id, childPool);
          compositions.set(id, linked.film);
          sources.set(id, { composition: id, plate_rate: linked.film.rate });
          for (const [shot, name] of linked.names) names.set(shot, name);
          if (linked.warning) warnings.add(linked.warning);
          continue;
        }
        let value = spec;
        if (spec?.type === "text" && Object.hasOwn(spec, "text_path")) {
          const name = spec.text_path;
          if (
            typeof name !== "string" ||
            !Object.hasOwn(media, name) ||
            media[name]?.type !== "path"
          )
            throw Error("text_path must name a path in the media table.");
          const guide = media[name];
          if (!sizes.has(name))
            sizes.set(name, new TextEncoder().encode(JSON.stringify(guide)).length);
          embedded += sizes.get(name);
          if (embedded > 16 << 20) throw Error("Embedded text paths exceed 16 MiB.");
          // Store the guide geometry so the native film is self-contained.
          value = { ...spec, text_path: guide };
        }
        sources.set(id, this.#media(value));
      } catch (e) {
        throw Error("Media " + id + ". " + e.message);
      }
    }
    return { sources, luts, compositions, childPools, names, warnings };
  }

  static #compositionRange(shot, film, duration) {
    // The source offset and speed use parent frames. Both endpoints must
    // resolve to an available child frame, including reverse and holds.
    const mapping = new PlateClock(shot.plate_clock, duration);
    const count = Math.max(...film.tracks.map((row) => row.at(-1).end));
    const last = shot.plate_clock.speed[0] < 0 ? 0 : duration - 1;
    if (PlateClock.frameAt(mapping.time(last), FrameRate.read(film)) >= count)
      throw Error(
        "The source range exceeds composition " +
          shot.composition +
          " (" +
          count +
          " child frames).",
      );
  }

  static #ramp(c, asset, plate, clock) {
    if (c.ramp == null) return null;
    if (
      c.speed != null ||
      c.audio_offset_samples !== undefined ||
      (c.clock ?? "time") !== "time" ||
      c.video === false ||
      !(asset.plate_files || plate?.video)
    )
      throw Error("A ramp needs moving video, the time clock and no speed or audio offset.");
    const muted = c.audio === false && c.ramp.sound === undefined;
    const varispeed = c.audio === true && plate?.video && c.ramp.sound === "varispeed";
    if (!muted && !varispeed)
      throw Error("Use audio:false or audio:true with ramp.sound set to varispeed on a movie.");

    if (asset.plate_files && FrameRate.from(asset.plate_rate).toString() !== clock.toString())
      throw Error("A ramp needs an image sequence at the project rate.");
    if (typeof wasm_bindgen === "undefined" || typeof wasm_bindgen.ramp_clock !== "function")
      throw Error("This viewer needs the WebAssembly ramp clock to load speed ramps.");
    const count = asset.plate_files?.length ?? MovieClock.frames(plate, clock);
    // Rust integrates rational speeds once per frame. The first entry covers
    // the entire authored curve, even when the clip shows only a short trim.
    const mapping = wasm_bindgen.ramp_clock(
      JSON.stringify(c.ramp),
      clock.n,
      clock.d,
      c.in,
      c.duration,
    );
    if (mapping[0] > count)
      throw Error(
        "The ramp requires " + mapping[0] + " source frames, but only " + count + " are available.",
      );
    return mapping;
  }

  static async #soundSource({ pool, child, warnings }, c, asset, input, to) {
    const offset = c.audio_offset_samples !== undefined;
    if (!input || (c.audio === false && !offset)) return null;
    // WAVs have their own trim limits. Movies follow the picture duration
    // even when the embedded soundtrack ends earlier.
    if (asset.input && to > (await pool.wave(input)).seconds + 1e-9)
      throw Error("The requested range exceeds the WAV duration.");
    if (child) {
      if (c.audio !== false)
        warnings.add("Linked compositions use picture only. Add sound to the parent film.");
      return null;
    }
    if (asset.input) return input;
    const required = c.audio === true || c.video === false || offset;
    let wave;
    try {
      wave = await pool.wave(input);
    } catch (error) {
      const reason =
        "Embedded movie audio unavailable for " + input + ". " + (error.message ?? error);
      if (required) throw Error(reason + " Supply a separate WAV or disable audio.");
      warnings.add(reason);
      return null;
    }
    // A positive identification of a silent movie is routine. A decoding
    // failure above must remain visible even for an implicit soundtrack.
    if (!wave && required)
      throw Error("Embedded movie audio requested but " + input + " has no audio track.");
    return wave && c.audio !== false ? input : null;
  }

  static #blend(mode) {
    if (mode === "over") return "normal";
    if (
      ![
        "normal",
        "multiply",
        "screen",
        "overlay",
        "add",
        "difference",
        "soft_light",
        "darken",
        "lighten",
        "matte",
      ].includes(mode)
    )
      throw Error("Blend mode “" + mode + "” is unsupported.");
    return mode;
  }

  static #transform(value) {
    this.#fields(
      value,
      ["tx", "ty", "rotation", "scale_x", "scale_y", "anchor_x", "anchor_y", "opacity"],
      "transform",
    );
  }

  // Each group belongs to its nearest isolated ancestor, including itself.
  // Resolve ownership before checking forward matte references.
  static #groups(groups, size) {
    if (!groups || typeof groups !== "object" || (Array.isArray(groups) && groups.length))
      throw Error("Use a named groups object.");
    const ids = Object.keys(groups),
      owners = new Map();
    if (ids.length > 4096) throw Error("Use up to 4,096 groups.");
    for (const id of ids) {
      this.#id(id);
      const group = groups[id];
      this.#fields(group, ["parent", "transform", "isolate", "blend", "shutter"], "group " + id);
      if (![group.isolate, group.shutter].every((v) => v == null || typeof v === "boolean"))
        throw Error("Group " + id + " needs boolean isolate and shutter flags.");
      if (group.transform != null) this.#transform(group.transform);
      if (!group.isolate && (group.blend != null || group.transform?.opacity != null))
        throw Error("Group " + id + " needs isolate:true for opacity or blending.");
      if (group.isolate && size[0] * size[1] > 3840 * 2160)
        throw Error("An isolated group needs a canvas of at most 4K.");
      if (group.blend != null) this.#blend(group.blend);
    }
    for (const id of ids) {
      const seen = new Set();
      let owner;
      for (let next = id; next != null; next = groups[next].parent) {
        if (typeof next !== "string" || !Object.hasOwn(groups, next))
          throw Error("Unknown parent group " + next + ".");
        if (seen.has(next) || seen.size >= 64)
          throw Error("Group cycle or more than 64 ancestors at " + id + ".");
        seen.add(next);
        if (groups[next].isolate) {
          if (owner != null) throw Error("Nested isolation is unsupported.");
          owner = next;
        }
      }
      owners.set(id, owner);
    }
    return owners;
  }

  static #picture(shot, c, owners, luts) {
    if (c.parent != null) {
      if (!owners.has(c.parent)) throw Error("Unknown parent group " + c.parent + ".");
      shot.parent = c.parent;
    }
    if (c.blend != null) shot.blend = this.#blend(c.blend);
    if (c.transform != null) {
      this.#transform(c.transform);
      shot.transform = c.transform;
    }
    if (c.fit_align != null) {
      if (
        !Array.isArray(c.fit_align) ||
        c.fit_align.length !== 2 ||
        shot.fit === "stretch" ||
        (shot.fit !== "cover" && c.fit_align.some(Array.isArray))
      )
        throw Error(
          "Use two fit_align axes with contain or cover. Animated alignment requires cover.",
        );
      shot.fit_align = c.fit_align;
    }
    if (c.effects !== undefined) {
      if (
        !Array.isArray(c.effects) ||
        c.effects.length > 16 ||
        !c.effects.every((fx) => typeof fx?.type === "string")
      )
        throw Error("Use an effects array of up to 16 typed effects.");
      for (const fx of c.effects)
        if (fx.type === "lut" && !luts.has(fx.src))
          throw Error("LUT " + fx.src + " must name a .cube file in media.");
      if (c.effects.length) shot.effects = c.effects;
    }
    if (c.matte_visible !== undefined && typeof c.matte_visible !== "boolean")
      throw Error("Use a boolean matte_visible value.");
    if (c.matte != null) {
      this.#fields(c.matte, ["clip", "mode", "invert"], "matte");
      const { clip, mode = "alpha", invert = false } = c.matte;
      this.#id(clip);
      if (!["alpha", "luma"].includes(mode) || typeof invert !== "boolean")
        throw Error("Use alpha or luma for matte mode and a boolean invert flag.");
      shot.track_matte = { clip, mode, invert };
    }
  }

  static #pinRatio(raw, trackingRate = false) {
    if (
      !Number.isSafeInteger(raw) &&
      (typeof raw !== "string" || !/^[+-]?\d{1,16}(?:\/\d{1,9})?$/.test(raw))
    )
      throw Error("Use an integer or fraction string for the tracking clock.");
    const [n, d = 1n] = String(raw).split("/").map(BigInt);
    if (!d) throw Error("A pin denominator must be positive.");
    let a = n < 0n ? -n : n,
      b = d;
    while (b) [a, b] = [b, a % b];
    if (d / a > 1_000_000n) throw Error("A pin denominator cannot exceed 1,000,000.");
    if (!Number.isSafeInteger(Number(n / a)))
      throw Error("Tracking offset exceeds integer precision.");
    if (trackingRate && (n < d || n > 240n * d))
      throw Error("Choose a tracking rate from 1 to 240 fps.");
    return [Number(n / a), Number(d / a)];
  }

  static #movieClock(entry, clock) {
    if (!entry.plate?.video) throw Error(entry.clip.id + " must be an enabled movie clip.");
    if (!entry.pick) {
      const { plate_clock } = entry.shot;
      if (plate_clock.pictures) entry.pick = (delta) => plate_clock.first + delta;
      else if (entry.ramp) entry.pick = (delta) => entry.ramp[1 + 2 * delta];
      else {
        const sampler = new PlateClock(plate_clock, entry.clip.duration);
        const select = BloodshotEvents.movie(entry.plate, clock);
        entry.pick = (delta) => select(Number(sampler.time(delta)) / 1e9);
      }
    }
    return entry.pick;
  }

  // Resolve the plate only after all clips have been checked. A selector
  // may span several edits or refer to a track above the pinned layer.
  static #pinPictures(target, clips, clock, track) {
    const { clip, shot, plate } = target;
    const { plate: selector, clone } = clip.pin;
    let parts;
    if (typeof selector === "string") {
      this.#id(selector);
      if (!clips.has(selector)) throw Error("Unknown movie plate " + selector + ".");
      parts = [clips.get(selector)];
    } else {
      this.#fields(selector, ["track", "src"], "pin.plate");
      this.#id(selector.src);
      if (!Number.isInteger(selector.track) || selector.track < 0 || selector.track > 65535)
        throw Error("Use an integer pin.plate.track from 0 to 65535.");
      parts = [...clips.values()].filter(
        ({ clip: c }) => c.track === selector.track && c.src === selector.src,
      );
    }
    let donor;
    if (clone !== undefined) {
      this.#fields(clone, ["offset", "smooth"], "pin.clone");
      const { offset, smooth = 0 } = clone;
      const [w, h] = shot.plate_canvas;
      if (
        clip.pin.surface !== undefined ||
        track.model === "surface" ||
        track.width !== w ||
        track.height !== h ||
        plate?.width !== w ||
        plate?.height !== h ||
        clip.rect?.some((x, i) => x !== [0, 0, w, h][i])
      )
        throw Error("A clone requires a full-frame movie and planar track matching the canvas.");
      if (
        !Array.isArray(offset) ||
        offset.length !== 2 ||
        !offset.every((n, i) => Number.isFinite(n) && Math.abs(n) < shot.plate_canvas[i]) ||
        !Number.isFinite(smooth) ||
        smooth < 0 ||
        smooth > 12
      )
        throw Error("Choose a clone offset overlapping the canvas and smoothing from 0 to 12.");
      donor = this.#movieClock(target, clock);
    }
    const pictures = [];
    for (const part of parts) {
      const lo = Math.max(shot.start, part.shot.start);
      const hi = Math.min(shot.end, part.shot.end);
      if (lo >= hi) continue;
      if (lo !== shot.start + pictures.length)
        throw Error(
          "Expected exactly one movie plate at frame " + (shot.start + pictures.length) + ".",
        );
      const pick = this.#movieClock(part, clock);
      for (let frame = lo; frame < hi; frame++) {
        const ordinal = pick(frame - part.shot.start);
        if (donor && (plate !== part.plate || ordinal !== donor(frame - shot.start)))
          throw Error("A clone must show the same movie pictures as its plate.");
        pictures.push(ordinal);
      }
    }
    if (pictures.length !== clip.duration)
      throw Error("Movie plate does not cover frame " + (shot.start + pictures.length) + ".");
    return pictures;
  }

  static async #pin(entry, clips, clock, pool) {
    const { clip, shot } = entry;
    this.#fields(
      clip.pin,
      [
        "path",
        "rate",
        "in",
        "plate",
        "loss",
        "min_confidence",
        "after_effects",
        "picture_blur",
        "surface",
        "clone",
        "cloth",
        "material",
      ],
      "pin",
    );
    const { path, plate, rate, in: offset = 0, ...options } = clip.pin;
    if (Object.values(clip.pin).includes(null)) throw Error("A pin field cannot be null.");
    if (clock.d > 1_000_000)
      throw Error("Use a project rate denominator up to 1,000,000 for pins.");
    const { loss = "hold", min_confidence = 0, picture_blur, after_effects = 0 } = options;
    if (
      !["hold", "hide", "error"].includes(loss) ||
      !Number.isFinite(min_confidence) ||
      min_confidence < 0 ||
      min_confidence > 1
    )
      throw Error("Choose hold, hide or error for loss and a confidence from 0 to 1.");
    const n = shot.effects?.length ?? 0;
    if (n >= 16 || !Number.isInteger(after_effects) || after_effects < 0 || after_effects > n)
      throw Error(
        "A pin requires at most 15 effects and an after_effects index from zero to the effect count.",
      );
    if (plate !== undefined) {
      if (rate !== undefined || Object.hasOwn(clip.pin, "in"))
        throw Error("Choose either a movie plate or a tracking rate with an optional in point.");
      if (
        picture_blur !== undefined &&
        (!Number.isFinite(picture_blur) || picture_blur < 0 || picture_blur > 1)
      )
        throw Error("Use a picture_blur value from 0 to 1.");
    } else if (rate === undefined || picture_blur !== undefined || options.clone !== undefined)
      throw Error(
        "Give a tracking rate or bind a movie plate. Clone and picture_blur require a plate.",
      );
    const track = await pool.track(path);
    if (
      track?.version !== 1 ||
      !Array.isArray(track.frames) ||
      track.frames.length < 1 ||
      track.frames.length > 100000 ||
      !Number.isInteger(track.from) ||
      track.from < 0 ||
      track.from > 2147483646 ||
      track.to !== track.from + track.frames.length ||
      !["homography", "translation", "similarity", "affine", "surface"].includes(track.model) ||
      track.frames.some((row, i) => row?.frame !== track.from + i)
    )
      throw Error("Invalid motion track or nonconsecutive frames in " + path + ".");
    if (
      track.model === "surface" &&
      (options.surface !== undefined ||
        options.clone !== undefined ||
        track.width !== shot.plate_canvas[0] ||
        track.height !== shot.plate_canvas[1])
    )
      throw Error("A mesh track must match the canvas and already defines its surface.");
    const spec = { ...options, track, project_rate: [clock.n, clock.d] };
    if (plate !== undefined) spec.pictures = this.#pinPictures(entry, clips, clock, track);
    else {
      spec.rate = this.#pinRatio(rate, true);
      spec.in = this.#pinRatio(offset);
    }
    return spec;
  }

  static #layers(tracks, names, ids, owners) {
    const shots = [...tracks.values()].flat();
    if (shots.length > 32) throw Error("Use up to 32 picture shots on 32 tracks.");
    const byId = new Map(shots.map((s) => [names.get(s), s]));
    const scope = (shot) => owners.get(shot.parent);
    for (const shot of shots) {
      if (!shot.track_matte) continue;
      const id = shot.track_matte.clip;
      const source = byId.get(id);
      if (!source) throw Error("Unknown picture matte source " + id + ".");
      if (source.track_matte) throw Error("A matte source cannot itself be masked.");
      if (scope(source) !== scope(shot))
        throw Error("Matte " + id + " crosses an isolation boundary.");
      source.matte_source = id;
      source.matte_visible = ids.get(id).matte_visible ?? false;
    }
    if (!owners.size) return;
    // Only a new layer entering the stack can split a visible run.
    for (const { start } of shots) {
      let previous;
      const seen = new Set();
      for (const shot of shots) {
        if (start < shot.start || start >= shot.end || (shot.matte_source && !shot.matte_visible))
          continue;
        const owner = scope(shot);
        if (owner != null && owner !== previous) {
          if (seen.has(owner))
            throw Error("Another layer interrupts isolated group " + owner + ".");
          seen.add(owner);
        }
        previous = owner;
      }
    }
  }

  static #markers(values, clips) {
    if (!values || typeof values !== "object" || Array.isArray(values))
      throw Error("Expected named markers.");
    return Object.fromEntries(
      Object.entries(values).map(([name, value]) => {
        this.#id(name);
        let frame = value;
        if (typeof value === "object") {
          this.#fields(value, ["clip", "edge", "offset"], "marker");
          const { clip, edge = "start", offset = 0 } = value;
          const anchor = clips.get(clip);
          if (!anchor || !["start", "end"].includes(edge) || !Number.isSafeInteger(offset))
            throw Error("Invalid anchor for marker " + name + ".");
          frame = anchor.at + (edge === "end" ? anchor.duration : 0) + offset;
        }
        if (!Number.isInteger(frame) || frame < 0 || frame > 0xffffffff)
          throw Error("Invalid frame for marker " + name + ".");
        return [name, frame];
      }),
    );
  }

  static async read(input, pool, child = false) {
    this.#fields(
      input,
      [
        "version",
        "size",
        "rate",
        "media",
        "clips",
        "markers",
        "groups",
        "events",
        "shutter_samples",
        "shutter_deg",
      ],
      "Bloodshot project",
    );
    if (input.version !== 1) throw Error("Expected a Bloodshot version 1 project.");
    const { size, media, clips, groups = {}, markers = {} } = input;
    this.#canvas(size);
    const owners = this.#groups(groups, size);
    const shutter = ShotSequence.shutter(input);
    if (!media || typeof media !== "object" || Array.isArray(media))
      throw Error("Expected a named media table.");
    if (Object.keys(media).length > 256)
      throw Error("Use up to 256 media entries in a browser edit.");
    const events = BloodshotEvents.fromProject(input);
    if (markers && Object.keys(markers).length > 1024)
      throw Error("Use up to 1,024 markers in a browser edit.");
    if (!Array.isArray(clips) || !clips.length || clips.length > 64)
      throw Error("Choose a Bloodshot edit with 1 to 64 clips.");
    const clock = FrameRate.read({ rate: this.fraction(input.rate) });
    const rate = [clock.n, clock.d];
    const { sources, luts, compositions, childPools, names, warnings } = await this.#sources(
      media,
      pool,
      child,
    );
    const mix = { pool, child, warnings };
    const checked = new Set();
    const pictures = new Map();
    const ids = new Map(),
      tracks = new Map(),
      sound = new Map();
    let previous,
      length = 0,
      pictureEnd = 0;
    const append = (rows, track, shot) => {
      if (!rows.has(track)) rows.set(track, []);
      rows.get(track).push(shot);
    };
    for (const c of [...clips].sort((a, b) => a?.track - b?.track || a?.at - b?.at)) {
      try {
        this.#fields(
          c,
          [
            "id",
            "src",
            "at",
            "in",
            "duration",
            "track",
            "speed",
            "ramp",
            "pin",
            "clock",
            "audio",
            "video",
            "fade_in",
            "fade_out",
            "gain_db",
            "audio_offset_samples",
            "opacity",
            "fit",
            "rect",
            "blend",
            "effects",
            "parent",
            "matte",
            "matte_visible",
            "transform",
            "fit_align",
            "curve_handles",
          ],
          "clip",
        );
        const {
          id,
          src,
          at: start,
          in: first,
          duration,
          track,
          fade_in = 0,
          fade_out = 0,
          opacity = 1,
          fit = "contain",
          gain_db = 0,
          audio_offset_samples,
        } = c;
        this.#id(id);
        if (ids.has(id)) throw Error("Duplicate clip ID.");
        ids.set(id, c);
        const asset = sources.get(src);
        if (!asset) throw Error("Unknown media " + src + ".");
        const end = start + duration;
        if (
          ![start, duration, track, first, fade_in, fade_out].every(
            (v) => Number.isInteger(v) && v >= 0 && v <= 0xffffffff,
          ) ||
          track > 65535 ||
          duration < 1 ||
          end > 72000 ||
          fade_in + fade_out > duration
        )
          throw Error(
            "Use nonnegative frame numbers, a positive duration, fades within the clip and a sequence up to 72,000 frames.",
          );
        if (previous?.track === track && start < previous.end)
          throw Error(
            "Overlapping clips on track " + track + ". Put overlapping clips on separate tracks.",
          );
        previous = { track, end };
        length = Math.max(length, end);
        const [n, d] = this.fraction(c.speed ?? 1);
        if (Math.abs(n) > 64 * d) throw Error("Use a speed between −64 and 64.");
        if (![c.audio, c.video].every((v) => v == null || typeof v === "boolean"))
          throw Error("Use boolean audio and video flags.");
        const byPicture = c.clock === "pictures";
        if (byPicture && asset.composition)
          throw Error("Use the parent time clock for a linked composition.");
        if (c.clock != null && c.clock !== "time" && !byPicture)
          throw Error("Use the time or pictures clock.");
        if (
          c.curve_handles != null &&
          (!Array.isArray(c.curve_handles) ||
            c.curve_handles.length !== 2 ||
            !c.curve_handles.every((x) => Number.isInteger(x) && x >= 0 && x <= 1e6))
        )
          throw Error("Invalid curve_handles.");
        Soundtrack.validateGain(gain_db);
        if (!Number.isFinite(opacity) || opacity < 0 || opacity > 1)
          throw Error("Use opacity from 0 to 1.");
        const plate = asset.plate ? await pool.plate(asset.plate) : null;
        if (byPicture && (n !== d || !(asset.plate_files || plate?.video)))
          throw Error("Picture-index clocks require a movie or sequence at speed 1.");
        const video = !asset.input && c.video !== false;
        const input = asset.input ?? (plate?.video ? asset.plate : null);
        const offset = audio_offset_samples !== undefined;
        if (
          offset &&
          (!Number.isInteger(audio_offset_samples) || Math.abs(audio_offset_samples) > 480000)
        )
          throw Error("Use a whole audio_offset_samples value from −480000 to 480000.");
        if (offset && (!input || n !== d))
          throw Error("audio_offset_samples requires an audio stream at speed 1.");
        const ramp = this.#ramp(c, asset, plate, clock);
        const common = { start, end, fade_in, fade_out };
        const from = clock.seconds(first),
          to = clock.seconds(first + (duration * n) / d);
        if (!video) {
          if (!input || c.audio === false) throw Error("The clip has no enabled streams.");
          if (n <= 0) throw Error("Audio clips require a positive speed.");
          if (
            c.pin !== undefined ||
            c.parent != null ||
            c.matte != null ||
            c.effects?.length ||
            c.transform != null ||
            c.blend != null ||
            c.fit_align != null
          )
            throw Error("Picture controls require video.");
        }
        if (n <= 0 && c.audio !== false) throw Error("Reverse or freeze requires audio:false.");
        if (plate?.video && byPicture) {
          if (first + duration > MovieClock.presentation(plate).length)
            throw Error("The clip exceeds the available movie pictures.");
        } else if (plate?.video && !ramp) {
          const last = clock.seconds(first + ((duration - 1) * n) / d);
          if (
            Math.min(from, last) < 0 ||
            Math.max(from, last) >= plate.duration ||
            (n > 0 && (!video || n !== d) && to > plate.duration + 1e-6)
          )
            throw Error(
              "The source range exceeds " +
                plate.name +
                " at this speed. Adjust in, speed or duration.",
            );
        }
        const audio = await this.#soundSource(mix, c, asset, input, to);
        if (audio) {
          if (!sound.has(track) && sound.size >= 8) throw Error("Use up to eight sound tracks.");
          // Picture ordinals select video only. Audio keeps the project
          // clock and a separate sample offset even for a VFR movie.
          const keys = ramp
            ? Array.from({ length: duration + 1 }, (_, i) => [i, ramp[2 + 2 * i]])
            : [
                [0, from],
                [duration, to],
              ];
          append(sound, track, {
            ...common,
            input: audio,
            gain_db,
            equal_power_fades: true,
            keys,
            ...(offset ? { audio_offset_samples } : {}),
          });
        }
        if (!video) continue;
        if (!["contain", "cover", "stretch"].includes(fit))
          throw Error("Use contain, cover or stretch.");
        const shot = {
          ...asset,
          ...common,
          opacity,
          fit: asset.solid || asset.generator ? "stretch" : fit,
          plate_canvas: size,
        };
        if (Object.hasOwn(events, src)) {
          if (plate?.video && !checked.has(src)) {
            BloodshotEvents.checkPictures(events[src], plate);
            checked.add(src);
          }
          shot.event_source = { media: src, clip: id };
        }
        this.#picture(shot, c, owners, luts);
        if (c.rect != null) {
          if (
            !Array.isArray(c.rect) ||
            c.rect.length !== 4 ||
            !c.rect.every((x) => Number.isInteger(x) && Math.abs(x) <= 15360 && x % 2 === 0) ||
            c.rect[2] <= 0 ||
            c.rect[3] <= 0
          )
            throw Error("Use an even [x,y,width,height] rectangle with positive size.");
          shot.plate_rect = c.rect.map((x, i) => x / size[i % 2]);
        }
        if (asset.plate_files || asset.generator || asset.composition || plate?.video) {
          if (n < 0 && BigInt(first) * BigInt(d) + BigInt(duration - 1) * BigInt(n) < 0n)
            throw Error("The reverse source range reaches before frame zero.");
          shot.plate_clock = {
            first,
            speed: [n, d],
            rate: byPicture && asset.plate_files ? asset.plate_rate : rate,
            ...(byPicture && plate?.video ? { pictures: true } : {}),
          };
          if (ramp) shot.plate_ramp = c.ramp;
          if (asset.composition)
            this.#compositionRange(shot, compositions.get(asset.composition), duration);
        } else if (n <= 0) throw Error("Reverse or freeze needs moving pictures with audio:false.");
        names.set(shot, id);
        pictures.set(id, { clip: c, shot, plate, ramp });
        append(tracks, track, shot);
        pictureEnd = Math.max(pictureEnd, end);
      } catch (e) {
        throw Error("Clip " + (c?.id ?? "?") + ". " + (e.message ?? e));
      }
    }
    for (const entry of pictures.values()) {
      if (entry.clip.pin === undefined) continue;
      try {
        entry.shot.pin = await this.#pin(entry, pictures, clock, pool);
      } catch (e) {
        throw Error("Clip " + entry.clip.id + " pin. " + (e.message ?? e));
      }
    }
    if (pictureEnd < length)
      append(tracks, 65536, {
        solid: [0, 0, 0, 0],
        start: pictureEnd,
        end: length,
        fit: "stretch",
      });
    this.#layers(tracks, names, ids, owners);
    const film = {
      size,
      rate,
      ...shutter,
      frame_locked: true,
      tone_map: "clip",
      tracks: [...tracks.values()],
      markers: this.#markers(markers, ids),
    };
    if (!child) film.sound = [...sound.values()];
    if (Object.keys(events).length) film.events = events;
    if (compositions.size) film.compositions = Object.fromEntries(compositions);
    if (owners.size) {
      film.groups = Object.fromEntries(
        Object.entries(groups).map(([id, group]) => [
          id,
          group.blend === "over" ? { ...group, blend: "normal" } : group,
        ]),
      );
      film.group_canvas = size;
    }
    if (luts.size) film.luts = Object.fromEntries(luts);
    return {
      film,
      names,
      warning: [...warnings].join(" "),
      childPools,
    };
  }
}
