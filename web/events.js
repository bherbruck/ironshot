// Source-picture events retain their original metadata. Only the sampling
// result is tied to the current cuts, clocks and nested composition trims.
class BloodshotEvents {
  static #object(value, path, fields) {
    if (!value || typeof value !== "object" || Array.isArray(value))
      throw Error(path + " must be an object.");
    if (fields)
      for (const field of Object.keys(value))
        if (!fields.includes(field)) throw Error(path + " has unknown field " + field + ".");
  }

  static #id(value, path) {
    if (typeof value !== "string" || !/^[A-Za-z0-9_.-]{1,128}$/.test(value))
      throw Error(path + " requires a short identifier.");
  }

  static #integer(value, path, lo = 0, hi = Number.MAX_SAFE_INTEGER) {
    if (!Number.isSafeInteger(value) || value < lo || value > hi)
      throw Error(path + " must be an integer in " + lo + "…" + hi + ".");
    return value;
  }

  static #fields = [
    "id",
    "kind",
    "picture",
    "sub_frame_ppm",
    "sample_offset",
    "tags",
    "world_pos_mm",
    "uv_ppm",
    "intensity_ppm",
    "meta",
  ];

  static #check(items, path, count) {
    if (!Array.isArray(items) || items.length > 10000)
      throw Error(path + " must be an array of at most 10,000 events.");
    const ids = new Set();
    const label = (v) =>
      typeof v === "string" && v.length && v.length <= 128 && [...v].length <= 64;
    for (const [i, ev] of items.entries()) {
      const at = path + "[" + i + "]";
      this.#object(ev, at, this.#fields);
      this.#id(ev.id, at + ".id");
      if (ids.has(ev.id)) throw Error(at + " has duplicate event ID " + ev.id + ".");
      ids.add(ev.id);
      if (
        !label(ev.kind) ||
        /[\p{Cc}\p{Cs}\u00ad\u200b-\u200f\u202a-\u202e\ufeff]|[^\S ]/u.test(ev.kind)
      )
        throw Error(at + ".kind requires 1–64 printable characters.");
      this.#integer(ev.picture, at + ".picture", 0, count === undefined ? undefined : count - 1);
      const { sub_frame_ppm = 0, sample_offset = 0, tags = [] } = ev;
      this.#integer(sub_frame_ppm, at + ".sub_frame_ppm", 0, 999999);
      this.#integer(sample_offset, at + ".sample_offset", -480000, 480000);
      if (
        !Array.isArray(tags) ||
        tags.length > 32 ||
        !tags.every(label) ||
        new Set(tags).size !== tags.length
      )
        throw Error(at + ".tags needs at most 32 unique strings of 1–64 characters.");
      for (const [key, n, lo, hi] of [
        ["world_pos_mm", 3, -1e12, 1e12],
        ["uv_ppm", 2, 0, 1e6],
      ]) {
        if (!Object.hasOwn(ev, key)) continue;
        const value = ev[key];
        if (!Array.isArray(value) || value.length !== n)
          throw Error(at + "." + key + " needs " + n + " coordinates.");
        for (const coord of value) this.#integer(coord, at + "." + key, lo, hi);
      }
      if (Object.hasOwn(ev, "intensity_ppm"))
        this.#integer(ev.intensity_ppm, at + ".intensity_ppm", 0, 1e6);
      if (Object.hasOwn(ev, "meta")) {
        this.#object(ev.meta, at + ".meta");
        const entries = Object.entries(ev.meta);
        if (
          entries.length > 16 ||
          entries.some(
            ([k, v]) =>
              !k || !(typeof v === "string" || typeof v === "boolean" || Number.isSafeInteger(v)),
          )
        )
          throw Error(at + ".meta accepts up to 16 named strings, integers or booleans.");
      }
    }
  }

  // Validate the portable viewer representation without rewriting missing
  // optional fields, reordering source events or dropping private metadata.
  static validate(sources) {
    this.#object(sources, "events");
    if (Object.keys(sources).length > 256) throw Error("Use up to 256 event sources.");
    for (const [media, source] of Object.entries(sources)) {
      const path = "events." + media;
      this.#id(media, path);
      this.#object(source, path, ["frame_origin", "events"]);
      this.#integer(source.frame_origin, path + ".frame_origin", -1e9, 1e9);
      this.#check(source.events, path);
    }
    return sources;
  }

  static source(value, sources) {
    this.#object(value, "eventSource", ["media", "clip"]);
    this.#id(value.media, "eventSource.media");
    this.#id(value.clip, "eventSource.clip");
    if (!sources || !Object.hasOwn(sources, value.media))
      throw Error("Unknown event source " + value.media + ".");
    return value;
  }

  static fromProject({ media, events = {} }) {
    this.#object(events, "events");
    const entries = [];
    for (const id of Object.keys(events))
      if (!Object.hasOwn(media, id)) throw Error("events." + id + " names unknown media.");
    for (const [id, spec] of Object.entries(media)) {
      const inline = spec && typeof spec === "object" && Object.hasOwn(spec, "events");
      const mapped = Object.hasOwn(events, id);
      if (!inline && !mapped) continue;
      if (inline && !["image_sequence", "exr_sequence"].includes(spec.type))
        throw Error("media." + id + ".events requires an image or EXR sequence.");
      if (inline && mapped)
        throw Error("Media " + id + " has events both inline and in the project events map.");
      const rows = inline ? spec.events : events[id];
      const origin = spec?.frame_origin === undefined ? 0 : spec.frame_origin;
      const count = spec?.files?.length ?? spec?.count;
      this.#id(id, "events." + id);
      this.#integer(origin, "media." + id + ".frame_origin", -1e9, 1e9);
      this.#check(rows, inline ? "media." + id + ".events" : "events." + id, count);
      entries.push([id, { frame_origin: origin, events: rows }]);
    }
    return Object.fromEntries(entries);
  }

  static checkPictures(source, plate) {
    if (!source.events.length) return;
    const count = plate.frames?.length ?? MovieClock.presentation(plate).length;
    for (const ev of source.events)
      if (ev.picture >= count)
        throw Error("Event " + ev.id + " picture exceeds the source (" + count + " pictures).");
  }

  // Source event boundaries use round-to-nearest, ties-to-even at 48 kHz.
  // Round the two absolute frame boundaries separately before applying ppm.
  static #round(num, den) {
    const q = num / den,
      twice = (num % den) * 2n;
    return Number(q + BigInt(twice > den || (twice === den && q % 2n === 1n)));
  }

  static #compare = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
  static #order = (a, b) =>
    a.frame - b.frame || a.sample_48k - b.sample_48k || BloodshotEvents.#compare(a.id, b.id);

  static #resolve(events, rows, clock, origin, options, result, context) {
    const kindFilter = options.kind ?? options.event_kind;
    const idFilter = options.id ?? options.event_id;
    const requested = events
      .filter(
        (e) =>
          (kindFilter == null || e.kind === kindFilter) && (idFilter == null || e.id === idFilter),
      )
      .sort(
        (a, b) =>
          a.picture - b.picture ||
          (a.sub_frame_ppm ?? 0) - (b.sub_frame_ppm ?? 0) ||
          (a.sample_offset ?? 0) - (b.sample_offset ?? 0) ||
          this.#compare(a.id, b.id),
      );
    if (!requested.length) return;
    const pictures = new Map(requested.map((e) => [e.picture, []]));
    for (const row of rows) pictures.get(row.picture)?.push(row);
    for (const list of pictures.values()) list.sort((a, b) => a.frame - b.frame);
    const ticks = (frame) => this.#round(frame * 48000n * BigInt(clock.d), BigInt(clock.n));
    for (const ev of requested) {
      const { id, kind, picture, sub_frame_ppm = 0, sample_offset = 0, tags = [] } = ev;
      const list = pictures.get(picture);
      if (!list.length) {
        if (result.trimmed_out.length >= 250000)
          throw Error("More than 250,000 skipped events. Select a clip or filter by ID.");
        result.trimmed_out.push(id);
        continue;
      }
      if (result.events.length + list.length > 250000)
        throw Error("More than 250,000 event hits. Select a shorter range or filter by ID.");
      const source_frame = this.#integer(origin + picture, "source_frame", Number.MIN_SAFE_INTEGER);
      for (const [occurrence, { frame, comp_frame, speed_sign }] of list.entries()) {
        const start = ticks(BigInt(frame));
        const ppm = speed_sign < 0 && sub_frame_ppm > 0 ? 999999 - sub_frame_ppm : sub_frame_ppm;
        const sample =
          start +
          (sample_offset ||
            this.#round(BigInt(ppm) * BigInt(ticks(BigInt(frame) + 1n) - start), 1000000n));
        const hit = {
          id,
          kind,
          picture,
          source_frame,
          frame,
          ...(comp_frame == null ? {} : { comp_frame }),
          occurrence,
          occurrences: list.length,
          sub_frame_ppm,
          sample_offset,
          sample_48k: this.#integer(sample, "sample_48k", Number.MIN_SAFE_INTEGER),
          tags,
          ...context,
        };
        for (const key of ["world_pos_mm", "uv_ppm", "intensity_ppm"])
          if (Object.hasOwn(ev, key)) hit[key] = ev[key];
        result.events.push(hit);
      }
    }
  }

  // Standalone equivalent of Bloodshot's source-event resolver. Null
  // pictures denote samples outside the selected inner composition clip.
  static resolve(events, rows, rate, frameOrigin = 0, options = {}) {
    this.#check(events, "events");
    this.#integer(frameOrigin, "frame_origin", Number.MIN_SAFE_INTEGER);
    if (!Array.isArray(rows)) throw Error("Expected an array of timeline samples.");
    for (const row of rows) {
      this.#object(row, "sample");
      this.#integer(row.frame, "sample.frame");
      if (row.picture != null) this.#integer(row.picture, "sample.picture");
      if (row.comp_frame != null) this.#integer(row.comp_frame, "sample.comp_frame");
      if (Object.hasOwn(row, "speed_sign"))
        this.#integer(row.speed_sign, "sample.speed_sign", -1, 1);
    }
    const result = { events: [], trimmed_out: [] };
    const clock = typeof rate === "string" ? FrameRate.parse(rate) : FrameRate.from(rate);
    this.#resolve(events, rows, clock, frameOrigin, options, result);
    result.events.sort(this.#order);
    return result;
  }

  static #position({ shot, start }, frame) {
    const { first, last, rate } = shot;
    const local = (rate < 0 ? last : first) + (frame - start) * rate;
    return Math.max(first, Math.min(last, local));
  }

  static #sign({ shot }) {
    return Math.sign(shot.rate) * Math.sign(shot.plate.settings.plate_clock?.speed[0] ?? 1);
  }

  // WebM timestamps and remuxed whole-ms CFR frames can land just above
  // the exact rational boundary. Limit the correction to quantized streams.
  static #bias(asset, times, clock) {
    if ((1000 * clock.d) % clock.n === 0 || times.length < 2) return 0;
    const prefix = times.slice(0, 16).map((t) => (t - times[0]) * 1000);
    if (prefix.some((t) => Math.abs(t - Math.round(t)) > 1e-6)) return 0;
    if (/\.webm$/i.test(asset.name)) return 0.001;
    const ms = prefix.map(Math.round);
    const last = ms.length - 1;
    const steps = ms.slice(1).map((v, i) => v - ms[i]);
    if (
      Math.min(...steps) <= 0 ||
      Math.max(...steps) - Math.min(...steps) > 1 ||
      ms.some((v, i) => Math.abs(v * last - i * ms[last]) > last)
    )
      return 0;
    return ms.some((v) => {
      const r = (v * clock.n) % (1000 * clock.d);
      return r > 0 && r < clock.n;
    })
      ? 0.001
      : 0;
  }

  static #picture(plate) {
    const { asset, settings } = plate;
    if (asset.frames || settings.plate_ramp) return (position) => plate.compositionFrame(position);
    if (settings.plate_clock?.pictures)
      return (position) => settings.plate_clock.first + Math.floor(position);
    const select = this.movie(asset, plate.clock);
    return (position) => select(plate.frameTime(position));
  }

  // Shared with plate-bound tracking pins. Convert elapsed source seconds
  // to picture ordinals even when timestamps are irregular or quantized.
  static movie(asset, clock) {
    const times = MovieClock.presentation(asset);
    const bias = this.#bias(asset, times, clock);
    return (seconds) => {
      // A normal movie clock addresses seconds, not project frame numbers.
      // Select the last presented picture at or before the local timestamp.
      const time = seconds + bias + 1e-9;
      let lo = 0,
        hi = times.length;
      while (lo < hi) {
        const mid = (lo + hi) >>> 1;
        if (times[mid] - times[0] <= time) lo = mid + 1;
        else hi = mid;
      }
      return lo - 1;
    };
  }

  static *#rows(entry, outer, start, end, step) {
    const pick = this.#picture(entry.shot.plate);
    const sign = this.#sign(entry) * (outer ? this.#sign(outer) : 1);
    const window = outer ?? entry;
    const first = start + step * Math.max(0, Math.ceil((window.start - start) / step));
    for (let frame = first; frame < Math.min(end, window.end); frame += step) {
      const tick = outer ? outer.shot.plate.compositionFrame(this.#position(outer, frame)) : frame;
      if (tick < entry.start || tick >= entry.end) continue;
      yield {
        frame,
        picture: pick(this.#position(entry, tick)),
        speed_sign: sign,
        comp_frame: outer ? tick : undefined,
      };
    }
  }

  // Resolve every binding independently. Reusing a source in two edits
  // creates two occurrence groups, as in two project sample --clip calls.
  static sample(sequence, options = {}) {
    const { start = 0, end = sequence.length, step = 1 } = options;
    this.#integer(start, "start", 0, sequence.length);
    this.#integer(end, "end", start, sequence.length);
    this.#integer(step, "step", 1, 100000);
    const result = { events: [], trimmed_out: [] };
    const collect = (edit, entry, outer) => {
      const source = entry.shot.eventSource;
      if (
        !source ||
        (options.media != null && source.media !== options.media) ||
        (options.clip != null && source.clip !== options.clip)
      )
        return;
      // Retain all bindings in the film. Only movies and frame sequences
      // have a source-picture timeline for event resolution.
      const { asset } = entry.shot.plate;
      if (!asset.video || asset.composition) return;
      const { frame_origin, events } = edit.meta.events[source.media];
      const extra = outer
        ? { composition: outer.shot.plate.asset.composition, outer: outer.shot.name }
        : {};
      const rows = this.#rows(entry, outer, start, end, step);
      this.#resolve(events, rows, sequence.clock, frame_origin, options, result, {
        ...source,
        ...extra,
      });
    };
    for (const entry of sequence.entries) {
      collect(sequence, entry);
      const child = entry.shot.plate?.asset.sequence;
      if (child?.meta.events) for (const inner of child.entries) collect(child, inner, entry);
    }
    result.events.sort(this.#order);
    if (options.limit != null)
      result.events.length = Math.min(result.events.length, this.#integer(options.limit, "limit"));
    return { ...result, trimmed: result.trimmed_out };
  }
}
