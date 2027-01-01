// Translation between native film JSON (half-open output frame ranges)
// and editable viewer snapshots (inclusive source trims). Camera keys use
// local output time. Motion keys independently retime scene evaluation.
class FilmTimeline extends Timeline {
  constructor({ length, fps, rate, keys, world, zUp, grade, variant }, sourceSeconds = false) {
    super(length, FrameRate.read({ fps, rate }));
    if (
      length > 72000 ||
      typeof world !== "boolean" ||
      typeof zUp !== "boolean" ||
      (variant != null && (!Number.isInteger(variant) || variant < 0 || variant > 32767)) ||
      !["", "agx", "clip"].includes(grade)
    )
      throw Error("Invalid native shot timing, camera space or grade.");
    if (!Array.isArray(keys) || keys.length > 8192)
      throw Error("Use at most 8,192 motion keys per shot.");
    let last = -1;
    for (const key of keys) {
      if (
        !Array.isArray(key) ||
        key.length !== 2 ||
        !Number.isInteger(key[0]) ||
        key[0] <= last ||
        !Number.isFinite(key[1]) ||
        key[1] < 0 ||
        key[1] > (sourceSeconds ? 1e6 : 1)
      )
        throw Error(
          sourceSeconds
            ? "Plate keys need increasing local frames and source times from 0 to 1,000,000 seconds."
            : "Motion keys need increasing local frames and phases from zero to one.",
        );
      last = key[0];
    }
    if (keys.length && (keys[0][0] !== 0 || last !== length))
      throw Error("Motion keys must span local frames 0 to " + length + ".");
    this.keys = keys;
  }
  phase(frame = this.frame) {
    if (!this.keys.length) return frame / this.length;
    if (frame >= this.length) return this.keys.at(-1)[1];
    let lo = 0,
      hi = this.keys.length - 1;
    while (hi - lo > 1) {
      const mid = (lo + hi) >> 1;
      if (this.keys[mid][0] <= frame) lo = mid;
      else hi = mid;
    }
    const [i, a] = this.keys[lo],
      [j, b] = this.keys[hi];
    return a + ((b - a) * (frame - i)) / (j - i);
  }
}

