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
        ["type", "files", "pattern", "frame_origin", "count", "rate"],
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
    if (value?.type !== "solid")
      throw Error("Generator “" + (value?.type ?? "unknown") + "” requires the native renderer.");
    this.#fields(value, ["type", "color"], "solid");
    return { solid: PlateAsset.color(value.color ?? "#ffffff") };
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

  static async read(input, pool) {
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
    const { size, media, clips, groups = [], events = [], markers = {} } = input;
    if (
      !Array.isArray(size) ||
      size.length !== 2 ||
      !size.every((n) => Number.isInteger(n) && n >= 16 && n <= 7680 && n % 2 === 0) ||
      size[0] * size[1] > 33554432
    )
      throw Error("Use even Bloodshot canvas dimensions from 16 to 7680, up to 32 megapixels.");
    if (!Array.isArray(groups) || groups.length || !Array.isArray(events) || events.length)
      throw Error("Groups and events cannot be imported in the browser.");
    if (input.shutter_deg != null || input.shutter_samples != null) {
      if (
        input.shutter_samples !== 1 ||
        !Number.isInteger(input.shutter_deg) ||
        input.shutter_deg < 0 ||
        input.shutter_deg > 360
      )
        throw Error("Multiple shutter samples require native rendering.");
    }
    if (!media || typeof media !== "object" || Array.isArray(media))
      throw Error("Expected a named media table.");
    if (Object.keys(media).length > 256)
      throw Error("Use up to 256 media entries in a browser edit.");
    if (markers && Object.keys(markers).length > 1024)
      throw Error("Use up to 1,024 markers in a browser edit.");
    if (!Array.isArray(clips) || !clips.length || clips.length > 64)
      throw Error("Choose a Bloodshot edit with 1 to 64 clips.");
    const rate = this.fraction(input.rate);
    const clock = FrameRate.read({ rate });
    const sources = new Map(),
      ids = new Map(),
      tracks = new Map(),
      sound = new Map(),
      names = new Map(),
      waves = new Map();
    let previous,
      length = 0,
      pictureEnd = 0,
      muted = false;
    for (const [id, spec] of Object.entries(media)) {
      this.#id(id);
      try {
        sources.set(id, this.#media(spec));
      } catch (e) {
        throw Error("Media " + id + ". " + e.message);
      }
    }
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
            "clock",
            "audio",
            "video",
            "fade_in",
            "fade_out",
            "gain_db",
            "opacity",
            "fit",
            "rect",
            "blend",
            "effects",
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
        const byPicture = c.clock === "pictures" && asset.plate_files && n === d;
        if (c.clock != null && c.clock !== "time" && !byPicture)
          throw Error("Picture-index clocks require native rendering. Use time-based media.");
        if (c.effects != null && (!Array.isArray(c.effects) || c.effects.length))
          throw Error("Clip effects require native rendering.");
        if (c.blend != null && !["normal", "over"].includes(c.blend))
          throw Error("Blend mode " + c.blend + " requires native rendering.");
        if (!Number.isFinite(gain_db) || gain_db < -120 || gain_db > 36)
          throw Error("Use gain_db between −120 and +36.");
        const common = { start, end, fade_in, fade_out };
        const from = clock.seconds(first),
          to = clock.seconds(first + (duration * n) / d);
        if (asset.input) {
          if (c.audio === false || n <= 0)
            throw Error("WAV clips require audio and a positive speed.");
          if (!waves.has(asset.input)) {
            const file = await pool.model(asset.input, true);
            waves.set(asset.input, new WaveAsset(file.name, file.bytes));
          }
          if (to > waves.get(asset.input).seconds + 1e-9)
            throw Error("The requested range exceeds the WAV duration.");
          append(sound, track, {
            ...asset,
            ...common,
            gain_db,
            keys: [
              [0, from],
              [duration, to],
            ],
          });
          continue;
        }
        if (c.video === false)
          throw Error("No enabled picture. Use a separate WAV file for movie sound.");
        if (!Number.isFinite(opacity) || opacity < 0 || opacity > 1)
          throw Error("Use opacity from 0 to 1.");
        if (!["contain", "cover", "stretch"].includes(fit))
          throw Error("Use contain, cover or stretch.");
        const shot = {
          ...asset,
          ...common,
          opacity,
          fit: asset.solid ? "stretch" : fit,
          plate_canvas: size,
        };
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
        const plate = asset.plate ? await pool.plate(asset.plate) : null;
        if (asset.plate_files) {
          if (n <= 0 && c.audio !== false) throw Error("Reverse or freeze requires audio:false.");
          shot.plate_clock = { first, speed: [n, d], rate: byPicture ? asset.plate_rate : rate };
        } else if (n <= 0 && (!plate?.video || c.audio !== false))
          throw Error("Reverse or freeze needs moving pictures with audio:false.");
        if (plate?.video) {
          if (c.audio === true || (gain_db !== 0 && c.audio !== false))
            throw Error(
              "Embedded movie audio requires native rendering. Use audio:false and add a separate WAV.",
            );
          muted ||= c.audio !== false;
          const last = clock.seconds(first + ((duration - 1) * n) / d);
          if (
            Math.min(from, last) < 0 ||
            Math.max(from, last) >= plate.duration ||
            (n > 0 && n !== d && to > plate.duration + 1e-6)
          )
            throw Error(
              "The source range exceeds " +
                plate.name +
                " at this speed. Adjust in, speed or duration.",
            );
          shot.plate_clock = { first, speed: [n, d], rate };
        }
        names.set(shot, id);
        append(tracks, track, shot);
        pictureEnd = Math.max(pictureEnd, end);
      } catch (e) {
        throw Error("Clip " + (c?.id ?? "?") + ". " + e.message);
      }
    }
    if (pictureEnd < length)
      append(tracks, 65536, {
        solid: [0, 0, 0, 0],
        start: pictureEnd,
        end: length,
        fit: "stretch",
      });
    const film = {
      size,
      rate,
      frame_locked: true,
      tone_map: "clip",
      tracks: [...tracks.values()],
      sound: [...sound.values()],
      markers: this.#markers(markers, ids),
    };
    return {
      film,
      names,
      warning: muted ? "Movie audio stays muted. Add separate WAV clips for sound." : "",
    };
  }
}
