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
  #shared;
  #ready;
  #text;
  #children = new Map();
  constructor(files, child) {
    if (files instanceof FilmFiles) {
      this.files = files.files;
      this.#shared = files.#shared;
      this.project = child.file;
      this.directory = child.directory;
      this.#text = child.text;
      return;
    }
    this.files = Array.from(files);
    if (this.files.length > 4096) throw Error("Select a smaller folder with up to 4,096 files.");
    const projects = this.files.filter((f) => /\.json$/i.test(f.name));
    // JSON sidecars can accompany every clip. Keep the same aggregate
    // discovery budget as five 4 MiB projects, and count films after parsing.
    if (!projects.length || projects.reduce((sum, f) => sum + f.size, 0) > 20 << 20)
      throw Error(
        "Select one film JSON file and at most four linked compositions (20 MiB total JSON).",
      );
    this.#shared = {
      projects,
      tracks: new Map(),
      trackBytes: 0,
      cache: new Map(),
      plates: new Map(),
      waves: new Map(),
      models: 0,
      audio: 0,
      plateBytes: 0,
    };
    if (projects.length === 1) {
      this.project = projects[0];
      this.directory = FilmFiles.#directory(this.project);
    }
  }

  static #directory(file) {
    return file.webkitRelativePath?.split("/").slice(0, -1) ?? [];
  }

  static async #readText(file) {
    if (file.text) return file.text();
    return new TextDecoder("utf-8", { fatal: true }).decode(await file.arrayBuffer());
  }

  // Select by composition links, never by filename or file-picker order.
  // Inspect only bounded JSON candidates. No media decoders run here.
  async #discover() {
    const { projects } = this.#shared;
    if (projects.some((file) => file.size > 4 << 20)) throw Error("Film JSON exceeds 4 MiB.");
    const documents = new Map();
    const referenced = new Set();
    for (const file of projects) {
      let text, raw;
      try {
        text = await FilmFiles.#readText(file);
        raw = JSON.parse(text);
      } catch {
        throw Error("The film must be valid JSON. Check " + file.name + ".");
      }
      // Track documents have their own version field, but no timeline.
      // Do not mistake them for alternate roots, even if selected first.
      if (Array.isArray(raw?.frames) && !raw.media && !raw.clips && !raw.tracks) {
        this.#shared.tracks.set(file, raw);
        this.#shared.trackBytes += file.size;
        continue;
      }
      const links = new Map();
      const directory = FilmFiles.#directory(file);
      if (raw?.version === 1 && raw.media && typeof raw.media === "object") {
        let count = 0;
        for (const source of Object.values(raw.media)) {
          if (source?.type !== "comp") continue;
          if (++count > 4) throw Error("Choose at most four linked compositions.");
          const target = this.#resolve(source.path, "composition", file);
          if (target.file === file) throw Error("Composition cycle in " + file.name + ".");
          const previous = links.get(target.file);
          if (previous && previous.join("/") !== target.directory.join("/"))
            throw Error("Ambiguous composition " + source.path + ". Open its folder.");
          referenced.add(target.file);
          links.set(target.file, target.directory);
        }
      }
      documents.set(file, { file, text, directory, links, version: raw?.version });
    }
    if (!documents.size) throw Error("Select one film JSON file alongside the tracking data.");
    if (documents.size > 5) throw Error("Choose at most four linked compositions.");
    const roots = [...documents.keys()].filter((file) => !referenced.has(file));
    if (!roots.length) throw Error("Composition cycle in the selected JSON files.");
    if (roots.length !== 1)
      throw Error("Ambiguous film selection. Select one film JSON and only its linked children.");
    const root = documents.get(roots[0]);
    for (const child of referenced) {
      const doc = documents.get(child);
      if (!doc) throw Error("A motion track cannot be used as a composition.");
      if (doc.links.size)
        throw Error("Only one level of linked compositions is supported. Check for cycles.");
      if (doc.version !== 1) throw Error("A composition must be a Bloodshot v1 project.");
      this.#children.set(child, new FilmFiles(this, { ...doc, directory: root.links.get(child) }));
    }
    this.project = root.file;
    this.directory = root.directory;
    this.#text = root.text;
  }

  async #initialize() {
    if (this.#text === undefined) await (this.#ready ??= this.#discover());
  }

  async manifest() {
    await this.#initialize();
    // The translator can annotate its input. Reused children share the
    // source text, but every call receives an independent editable tree.
    return JSON.parse(this.#text);
  }

  async child(input) {
    await this.#initialize();
    const { file, directory } = this.#resolve(input, "composition");
    const child = this.#children.get(file);
    if (!child || child.directory.join("/") !== directory.join("/"))
      throw Error("No linked child composition for " + input + ".");
    return child;
  }

  async track(input) {
    await this.#initialize();
    if (typeof input !== "string" || !/\.(track|json)$/i.test(input))
      throw Error("A pin needs a local .track or .json file.");
    const { file } = this.#resolve(input, "motion track");
    const { tracks } = this.#shared;
    if (!tracks.has(file)) {
      if (/\.json$/i.test(file.name)) throw Error("Expected tracking frames in " + input + ".");
      if (file.size > 4 << 20 || this.#shared.trackBytes + file.size > 20 << 20)
        throw Error("Use motion tracks up to 4 MiB each and 20 MiB in total.");
      this.#shared.trackBytes += file.size;
      tracks.set(
        file,
        FilmFiles.#readText(file).then((text) => {
          try {
            return JSON.parse(text);
          } catch {
            throw Error("Invalid motion track JSON in " + input + ".");
          }
        }),
      );
    }
    return tracks.get(file);
  }

  async plate(input) {
    if (typeof input !== "string" || input.includes("#") || !PlateAsset.accepts(input))
      throw Error(
        "Use PNG, JPEG, HDR, EXR, WebM, MP4, M4V or MOV plates. List numbered images in plate_files or use the native renderer.",
      );
    const { name, bytes } = await this.model(input, false, true);
    const { plates } = this.#shared;
    if (!plates.has(bytes)) {
      if (plates.size >= 256) throw Error("Use up to 256 plate files per project.");
      plates.set(bytes, PlateAsset.open(name, bytes));
    }
    return plates.get(bytes);
  }

  // A parent and its children may reference one movie under several paths,
  // or distinct movies with the same filename. Key the cache by file bytes.
  async wave(input) {
    const { waves } = this.#shared;
    if (typeof input === "string" && /\.wav$/i.test(input)) {
      const { name, bytes } = await this.model(input, true);
      if (!waves.has(bytes)) waves.set(bytes, new WaveAsset(name, bytes));
      return waves.get(bytes);
    }
    if (typeof input !== "string" || !/\.(webm|mp4|m4v|mov)$/i.test(input))
      throw Error("Select a local WAV, WebM, MP4, M4V or MOV for audio.");
    const movie = await this.plate(input);
    // Install the pending decode before awaiting it. Cache confirmed silent
    // movies too, so v1 detection and native sound strips agree.
    if (!waves.has(movie.bytes)) waves.set(movie.bytes, this.#movieWave(movie));
    return waves.get(movie.bytes);
  }

  async #movieWave(movie) {
    const wave = await MovieAudio.decode(movie);
    if (wave == null) return null;
    this.#reserve("audio", wave.bytes.length);
    wave.movie = movie;
    wave.generated = true;
    return wave;
  }

  async sequence(files, clock) {
    if (!Array.isArray(files) || files.length < 1 || files.length > 256)
      throw Error("Use 1 to 256 stills in plate_files.");
    const frames = [];
    for (const file of files) frames.push(await this.plate(file));
    return PlateAsset.series(frames, clock);
  }

  #resolve(input, kind, base = this.project) {
    if (
      typeof input !== "string" ||
      !input.length ||
      input.length > 1024 ||
      /^[\\/]|[:\x00-\x1f\x7f]|[\\/]$|(?:^|[\\/])\.{1,2}$/.test(input)
    )
      throw Error("Use a relative file path within the selected files.");
    if (kind === "composition" && !/\.json$/i.test(input))
      throw Error("A linked composition requires a relative JSON path.");
    const path = base === this.project ? this.directory.slice() : FilmFiles.#directory(base);
    const rootDepth = base.webkitRelativePath ? 1 : 0;
    for (const part of input.split(/[\\/]/)) {
      if (!part || part === ".") continue;
      if (part === "..") {
        if (path.length <= rootDepth)
          throw Error("Choose a folder containing both the film and " + input + ".");
        path.pop();
      } else path.push(part);
    }
    // Directory selection resolves exact relative paths. A manual
    // multi-selection has no paths, so require a unique basename.
    const relative = path.join("/");
    const candidates = kind === "composition" ? this.#shared.projects : this.files;
    const matches = candidates.filter((file) =>
      file.webkitRelativePath ? file.webkitRelativePath === relative : file.name === path.at(-1),
    );
    if (matches.length !== 1)
      throw Error(
        matches.length
          ? "Ambiguous " + kind + " " + input + ". Open its folder to resolve duplicate names."
          : "Missing " +
              kind +
              " " +
              input +
              ". Select the film and its assets or open their folder.",
      );
    return { file: matches[0], directory: path.slice(0, -1) };
  }

  #reserve(key, size) {
    const used = this.#shared[key] + size;
    if (used > (key === "models" ? 256 : key === "plateBytes" ? 128 : 64) << 20)
      throw Error(
        key === "plateBytes"
          ? "Film plates exceed 128 MiB in total."
          : key === "audio"
            ? "WAV files exceed 64 MiB in total."
            : "Film models exceed 256 MiB in total.",
      );
    this.#shared[key] = used;
  }

  async model(input, audio = false, plate = false, resource = false) {
    if (input == null) return {};
    if (typeof input !== "string")
      throw Error("Use a relative file path within the selected files.");
    if (audio && !/\.wav$/i.test(input))
      throw Error("Audio in browser films requires local WAV files.");
    if (!plate && !audio && !resource && !/\.(glb|gltf|obj|stl)$/i.test(input))
      throw Error("Only GLB, embedded glTF, OBJ and STL models can be opened in a browser film.");
    if (!this.project) await this.#initialize();
    const { file } = this.#resolve(input, plate ? "plate" : audio ? "audio file" : "model");
    const limit = plate ? 64 : audio || resource ? 32 : 128;
    if (file.size > limit << 20) throw Error(file.name + " exceeds " + limit + " MiB.");
    const shared = this.#shared;
    if (!shared.cache.has(file)) {
      this.#reserve(plate ? "plateBytes" : audio ? "audio" : "models", file.size);
      // Reserve before awaiting so parallel imports share the same read.
      const read = Promise.resolve(file.arrayBuffer()).then((bytes) => new Uint8Array(bytes));
      shared.cache.set(file, read);
    }
    return { name: file.name, bytes: await shared.cache.get(file) };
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
    const { film, names, warning, childPools } =
      raw?.version != null || raw?.media != null || raw?.clips != null
        ? await Bloodshot.read(raw, pool)
        : { film: raw };
    // Native children share the parent directory. Linked v1 children have
    // their own relative paths within the same pool of selected files.
    const compositions = await this.#children(film?.compositions, pool, childPools, names);
    const sequence = await this.#sequence(film, pool, names, output, compositions);
    const soundtrack =
      film.sound == null
        ? undefined
        : await Soundtrack.fromFilm(film.sound, async (input) => {
            const wave = await pool.wave(input);
            if (!wave) throw Error("No audio track in " + input + ".");
            return wave;
          });
    const { clock } = sequence;
    const source =
      sequence.items.find((item) => item.project) ??
      (await this.#shot({ start: 0, end: 96 }, pool, 0, clock, sequence.plateGrade, output));
    return {
      ...source.project,
      warning,
      sequence,
      soundtrack,
      edit: { selected: 0, frame: 0, preview: true, speed: "1", open: true, ...clock.fields() },
    };
  }

  static async #children(docs = {}, pool, childPools, names) {
    const children = [];
    for (const [id, doc] of ShotSequence.compositionEntries(docs)) {
      try {
        if (doc?.size == null) throw Error("A child composition needs a canvas size.");
        if (Object.hasOwn(doc, "compositions"))
          throw Error("Only one level of compositions is supported.");
        if (
          doc.sound != null &&
          !(Array.isArray(doc.sound) && doc.sound.every((row) => Array.isArray(row) && !row.length))
        )
          throw Error("Place composition audio on the parent soundtrack.");
        const local = childPools?.get(id) ?? pool;
        const sequence = await this.#sequence(doc, local, names);
        children.push([id, sequence]);
      } catch (error) {
        throw Error("Composition " + id + ". " + (error.message ?? error));
      }
    }
    return Object.fromEntries(children);
  }

  static #sources = ["plate", "solid", "plate_files", "generator", "composition"];

  static #isPlate(spec) {
    return FilmProject.#sources.some((key) => spec?.[key] != null);
  }

  static async #sequence(film, pool, names, output, compositions) {
    const child = compositions === undefined;
    this.#fields(
      film,
      [
        "tracks",
        "sound",
        "fps",
        "rate",
        "tone_map",
        "markers",
        "events",
        "size",
        "frame_locked",
        "groups",
        "group_canvas",
        "luts",
        "shutter_samples",
        "shutter_deg",
        ...(child ? [] : ["compositions"]),
      ],
      "film",
    );
    // Fail before resolving any of this film's external media.
    ShotSequence.shutter(film);
    if (!Array.isArray(film.tracks) || film.tracks.length > 32 || !film.tracks.every(Array.isArray))
      throw Error("Choose a film with up to 32 picture tracks.");
    const count = film.tracks.reduce((total, row) => total + row.length, 0);
    if (!count || count > 32) throw Error("Choose a film with 1 to 32 shots.");
    const clock = FrameRate.read(film, "", 24);
    const grade =
      film.tone_map ?? (film.tracks.some((row) => row.some(this.#isPlate)) ? "clip" : "");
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
        shot.generator = { ...g, font: await resolveResource(g.font, "font") };
    }
    if (resources.size) film.resources = [...resources.values()];
    const children = child || !Object.keys(compositions).length ? {} : { compositions };
    const items = [];
    for (const [track, shots] of film.tracks.filter((row) => row.length).entries()) {
      let previousEnd = 0;
      for (const [index, spec] of shots.entries()) {
        try {
          if (child && !this.#isPlate(spec))
            throw Error(
              "Child compositions support picture plates only. Render 3D scenes natively.",
            );
          const item = await this.#shot(
            spec,
            pool,
            previousEnd,
            clock,
            grade,
            output,
            compositions,
          );
          if (names?.has(spec)) item.name = names.get(spec).slice(0, 80);
          items.push({ ...item, track });
          previousEnd = spec.end;
          if (
            new ShotSequence(items, clock, { ...children, events: film.events }).entries.at(-1)
              .end !== previousEnd
          )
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
    return new ShotSequence(items, clock, { ...film, ...children });
  }

  static async #shot(spec, pool, previousEnd, clock, grade, output, compositions) {
    const media = this.#isPlate(spec);
    if (spec?.pins !== undefined && (!Array.isArray(spec.pins) || spec.pins.length))
      throw Error("Tracked camera pins require the native renderer.");
    this.#fields(
      spec,
      media
        ? [
            "start",
            "end",
            ...this.#sources,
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
            "event_source",
            "pin",
            "plate_ramp",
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
            "spread",
            "light_shape",
            "caustics",
            "caustic_radius",
            "denoise",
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
      ...(spec.event_source !== undefined ? { eventSource: spec.event_source } : {}),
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
      if (this.#sources.filter((key) => spec[key] != null).length !== 1)
        throw Error("Choose one of plate, plate_files, generator, composition and solid.");
      let asset;
      if (spec.composition != null) {
        const id = spec.composition;
        if (!compositions) throw Error("Only one level of compositions is supported.");
        if (typeof id !== "string" || !Object.hasOwn(compositions, id))
          throw Error("Unknown composition " + id + ".");
        asset = PlateAsset.composition(id, compositions[id]);
      } else if (spec.generator != null) asset = PlateAsset.solid([0, 0, 0, 0]);
      else if (spec.solid != null) asset = PlateAsset.solid(spec.solid);
      else if (spec.plate_files != null)
        asset = await pool.sequence(spec.plate_files, FrameRate.read(spec, "plate_", clock));
      else asset = await pool.plate(spec.plate);
      return {
        ...timing,
        name: asset.name.slice(0, 80),
        plate: new PlateClip(asset, { ...spec, ...clock.fields(), length: end - start, grade }),
      };
    }
    const scene = input != null ? "local" : (spec.demo ?? "bearing");
    if (
      (input != null && spec.demo != null) ||
      !["local", "planetary", "bearing", "celadon"].includes(scene) ||
      (!input && scene === "local")
    )
      throw Error("Use input or a built-in demo (bearing, planetary, celadon).");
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
    if (!["original", "softbox", "strip", "focus", "catalog"].includes(studio))
      throw Error("Choose a strip, focus, softbox or catalog studio.");
    const light = studio === "softbox" ? "film-softbox" : studio;
    const panels = ViewerProject.panelSettings(light, spec);
    const photons = ViewerProject.causticSettings(spec.caustics, spec.caustic_radius);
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
        light,
        ...panels,
        ...photons,
        ...ViewerProject.denoiseSettings(spec.denoise),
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
      name: (model.name ?? ({bearing: "Thrust bearing", planetary: "Planetary gears", celadon: "Celadon"})[scene]).slice(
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
        // Keep the extension and the 240-character import limit, even for
        // duplicate WAVs extracted from long movie filenames.
        const prefix = n + "-";
        chosen = prefix + name.slice(prefix.length - 240).replace(/^[\uDC00-\uDFFF]/, "");
        notices.add("Duplicate names were numbered. Use the asset ZIP.");
      }
      assets.set(chosen, bytes);
      byBytes.set(bytes, chosen);
      return chosen;
    };
    // All compositions share a single flat archive. Reserve explicit font
    // names before adding any bundled faces, which may use the same names.
    for (const edit of [sequence, ...Object.values(sequence.meta.compositions ?? {})]) {
      for (const { name, bytes } of edit.meta.resources ?? []) input(name, bytes);
    }
    const document = this.#document(sequence, clock, { input, notices, bundle });
    if (
      Array.from(assets).reduce(
        (sum, [name, bytes]) => sum + (PlateAsset.accepts(name) ? 0 : bytes.length),
        0,
      ) >
      256 << 20
    )
      throw Error("Film models exceed 256 MiB in total.");
    if (soundtrack?.clips.length) {
      // Native JSON can refer to the original movie beside the edit. ZIP
      // always stores the exact decoded waveform used by the browser.
      document.sound = soundtrack.film((name, bytes, movie, generated) => {
        if (!bundle && movie?.type?.startsWith("video/")) return input(movie.name, movie.bytes);
        if (!bundle && generated)
          notices.add("Use the asset ZIP to include extracted movie audio.");
        return input(name, bytes);
      });
    }
    // Dense tracking grids contain thousands of short coordinate pairs.
    // Try compact JSON before rejecting a valid film for indentation alone.
    const encode = (spaces) => new TextEncoder().encode(JSON.stringify(document, null, spaces) + "\n");
    let bytes = encode(2);
    if (bytes.length > 4 << 20) bytes = encode(0);
    if (bytes.length > 4 << 20) throw Error("Film JSON exceeds 4 MiB. Trim long animated shots.");
    return { bytes, assets, notices: [...notices] };
  }

  static #document(sequence, clock, archive) {
    const { input, notices, bundle } = archive;
    const { resources = [], compositions, ...meta } = sequence.meta;
    // Revalidate live editor settings before saving either JSON or a ZIP.
    ShotSequence.shutter(meta);
    // Names are local to each sequence. Rewrite collisions on the exported
    // copy only so reopening a ZIP still selects the right font or LUT.
    const files = new Map(resources.map(({ name, bytes }) => [name, input(name, bytes)]));
    if (meta.luts)
      meta.luts = Object.fromEntries(
        Object.entries(meta.luts).map(([id, file]) => [id, files.get(file) ?? file]),
      );
    if (compositions)
      meta.compositions = Object.fromEntries(
        ShotSequence.compositionEntries(compositions).map(([id, child]) => [
          id,
          this.#document(child, child.clock, archive),
        ]),
      );
    const grades = new Set();
    const shots = sequence.entries.map((entry) => {
      try {
        const { shot, start, length, mix } = entry;
        const spec = { start, end: start + length };
        if (shot.eventSource) spec.event_source = shot.eventSource;
        if (shot.opacity !== 1) spec.opacity = shot.opacity;
        if (shot.transparent) spec.transparent = true;
        if (shot.fadeIn) spec.fade_in = shot.fadeIn;
        if (shot.fadeOut) spec.fade_out = shot.fadeOut;
        if (mix && !(shot.nativeDissolve && shot.transition === "dissolve"))
          spec.transition = shot.transition;
        if (shot.plate) {
          grades.add(shot.plate.settings.grade);
          Object.assign(spec, shot.plate.film(entry, clock, input));
          if (spec.generator?.type === "text") {
            const font = files.get(spec.generator.font);
            if (font) spec.generator = { ...spec.generator, font };
            else if (bundle) spec.generator = FilmFonts.embed(spec.generator, input);
          }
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
        } else if (state.scene !== "bearing") spec.demo = state.scene;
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
        const { caustics, causticRadius } = ViewerProject.causticSettings(
          studio.caustics,
          studio.causticRadius,
        );
        if (caustics !== undefined) spec.caustics = caustics;
        if (causticRadius !== undefined) spec.caustic_radius = causticRadius;
        Object.assign(spec, ViewerProject.denoiseSettings(studio.denoise));
        Object.assign(spec, ViewerProject.panelSettings(studio.light, studio));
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
    const document = {
      ...meta,
      ...clock.fields(),
      tracks: sequence.tracks.map((row) => row.map((entry) => shots[entry.index])),
    };
    if (grades.size) document.tone_map = [...grades][0];
    return document;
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