class FilmFiles {
  #cache = new Map();
  #plates = new Map();
  #plateBytes = 0;
  #total = 0;
  #audio = 0;
  constructor(files) {
    this.files = Array.from(files);
    if (this.files.length > 4096) throw Error("Select a smaller folder with up to 4,096 files.");
    const projects = this.files.filter((f) => /\.json$/i.test(f.name));
    if (projects.length !== 1)
      throw Error("Select one film JSON file together with its models, plates and WAV files.");
    this.project = projects[0];
    this.directory = this.project.webkitRelativePath?.split("/").slice(0, -1) ?? [];
  }
  async manifest() {
    if (this.project.size > 4 << 20) throw Error("Film JSON exceeds 4 MiB.");
    try {
      return JSON.parse(await this.project.text());
    } catch {
      throw Error("The film must be valid JSON.");
    }
  }
  async plate(input) {
    if (typeof input !== "string" || input.includes("#") || !PlateAsset.accepts(input))
      throw Error(
        "Use PNG, JPEG, HDR, EXR, WebM, MP4, M4V or MOV plates. List numbered images in plate_files or use the native renderer.",
      );
    const { name, bytes } = await this.model(input, false, true);
    if (!this.#plates.has(bytes)) {
      if (this.#plates.size >= 256) throw Error("Use up to 256 plate files per project.");
      this.#plates.set(bytes, await PlateAsset.open(name, bytes));
    }
    return this.#plates.get(bytes);
  }
  async sequence(files, clock) {
    if (!Array.isArray(files) || files.length < 1 || files.length > 256)
      throw Error("Use 1 to 256 stills in plate_files.");
    const frames = [];
    for (const file of files) frames.push(await this.plate(file));
    return PlateAsset.series(frames, clock);
  }
  async model(input, audio = false, plate = false, resource = false) {
    if (input == null) return {};
    if (typeof input !== "string" || input.length > 1024 || /^[\\/]|[:\x00-\x1f]/.test(input))
      throw Error("Use a relative file path within the selected files.");
    if (audio && !/\.wav$/i.test(input))
      throw Error("Audio in browser films requires local WAV files.");
    if (!plate && !audio && !resource && !/\.(glb|gltf|obj|stl)$/i.test(input))
      throw Error("Only GLB, embedded glTF, OBJ and STL models can be opened in a browser film.");
    const path = this.directory.slice();
    for (const part of input.split(/[\\/]/)) {
      if (!part || part === ".") continue;
      if (part === "..") {
        if (path.length <= 1)
          throw Error("Choose a folder containing both the film and " + input + ".");
        path.pop();
      } else path.push(part);
    }
    // Directory selection resolves exact relative paths. A manual
    // multi-selection has no paths, so require a unique basename.
    const matches = this.files.filter((file) =>
      file.webkitRelativePath
        ? file.webkitRelativePath === path.join("/")
        : file.name === path.at(-1),
    );
    if (matches.length !== 1)
      throw Error(
        matches.length
          ? (plate ? "Ambiguous plate " : audio ? "Ambiguous audio " : "Ambiguous model ") +
              input +
              ". Open its folder to resolve duplicate names."
          : (plate ? "Missing plate " : audio ? "Missing audio file " : "Missing model ") +
              input +
              ". Select the film JSON with its models, plates and WAV files or open their folder.",
      );
    const file = matches[0];
    const limit = plate ? 64 : 32;
    if (file.size > limit << 20) throw Error(file.name + " exceeds " + limit + " MiB.");
    if (!this.#cache.has(file)) {
      if (plate) this.#plateBytes += file.size;
      else if (audio) this.#audio += file.size;
      else this.#total += file.size;
      if (this.#total > 64 << 20) throw Error("Film models exceed 64 MiB in total.");
      if (this.#audio > 64 << 20) throw Error("WAV files exceed 64 MiB in total.");
      if (this.#plateBytes > 128 << 20) throw Error("Film plates exceed 128 MiB in total.");
      this.#cache.set(file, new Uint8Array(await file.arrayBuffer()));
    }
    return { name: file.name, bytes: this.#cache.get(file) };
  }
}

class FilmProject {
  static #fields(object, allowed, kind) {
    if (!object || typeof object !== "object" || Array.isArray(object))
      throw Error("Invalid " + kind + ".");
    const unknown = Object.keys(object).find((name) => !allowed.includes(name));
    if (unknown) throw Error("Unsupported " + kind + " field “" + unknown + "”.");
  }

  static async read(files, output) {
    const pool = new FilmFiles(files);
    const raw = await pool.manifest();
    const { film, names, warning } =
      raw?.version != null || raw?.media != null || raw?.clips != null
        ? await Bloodshot.read(raw, pool)
        : { film: raw };
    this.#fields(
      film,
      [
        "tracks",
        "sound",
        "fps",
        "rate",
        "tone_map",
        "markers",
        "size",
        "frame_locked",
        "groups",
        "group_canvas",
        "luts",
      ],
      "film",
    );
    const soundtrack =
      film.sound == null
        ? undefined
        : await Soundtrack.fromFilm(film.sound, (input) => pool.model(input, true));
    if (!Array.isArray(film.tracks) || film.tracks.length > 32 || !film.tracks.every(Array.isArray))
      throw Error("Choose a film with up to 32 picture tracks.");
    const count = film.tracks.reduce((total, row) => total + row.length, 0);
    if (!count || count > 32) throw Error("Choose a film with 1 to 32 shots.");
    const clock = FrameRate.read(film, "", 24);
    const grade =
      film.tone_map ??
      (film.tracks.some((row) =>
        row.some(
          (shot) =>
            shot?.plate != null ||
            shot?.solid != null ||
            shot?.plate_files != null ||
            shot?.generator != null,
        ),
      )
        ? "clip"
        : "");
    const resources = new Map();
    const resolveResource = async (path, type) => {
      if (typeof path !== "string" || !(type === "font" ? /\.(ttf|otf)$/i : /\.cube$/i).test(path))
        throw Error("Select a local " + type + " file for " + path + ".");
      const { name, bytes } = await pool.model(path, false, false, true);
      const key = name.normalize().toLowerCase();
      const existing = resources.get(key);
      if (existing && existing.bytes !== bytes) throw Error("Duplicate resource name " + name);
      resources.set(key, { name, bytes });
      return name;
    };
    for (const [id, path] of Object.entries(film.luts ?? {}))
      film.luts[id] = await resolveResource(path, "LUT");
    for (const shot of film.tracks.flat()) {
      const g = shot?.generator;
      if (g?.type === "text" && g.font != null && !["system", "mono", "tabular"].includes(g.font))
        g.font = await resolveResource(g.font, "font");
    }
    if (resources.size) film.resources = [...resources.values()];
    const items = [];
    for (const [track, shots] of film.tracks.filter((row) => row.length).entries()) {
      let previousEnd = 0;
      for (const [index, spec] of shots.entries()) {
        try {
          const item = await this.#shot(spec, pool, previousEnd, clock, grade, output);
          if (names?.has(spec)) item.name = names.get(spec).slice(0, 80);
          items.push({ ...item, track });
          previousEnd = spec.end;
          if (new ShotSequence(items, clock).entries.at(-1).end !== previousEnd)
            throw Error(
              "Shots cannot nest or overlap twice. Leave one clean frame between transitions.",
            );
        } catch (error) {
          throw Error(
            "Track " + (track + 1) + ", shot " + (index + 1) + ". " + (error.message ?? error),
          );
        }
      }
    }
    const sequence = new ShotSequence(items, clock, film);
    const source =
      items.find((item) => item.project) ??
      (await this.#shot({ start: 0, end: 96 }, pool, 0, clock, grade, output));
    return {
      ...source.project,
      warning,
      sequence,
      soundtrack,
      edit: { selected: 0, frame: 0, preview: true, speed: "1", open: true, ...clock.fields() },
    };
  }

  static async #shot(spec, pool, previousEnd, clock, grade, output) {
    const media =
      spec?.plate != null ||
      spec?.solid != null ||
      spec?.plate_files != null ||
      spec?.generator != null;
    if (spec?.pins !== undefined && (!Array.isArray(spec.pins) || spec.pins.length))
      throw Error("Tracked camera pins require the native renderer.");
    this.#fields(
      spec,
      media
        ? [
            "start",
            "end",
            "plate",
            "solid",
            "plate_files",
            "generator",
            "transform",
            "fit_align",
            "blend",
            "effects",
            "parent",
            "track_matte",
            "matte_source",
            "matte_visible",
            "plate_rect",
            "plate_canvas",
            "offset",
            "keys",
            "position",
            "scale",
            "plate_fps",
            "plate_rate",
            "plate_clock",
            "plate_keys",
            "plate_exposure",
            "exr_pass",
            "fit",
            "first",
            "transition",
            "opacity",
            "fade_in",
            "fade_out",
            "transparent",
          ]
        : [
            "start",
            "end",
            "input",
            "clip",
            "demo",
            "gltf_scene",
            "gltf_variant",
            "gltf_camera",
            "studio",
            "material",
            "orbit",
            "pitch",
            "zoom",
            "z_up",
            "keys",
            "ground",
            "camera_keys",
            "camera_space",
            "transition",
            "turntable",
            "pins",
            "opacity",
            "fade_in",
            "fade_out",
            "transparent",
          ],
      "shot",
    );
    const {
      start,
      end,
      input,
      clip = null,
      material = "original",
      z_up: zUp = false,
      turntable = false,
      ground = false,
    } = spec;
    if (
      !Number.isSafeInteger(start) ||
      !Number.isSafeInteger(end) ||
      start < 0 ||
      end <= start ||
      end > 72000
    )
      throw Error("Use a nonempty frame range between 0 and 72,000.");
    if (end <= previousEnd) throw Error("Shot ends must increase.");
    const overlap = Math.max(0, previousEnd - start);
    const transition = spec.transition ?? (overlap ? "dissolve" : "cut");
    if ((transition === "cut") !== (overlap === 0))
      throw Error("Use a cut for adjacent shots and overlap frames for a transition.");
    if (overlap > 240) throw Error("Transitions can overlap up to 240 frames.");
    const timing = {
      first: 0,
      last: end - start - 1,
      rate: 1,
      transition,
      overlap: overlap || 12,
      gap: Math.max(0, start - previousEnd),
      opacity: spec.opacity ?? 1,
      transparent: spec.transparent ?? false,
      fadeIn: spec.fade_in ?? 0,
      fadeOut: spec.fade_out ?? 0,
      nativeDissolve: overlap > 0 && spec.transition == null,
    };
    if (media) {
      if (
        spec.plate_clock != null &&
        (spec.offset != null || spec.plate_keys != null || spec.keys?.length)
      )
        throw Error("plate_clock replaces offset and remap keys.");
      if (spec.first)
        throw Error("The first field applies to numbered images in the native renderer.");
      if (
        [spec.solid, spec.plate, spec.plate_files, spec.generator].filter((x) => x != null)
          .length !== 1
      )
        throw Error("Choose one of plate, plate_files, generator and solid.");
      const asset =
        spec.generator != null
          ? PlateAsset.solid([0, 0, 0, 0])
          : spec.solid != null
            ? PlateAsset.solid(spec.solid)
            : spec.plate_files != null
              ? await pool.sequence(spec.plate_files, FrameRate.read(spec, "plate_", clock))
              : await pool.plate(spec.plate);
      return {
        ...timing,
        name: asset.name.slice(0, 80),
        plate: new PlateClip(asset, { ...spec, ...clock.fields(), length: end - start, grade }),
      };
    }
    const scene = input != null ? "local" : (spec.demo ?? "bearing");
    if (
      (input != null && spec.demo != null) ||
      !["local", "planetary", "bearing"].includes(scene) ||
      (!input && scene === "local")
    )
      throw Error("Use input or one of the bearing and planetary demos.");
    const gltfScene = spec.gltf_scene ?? null,
      gltfCamera = spec.gltf_camera ?? null;
    const variant = spec.gltf_variant ?? null;
    for (const [name, id] of Object.entries({ clip, gltfScene, gltfCamera, variant }))
      if (
        id !== null &&
        (!Number.isSafeInteger(id) || id < 0 || id >= 32768 || !/\.gl(tf|b)$/i.test(input))
      )
        throw Error("Invalid " + name + ". Use a zero-based glTF index.");
    if ([zUp, turntable, ground].some((flag) => typeof flag !== "boolean"))
      throw Error("Use boolean z_up, turntable and ground settings.");
    if ((turntable || zUp) && (scene !== "local" || clip !== null || gltfCamera !== null))
      throw Error("Turntable and Z-up require a static model without an authored camera.");
    const studio = spec.studio ?? "original";
    if (!["original", "softbox", "strip", "catalog"].includes(studio))
      throw Error("Choose a strip, softbox or catalog studio.");
    if (
      ![
        "original",
        "steel",
        "aluminum",
        "copper",
        "anodized",
        "glass",
        "rubber",
        "plastic",
      ].includes(material)
    )
      throw Error("Unsupported material “" + material + "”.");
    const authored = spec.camera_keys ?? [];
    if (!Array.isArray(authored) || authored.length > 2048)
      throw Error("Use up to 2,048 camera keys.");
    if (spec.camera_space !== undefined && !["world", "image"].includes(spec.camera_space))
      throw Error("Choose world or image camera space.");
    const film = {
      variant,
      length: end - start,
      ...clock.fields(),
      grade,
      zUp,
      world: spec.camera_space === "world" || !authored.length,
      keys: spec.keys ?? [],
    };
    const timeline = new FilmTimeline(film);
    const track = this.#camera(spec, authored, timeline);
    track.turntable = turntable;
    const model = await pool.model(input);
    const state = {
      scene,
      model: model.name ?? null,
      hdr: null,
      clip,
      gltfScene,
      gltfCamera,
      film,
      frame: 0,
      seconds: null,
      speed: "1",
      loop: true,
      draft: false,
      track: track.toJSON(),
      camera: track.sample(0),
      otherTracks: [],
      studio: {
        light: studio === "softbox" ? "film-softbox" : studio,
        strength: 1,
        angle: 0,
        ev: 0,
        floor: ground,
        bounces: 2,
        finish: material,
        part: 0,
        parts: [],
      },
      output,
    };
    return {
      project: { state, model: model.bytes },
      name: (model.name ?? (scene === "bearing" ? "Thrust bearing" : "Planetary gears")).slice(
        0,
        80,
      ),
      ...timing,
    };
  }

  static #camera(spec, authored, timeline) {
    const angle = Math.PI / 180;
    const track = new CameraTrack(timeline.maxFrame);
    track.linearZoom = true;
    const convert = (k) => {
      this.#fields(
        k,
        ["frame", "orbit", "pitch", "zoom", "pan_x", "pan_y", "roll", "aperture", "focus", "ortho"],
        "camera key",
      );
      for (const [name, value] of Object.entries(k))
        if (name === "ortho" ? typeof value !== "boolean" : !Number.isFinite(value))
          throw Error("Invalid camera " + name + " at frame " + k.frame + ".");
      for (const [name, lo, hi] of [
        ["pitch", -2 / angle, 1.1 / angle],
        ["zoom", 0.35, 4.5],
        ["pan_x", -0.75, 0.75],
        ["pan_y", -0.75, 0.75],
        ["roll", -180, 180],
        ["aperture", 0, 0.12],
        ["focus", 0.1, 2],
      ]) {
        if (k[name] < lo || k[name] > hi)
          throw Error(
            "Camera " +
              name +
              " exceeds the viewer range of " +
              Number(lo.toFixed(3)) +
              " to " +
              Number(hi.toFixed(3)) +
              ".",
          );
      }
      return {
        yaw: (k.orbit ?? 0) * angle,
        pitch: (k.pitch ?? 0) * angle,
        zoom: k.zoom ?? 1,
        panX: (k.pan_x ?? 0) * 100,
        panY: (k.pan_y ?? 0) * 100,
        roll: k.roll ?? 0,
        aperture: (k.aperture ?? 0) * 100,
        focus: (k.focus ?? 1) * 100,
        ortho: k.ortho ?? false,
      };
    };
    if (authored.length) {
      const source = new CameraTrack(timeline.length);
      source.linearZoom = true;
      for (const k of authored) {
        const view = convert(k);
        if (k.frame <= (source.keys.at(-1)?.frame ?? -1))
          throw Error("Camera frames must increase.");
        source.set(k.frame, view, "linear");
      }
      for (const k of source.keys) {
        // Native files may include a camera key on the exclusive end.
        // Evaluate the final visible frame before dropping that endpoint.
        const frame = Math.min(k.frame, timeline.maxFrame);
        track.set(frame, source.sample(frame), "linear");
      }
    } else {
      const pairs = {
        orbit: spec.orbit ?? [0, 0],
        pitch: spec.pitch ?? [0, 0],
        zoom: spec.zoom ?? [1, 1],
      };
      for (const [name, pair] of Object.entries(pairs))
        if (!Array.isArray(pair) || pair.length !== 2 || !pair.every(Number.isFinite))
          throw Error("Expected two finite values for " + name + ".");
      const stops = new Set([
        0,
        ...timeline.keys.map(([f]) => Math.min(f, timeline.maxFrame)),
        timeline.maxFrame,
      ]);
      for (const frame of stops) {
        const t = timeline.phase(frame);
        const key = Object.fromEntries(
          Object.entries(pairs).map(([name, [a, b]]) => [name, a + (b - a) * t]),
        );
        track.set(frame, convert(key), "linear");
      }
    }
    return track;
  }

  static write(sequence, speed = 1, soundtrack, bundle = false) {
    if (!sequence.length) throw Error("Add a shot first.");
    const clock = sequence.clock.scaled(speed).checked();
    const assets = new Map(),
      byBytes = new Map(),
      notices = new Set();
    const input = (name, bytes) => {
      if (byBytes.has(bytes)) return byBytes.get(bytes);
      if (!name || !bytes?.length || /[\\/<>:"|?*\x00-\x1f]/.test(name) || name.length > 240)
        throw Error("Use a portable asset filename without directories or reserved characters.");
      let chosen = name;
      for (
        let n = 2;
        [...assets.keys()].some((key) => key.toLowerCase() === chosen.toLowerCase());
        n++
      ) {
        chosen = n + "-" + name;
        notices.add("Duplicate names were numbered. Use the asset ZIP.");
      }
      assets.set(chosen, bytes);
      byBytes.set(bytes, chosen);
      return chosen;
    };
    // Reserve these names before flattening the asset directory so references
    // inside text specs and LUT tables stay valid.
    const { resources, ...meta } = sequence.meta;
    for (const { name, bytes } of resources ?? []) input(name, bytes);
    const grades = new Set();
    const shots = sequence.entries.map((entry) => {
      try {
        const { shot, start, length, mix } = entry;
        const spec = { start, end: start + length };
        if (shot.opacity !== 1) spec.opacity = shot.opacity;
        if (shot.transparent) spec.transparent = true;
        if (shot.fadeIn) spec.fade_in = shot.fadeIn;
        if (shot.fadeOut) spec.fade_out = shot.fadeOut;
        if (mix && !(shot.nativeDissolve && shot.transition === "dissolve"))
          spec.transition = shot.transition;
        if (shot.plate) {
          grades.add(shot.plate.settings.grade);
          Object.assign(spec, shot.plate.film(entry, clock, input));
          if (bundle && spec.generator?.type === "text")
            spec.generator = FilmFonts.embed(spec.generator, input);
          return spec;
        }
        const { state, model } = shot.project;
        const { studio, film } = state;
        if (state.scene === "local") {
          spec.input = input(state.model, model);
          if (state.clip !== null) spec.clip = state.clip;
          if (state.gltfScene != null) spec.gltf_scene = state.gltfScene;
          if (film?.variant != null) spec.gltf_variant = film.variant;
          if (state.gltfCamera != null) spec.gltf_camera = state.gltfCamera;
          if (state.track.turntable && state.clip == null && state.gltfCamera == null)
            spec.turntable = true;
          if (film?.zUp) spec.z_up = true;
        } else if (state.scene === "planetary") spec.demo = "planetary";
        if (film?.world) spec.camera_space = "world";
        if (film?.grade && !sequence.plateGrade) grades.add(film.grade);
        if (studio.floor) spec.ground = true;
        if (studio.finish !== "original") spec.material = studio.finish;
        if (studio.parts.some(([, value]) => value !== "inherit"))
          throw Error(
            "Clear per-part finishes or save a viewer project. JSON supports assembly finishes.",
          );
        if (studio.light === "hdri")
          throw Error("Switch from HDR to studio lighting or save a viewer project.");
        if (studio.angle !== 0 || studio.strength !== 1 || studio.ev !== 0)
          throw Error(
            "Reset rotation, environment strength and exposure before exporting native JSON.",
          );
        if (studio.light !== "original") {
          spec.studio =
            { strips: "strip", warm: "softbox", "film-softbox": "softbox" }[studio.light] ??
            studio.light;
          if (["warm", "softbox", "strips"].includes(studio.light))
            notices.add("Viewer lights were mapped to native studio presets.");
        }
        Object.assign(spec, this.#motion(entry));
        return spec;
      } catch (error) {
        throw Error("Shot " + (entry.index + 1) + ". " + (error.message ?? error));
      }
    });
    if (grades.size > 1) throw Error("Use one tone map for the film.");
    if (
      Array.from(assets).reduce(
        (sum, [name, bytes]) => sum + (PlateAsset.accepts(name) ? 0 : bytes.length),
        0,
      ) >
      64 << 20
    )
      throw Error("Film models exceed 64 MiB in total.");
    const document = {
      ...meta,
      ...clock.fields(),
      tracks: sequence.tracks.map((row) => row.map((entry) => shots[entry.index])),
    };
    if (soundtrack?.clips.length) document.sound = soundtrack.film(input);
    if (grades.size) document.tone_map = [...grades][0];
    const bytes = new TextEncoder().encode(JSON.stringify(document, null, 2) + "\n");
    if (bytes.length > 4 << 20) throw Error("Film JSON exceeds 4 MiB. Trim long animated shots.");
    return { bytes, assets, notices: [...notices] };
  }

  static #motion({ shot, length }) {
    const { state } = shot.project;
    const timeline = state.film
      ? new FilmTimeline(state.film)
      : state.seconds === null
        ? new Timeline(state.track.lastFrame + 1, 24)
        : Timeline.clip(state.clipDuration ?? state.track.lastFrame / 24);
    const track = CameraTrack.fromObject(state.track, timeline.maxFrame);
    const keys = [],
      camera_keys = [];
    // Keep only extrema and slope changes on linear runs. Bézier and
    // geometric zoom segments are sampled at each requested output frame.
    const push = (list, value, channels, time) => {
      if (list.length >= 2) {
        const a = list.at(-2),
          b = list.at(-1);
        const t = (b[time] - a[time]) / (value[time] - a[time]);
        if (
          a.ortho === b.ortho &&
          channels.every((id) => Math.abs(a[id] + (value[id] - a[id]) * t - b[id]) < 1e-8)
        )
          list.pop();
      }
      list.push(value);
    };
    const channels = ["orbit", "pitch", "zoom", "pan_x", "pan_y", "roll", "aperture", "focus"];
    const round = (x) => Number(x.toFixed(10));
    for (let i = 0; i <= length; i++) {
      const last = shot.last + (i === length ? 1 : 0);
      const frame = Math.max(
        shot.first,
        Math.min(last, (shot.rate < 0 ? shot.last : shot.first) + i * shot.rate),
      );
      push(keys, [i, round(timeline.phase(frame))], [1], 0);
      if (i === length) break;
      const view = track.sample(frame) ?? state.camera;
      push(
        camera_keys,
        {
          frame: i,
          orbit: round((view.yaw * 180) / Math.PI),
          pitch: round((view.pitch * 180) / Math.PI),
          zoom: round(view.zoom),
          pan_x: round(view.panX / 100),
          pan_y: round(view.panY / 100),
          roll: round(view.roll),
          ortho: view.ortho,
          aperture: round(view.aperture / 100),
          focus: round(view.focus / 100),
        },
        channels,
        "frame",
      );
    }
    if (
      camera_keys.length === 2 &&
      channels.every((id) => camera_keys[0][id] === camera_keys[1][id]) &&
      camera_keys[0].ortho === camera_keys[1].ortho
    )
      camera_keys.pop();
    if (camera_keys.length > 2048 || keys.length > 8192)
      throw Error("Split this shot before export. It exceeds the camera or motion key limit.");
    if (keys.length === 2 && keys[0][1] === 0 && keys[1][1] === 1) return { camera_keys };
    return { camera_keys, keys };
  }
}

// ZIP "store" keeps models byte-for-byte identical. Entries are flat,
// unique portable names from FilmProject.write. CRCs cover each file.
function filmArchive({ bytes, assets }) {
  const files = [["film.json", bytes], ...assets];
  const contents = [],
    directory = [];
  let offset = 0,
    directorySize = 0;
  for (const [name, data] of files) {
    const path = new TextEncoder().encode(name);
    const header = new Uint8Array(30 + path.length);
    const local = new DataView(header.buffer);
    local.setUint32(0, 0x04034b50, true);
    local.setUint16(4, 20, true);
    local.setUint16(6, 0x800, true);
    local.setUint16(12, 33, true);
    local.setUint32(14, ViewerProject.checksum([data]), true);
    local.setUint32(18, data.length, true);
    local.setUint32(22, data.length, true);
    local.setUint16(26, path.length, true);
    header.set(path, 30);
    contents.push(header, data);
    const entry = new Uint8Array(46 + path.length);
    const record = new DataView(entry.buffer);
    record.setUint32(0, 0x02014b50, true);
    record.setUint16(4, 20, true);
    entry.set(header.subarray(4, 30), 6);
    record.setUint32(42, offset, true);
    entry.set(path, 46);
    directory.push(entry);
    directorySize += entry.length;
    offset += header.length + data.length;
  }
  const end = new DataView(new ArrayBuffer(22));
  end.setUint32(0, 0x06054b50, true);
  end.setUint16(8, files.length, true);
  end.setUint16(10, files.length, true);
  end.setUint32(12, directorySize, true);
  end.setUint32(16, offset, true);
  return new Blob([...contents, ...directory, end], { type: "application/zip" });
}
