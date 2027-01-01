// Source bounds are inclusive. Program intervals are half-open so the
// same sample plan works for scrubbing, playback, PNG, GIF and WebM.
class ShotSequence {
  length = 0;
  entries = [];
  tracks = [];
  plateGrade;

  static shutter(film) {
    if (!Object.hasOwn(film, "shutter_samples") && !Object.hasOwn(film, "shutter_deg")) return {};
    const { shutter_samples, shutter_deg } = film;
    if (
      !Number.isInteger(shutter_samples) ||
      shutter_samples < 1 ||
      shutter_samples > 16 ||
      !Number.isInteger(shutter_deg) ||
      shutter_deg < 0 ||
      shutter_deg > 360
    )
      throw Error("Set both shutter_samples (1–16) and shutter_deg (0–360) as whole numbers.");
    return { shutter_samples, shutter_deg };
  }

  static checkResources(resources, pool = new Set()) {
    if (!Array.isArray(resources) || resources.length > 256)
      throw Error("Use up to 256 local film resources.");
    const names = new Set();
    for (const file of resources) {
      const { name, bytes } = file ?? {};
      if (
        typeof name !== "string" ||
        !name.trim() ||
        name.length > 240 ||
        name === "." ||
        name === ".." ||
        /[\\/:#\x00-\x1f]/.test(name)
      )
        throw Error("Use local filenames for film resources.");
      const key = name.normalize().toLowerCase();
      if (names.has(key)) throw Error("Duplicate film resource " + name + ".");
      names.add(key);
      if (
        !ArrayBuffer.isView(bytes) ||
        Object.prototype.toString.call(bytes) !== "[object Uint8Array]" ||
        !bytes.length
      )
        throw Error("Expected nonempty bytes for film resource " + name + ".");
      pool.add(bytes);
    }
    if (pool.size > 256) throw Error("Use up to 256 local film resources.");
    if (Array.from(pool).reduce((n, bytes) => n + bytes.length, 0) > 64 << 20)
      throw Error("Film resources exceed 64 MiB in total.");
  }

  static compositionEntries(children) {
    if (!children || Object.prototype.toString.call(children) !== "[object Object]")
      throw Error("Expected a named map of compositions.");
    const entries = Object.entries(children);
    if (entries.length > 4) throw Error("Use up to four child compositions.");
    if (entries.some(([id]) => !/^[A-Za-z0-9_.-]{1,128}$/.test(id)))
      throw Error("Invalid composition identifier.");
    return entries;
  }

  // Count the stored media once, even when several shots refer to a child
  // or the same file appears in more than one composition.
  static checkAssets({ items, meta }) {
    const plates = new Set();
    const resources = new Set();
    const collect = (shots, film, child) => {
      if (film.resources != null) ShotSequence.checkResources(film.resources, resources);
      for (const { plate, project } of shots) {
        if (child && (!plate || project))
          throw Error("Child compositions support plate shots only.");
        if (!plate) continue;
        const asset = plate.asset;
        const id = asset.composition;
        if (id != null) {
          if (child) throw Error("Only one level of compositions is supported.");
          if (
            !film.compositions ||
            !Object.hasOwn(film.compositions, id) ||
            film.compositions[id] !== asset.sequence
          )
            throw Error("Missing or mismatched composition " + id + ".");
        } else if (!asset.solid) {
          for (const file of asset.frames ?? [asset]) plates.add(file.bytes);
        }
      }
    };
    collect(items, meta, false);
    let pixels = 0;
    for (const [, child] of ShotSequence.compositionEntries(meta.compositions ?? {})) {
      if (!(child instanceof ShotSequence) || !child.length || !child.meta.size)
        throw Error("Expected a nonempty child sequence with a canvas size.");
      if (child.meta.compositions) throw Error("Only one level of compositions is supported.");
      const [w, h] = child.meta.size;
      pixels += w * h;
      if (pixels > 3840 * 2160) throw Error("Composition canvas budget exceeded.");
      collect(child.items, child.meta, true);
    }
    if (plates.size > 256) throw Error("Use up to 256 plate files per project.");
    if (Array.from(plates).reduce((n, bytes) => n + bytes.length, 0) > 128 << 20)
      throw Error("Plate files exceed 128 MiB in total.");
  }

  constructor(items = [], fps = 24, film = {}) {
    const { size, markers, frame_locked, groups, group_canvas, luts, resources } = film;
    this.meta = ShotSequence.shutter(film);
    if (film.events !== undefined) this.meta.events = BloodshotEvents.validate(film.events);
    for (const [key, map] of Object.entries({ groups, luts })) {
      if (map == null) continue;
      if (typeof map !== "object" || Array.isArray(map))
        throw Error("Expected a named map for " + key + ".");
      this.meta[key] = map;
    }
    if (group_canvas != null) {
      if (
        !Array.isArray(group_canvas) ||
        group_canvas.length !== 2 ||
        !group_canvas.every((n) => Number.isInteger(n) && n >= 1 && n <= 8192)
      )
        throw Error("Use a group canvas up to 8192 pixels per side.");
      this.meta.group_canvas = group_canvas;
    }
    if (resources != null) this.meta.resources = resources;
    if (film.compositions !== undefined) {
      this.meta.compositions = Object.fromEntries(
        ShotSequence.compositionEntries(film.compositions),
      );
    }
    if (size != null) {
      if (
        !Array.isArray(size) ||
        size.length !== 2 ||
        !size.every((n) => Number.isInteger(n) && n >= 1 && n <= 8192) ||
        size[0] * size[1] > 33554432
      )
        throw Error("Use a canvas up to 8192 pixels per side and 32 megapixels.");
      this.meta.size = size;
    }
    if (markers != null) {
      if (
        typeof markers !== "object" ||
        Array.isArray(markers) ||
        Object.keys(markers).length > 1024 ||
        !Object.entries(markers).every(
          ([key, value]) =>
            key.length > 0 &&
            key.length <= 128 &&
            Number.isInteger(value) &&
            value >= 0 &&
            value <= 0xffffffff,
        )
      )
        throw Error("Use up to 1024 named markers at nonnegative frame numbers.");
      this.meta.markers = markers;
    }
    if (frame_locked != null) {
      if (typeof frame_locked !== "boolean") throw Error("Expected a boolean frame_locked flag.");
      this.meta.frame_locked = frame_locked;
    }
    this.clock = FrameRate.from(fps).checked();
    this.fps = this.clock.fps;
    if (!Array.isArray(items) || items.length > 32) throw RangeError("Use up to 32 shots.");
    this.items = items.map((shot) => ({
      track: 0,
      gap: 0,
      opacity: 1,
      transparent: false,
      fadeIn: 0,
      fadeOut: 0,
      ...shot,
    }));
    for (const [index, shot] of this.items.entries()) {
      if (shot.eventSource !== undefined) {
        if (!shot.plate) throw Error("A source event needs a media layer.");
        BloodshotEvents.source(shot.eventSource, this.meta.events);
      }
      const { track, gap, opacity, transparent, fadeIn, fadeOut } = shot;
      if (
        !Number.isInteger(track) ||
        track < 0 ||
        track > this.tracks.length ||
        track >= 32 ||
        track < this.tracks.length - 1
      )
        throw RangeError("Group shots in up to 32 picture tracks, background first.");
      if (
        typeof transparent !== "boolean" ||
        !Number.isFinite(opacity) ||
        opacity < 0 ||
        opacity > 1
      )
        throw RangeError("Choose an opacity between 0% and 100% and a background mode.");
      if (![gap, fadeIn, fadeOut].every((n) => Number.isInteger(n) && n >= 0 && n <= 72000))
        throw RangeError("Use whole frames from 0 to 72,000 for gaps and fades.");
      const row = (this.tracks[track] ??= []);
      const { first, last, rate, transition, overlap, name } = shot;
      if (shot.plate) {
        if (!(shot.plate instanceof PlateClip) || shot.project) throw Error("Invalid plate shot.");
        this.plateGrade ??= shot.plate.settings.grade;
        if (this.plateGrade !== shot.plate.settings.grade)
          throw Error("Use one display transform for the film.");
      }
      const max = shot.plate?.maxFrame ?? shot.project?.state?.track?.lastFrame;
      if (
        !Number.isSafeInteger(max) ||
        !Number.isSafeInteger(first) ||
        !Number.isSafeInteger(last) ||
        first < 0 ||
        first > last ||
        last > max
      )
        throw RangeError("Choose an in frame and an out frame between 0 and " + max + ".");
      if (![0.25, 0.5, 1, 2, 4].includes(Math.abs(rate)) || typeof rate !== "number")
        throw RangeError("Invalid shot speed.");
      if (typeof name !== "string" || !name.trim() || name.length > 80)
        throw RangeError("Enter a shot name up to 80 characters.");
      if (
        !["cut", "dissolve", "wipe", "black"].includes(transition) ||
        !Number.isInteger(overlap) ||
        overlap < 1 ||
        overlap > 240
      )
        throw RangeError("Choose a transition lasting 1 to 240 frames.");
      shot.plate?.validate(shot);
      const length = Math.ceil((last - first + 1) / Math.abs(rate));
      const previous = row.at(-1);
      // Resolve transitions inside each track, then stack the resulting images.
      const mix =
        !previous || gap || transition === "cut"
          ? 0
          : Math.min(overlap, previous.length - previous.mix - 1, length - 1);
      const start = (previous?.end ?? 0) + gap - mix;
      const end = start + length;
      this.length = Math.max(this.length, end);
      if (this.length > 72000) throw RangeError("Trim the sequence to 72,000 frames or fewer.");
      const entry = { index, shot, start, end, length, mix };
      if (shot.plate?.settings.pin) entry.pin = shot.plate.pinWindow(shot);
      row.push(entry);
      this.entries.push(entry);
    }
    ShotSequence.checkAssets(this);
    // The maximum can only increase on a shot's first frame. Count both
    // sides of a transition, even when two clips share the same decoder.
    const media = this.entries.filter(({ shot }) => shot.plate);
    for (const { start } of media) {
      const pixels = media.reduce((n, entry) => {
        if (start < entry.start || start >= entry.end) return n;
        const { width, height, linear, composition } = entry.shot.plate.asset;
        return n + width * height * (linear || composition ? 4 : 1);
      }, 0);
      if (pixels > 33554432)
        throw Error(
          "Simultaneous plates exceed 128 MiB of decoded pixels. Reduce their source dimensions.",
        );
    }
  }

  // Rebind every use in a single revision. A shortened edit must still
  // cover all the parent clips, including reverse and held source clocks.
  withComposition(id, sequence) {
    const { compositions } = this.meta;
    if (!compositions || !Object.hasOwn(compositions, id)) throw Error("Unknown composition " + id);
    if (compositions[id] === sequence) return this;
    const asset = PlateAsset.composition(id, sequence);
    const items = this.items.map((shot) => {
      const plate = shot.plate;
      return plate?.asset.composition === id
        ? { ...shot, plate: new PlateClip(asset, plate.settings) }
        : shot;
    });
    return new ShotSequence(items, this.clock, {
      ...this.meta,
      compositions: { ...compositions, [id]: sequence },
    });
  }

  sample(center, time = center) {
    if (!Number.isInteger(center) || center < 0 || center >= this.length || !Number.isFinite(time))
      throw RangeError("Frame outside the sequence.");
    // Only the beginning of the entire film clamps pre-roll. At a locked
    // cut an effect on the incoming clip can still have negative local time.
    time = Math.max(0, time);
    const frame = this.meta.frame_locked ? center : time;
    const layers = [];
    const layer = ({ index, shot, start, end }, operation, amount = 0) => {
      const { rate, first, last } = shot;
      const elapsed = time - start;
      const clock = shot.plate?.settings.plate_clock;
      // The camera and generated artwork follow the shutter even when a
      // plate or model holds its pose. Slow editor trims hold the last key.
      const origin = rate < 0 ? last : first;
      const motion =
        Math.abs(rate) < 1 ? Math.min(elapsed, (last - first) / Math.abs(rate)) : elapsed;
      const cameraFrame = origin + motion * rate;
      const sourceFrame = clock
        ? clock.first + (cameraFrame * clock.speed[0]) / clock.speed[1]
        : cameraFrame;
      // Timestamped media can sample inside the final frame. Explicit
      // picture clocks instead receive the integer output index at every tap.
      const held = clock || this.meta.frame_locked;
      const position = held ? origin + (center - start) * rate : cameraFrame;
      const mediaFrame = rate === 1 && !held ? position : Math.max(first, Math.min(last, position));
      const fadeIn = shot.fadeIn ? Math.min(1, (frame - start) / shot.fadeIn) : 1;
      const fadeOut = shot.fadeOut ? Math.min(1, (end - frame) / shot.fadeOut) : 1;
      return {
        index,
        shot,
        elapsed,
        frame: mediaFrame,
        sourceFrame,
        cameraFrame,
        opacity: shot.opacity * fadeIn * fadeOut,
        operation,
        amount,
      };
    };
    let transition = "cut",
      mix = 0;
    for (const row of this.tracks) {
      const last = row.findLast((entry) => entry.start <= frame);
      if (!last || frame >= last.end) continue;
      if (frame >= last.start + last.mix) {
        layers.push(layer(last, "over"));
      } else {
        transition = last.shot.transition;
        mix =
          last.shot.nativeDissolve && transition === "dissolve"
            ? (frame - last.start) / last.mix
            : (frame - last.start + 1) / (last.mix + 1);
        layers.push(layer(this.entries[last.index - 1], "hold"), layer(last, transition, mix));
      }
    }
    return { frame: time, meta: this.meta, layers, transition, mix, grade: this.plateGrade };
  }
}

// Keep only the two most recently rendered scenes decoded. Project assets
// stay in their original file form in shared typed arrays until needed again.
class SequenceRenderer {
  #players = new Map();
  #reader;
  #mixer;
  #graphics;
  #plates = new PlatePool();
  #grade;

  constructor(prepare, output, gpu) {
    this.prepare = prepare;
    this.output = output;
    this.gpu = gpu;
  }

  clear() {
    this.#plates.clear();
    for (const { player } of this.#players.values()) player.free();
    this.#players.clear();
    this.#reader = null;
    this.#mixer?.free();
    this.#mixer = null;
    this.#graphics?.free();
    this.#graphics = null;
    this.output.width = 1;
    this.output.height = 1;
  }

  async resolveFrame(sequence, frame, current, preview = false) {
    const plan = FilmGraphics.plan(sequence, frame, preview);
    return this.#plates.prepare(plan, current);
  }

  #pose({ shot, frame, cameraFrame }, aspect, traceDevice) {
    const { project } = shot;
    let ready = this.#players.get(project);
    if (ready) this.#players.delete(project);
    else {
      if (this.#players.size === 2) {
        const oldest = this.#players.keys().next().value;
        this.#players.get(oldest).player.free();
        this.#players.delete(oldest);
      }
      ready = this.prepare(project);
      if (this.#grade) ready.player.defer_grade();
    }
    this.#players.set(project, ready);
    const { player, timeline, activeTrack } = ready;
    const view = activeTrack.sample(cameraFrame ?? frame) ?? project.state.camera;
    player.framing(
      view.panX / 100,
      view.panY / 100,
      (view.roll * Math.PI) / 180,
      activeTrack.turntable,
    );
    player.pose(timeline.phase(frame), aspect, view.yaw, view.pitch, view.zoom, view.ortho);
    if (traceDevice) {
      const studio = project.state.studio;
      traceDevice.bounces(studio.bounces);
      traceDevice.guiding(studio.guiding ?? 0);
      // One WebGPU surface is shared by all shots. Clear the previous
      // layer's photon pass for older projects and unlit cutaways.
      traceDevice.caustics(ViewerProject.webPhotons(studio.caustics), studio.causticRadius ?? 0);
      traceDevice.set_denoise(studio.denoise === true);
      if (!view.ortho) player.lens(view.aperture / 100, view.focus / 100);
    }
    return player;
  }

  job(plan, width, height, device, limit, flatten = false, sequence) {
    const { grade } = plan;
    const taps = plan.taps ?? [plan];
    let tap = 0,
      layers = taps[0].layers;
    if (this.#graphics?.sequence !== sequence) {
      this.#graphics?.free();
      this.#graphics = null;
      if (FilmGraphics.required(sequence)) this.#graphics = new FilmGraphics(sequence);
    }
    const graphics = this.#graphics;
    if (this.#grade !== grade) {
      if (!grade) this.#plates.clear();
      for (const { player } of this.#players.values()) player.free();
      this.#players.clear();
      this.#grade = grade;
    }
    const canvas = this.output;
    if (canvas.width !== width) canvas.width = width;
    if (canvas.height !== height) canvas.height = height;
    // Keep the CPU timeline on a software canvas. Switching its backing
    // store after frequent reads changes rounding of partially covered RGB
    // when the browser unpremultiplies a saved PNG.
    const output = canvas.getContext("2d", { alpha: true, willReadFrequently: !device });
    // No copy or readback for ordinary GPU cuts. Composite only when needed.
    const direct =
      !graphics &&
      !grade &&
      layers.length === 1 &&
      layers[0].opacity === 1 &&
      !layers[0].shot.transparent;
    const startTap = () => {
      const { frame, layers: sample } = taps[tap];
      layers = graphics.begin(width, height, frame, grade, sample);
    };
    if (!direct) {
      if (graphics) startTap();
      else {
        this.#mixer ??= new wasm_bindgen.FrameMixer();
        this.#mixer.begin(width, height);
        if (grade) this.#mixer.grade(grade);
      }
      if (device) {
        this.#reader ??= document
          .createElement("canvas")
          .getContext("2d", { willReadFrequently: true });
        if (this.#reader.canvas.width !== width) this.#reader.canvas.width = width;
        if (this.#reader.canvas.height !== height) this.#reader.canvas.height = height;
        this.#reader.globalCompositeOperation = "copy";
      }
    }
    let layer = 0,
      player,
      image,
      lastSamples = 0;
    const renderTap = () => {
      while (layer < layers.length) {
        const { shot, operation, amount, opacity } = layers[layer];
        if (graphics && shot.plate) {
          graphics.push(layers[layer++]);
          continue;
        }
        if (shot.plate) {
          const { position, scale, fit, plate_exposure, plate_rect = [] } = shot.plate.settings;
          const placement = Float32Array.of(
            ...position,
            scale,
            amount,
            opacity,
            plate_exposure,
            ...plate_rect,
          );
          const media = layers[layer].media;
          if (layers[layer].decode) this.#mixer.linear_plate(media, fit, placement, operation);
          else this.#mixer.plate(media, shot.plate.asset.width, fit, placement, operation);
          layer++;
          continue;
        }
        if (!player) {
          device?.transparent(shot.transparent);
          player = this.#pose(layers[layer], width / height, limit ? device : null);
        }
        if (device) {
          const samples = limit ? device.refine(player, width, height) : 0;
          if (!limit) device.capture(player, width, height);
          if (direct) {
            if (!limit || samples > lastSamples) output.drawImage(this.gpu, 0, 0);
            lastSamples = samples;
            return samples;
          }
          if (samples < limit) return Math.floor((layer * limit + samples) / layers.length);
          this.#reader.drawImage(this.gpu, 0, 0);
          const rendered = this.#reader.getImageData(0, 0, width, height);
          const bytes = new Uint8Array(
            rendered.data.buffer,
            rendered.data.byteOffset,
            rendered.data.byteLength,
          );
          if (graphics) graphics.mixer.capture(bytes, FilmGraphics.info(layers[layer]));
          else this.#mixer.capture(bytes, operation, amount, opacity);
        } else if (direct) {
          image = player.pixels(width, height);
        } else {
          if (graphics)
            graphics.mixer.render(player, shot.transparent, FilmGraphics.info(layers[layer]));
          else this.#mixer.render(player, shot.transparent, operation, amount, opacity);
        }
        player = null;
        layer++;
        if (limit && layer < layers.length) return Math.floor((layer * limit) / layers.length);
      }
      return null;
    };
    const step = () => {
      // A traced layer can require several animation ticks. Resume at the
      // same layer and shutter tap until its sample target is reached.
      for (;;) {
        const progress = renderTap();
        if (progress != null) return Math.floor((tap * limit + progress) / taps.length);
        graphics?.integrate(tap, taps.length);
        if (++tap === taps.length) break;
        layer = 0;
        startTap();
        if (limit) return Math.floor((tap * limit) / taps.length);
      }
      if (!direct) image = (graphics?.mixer ?? this.#mixer).finish(flatten);
      output.putImageData(image, 0, 0);
      return limit;
    };
    return {
      step,
      png: direct ? null : () => (graphics?.mixer ?? this.#mixer).png(),
      get pixels() {
        // Copy the Wasm view before the encoder can grow its memory.
        return image ? image.data.slice() : output.getImageData(0, 0, width, height).data;
      },
    };
  }
}

// A source remains editable while the sequence plays independent snapshots.
// Structural changes produce a fresh edit list so one-step undo is cheap.
class SequenceEditor {
  #parent;
  sequence = new ShotSequence();
  selected = 0;
  frame = 0;
  speed = "1";
  preview = false;
  #layersOpen = false;
  #buttons = [];
  #plateVersion = 0;
  #cursor;
  #previous;
  #fields = {
    shotName: "name",
    shotIn: "first",
    shotOut: "last",
    rate: "rate",
    transition: "transition",
    overlap: "overlap",
    opacity: "opacity",
    transparent: "transparent",
    fadeIn: "fadeIn",
    fadeOut: "fadeOut",
    gap: "gap",
  };

  constructor($, { source, load, switchView, notify }) {
    this.$ = $;
    this.switchView = switchView;
    this.notify = notify;
    this.sound = new SoundEditor($, this);
    this.cues = new CuePanel($, (frame) => this.jumpTo(frame));
    const ramp = new RampEditor($);
    $("editRamp").onclick = () => {
      try {
        const entry = this.sequence.entries[this.selected];
        this.jumpTo(this.frame);
        const chart = RampChart.available(this.sequence, entry);
        ramp.open(entry, this.frame, this.sound.track, chart, (shot, index, table) => {
          if (this.sequence.entries[this.selected] !== entry)
            throw Error("The selected shot has changed.");
          const sound =
            index < 0
              ? null
              : SpeedRamp.withSound(this.sound.track, index, table, entry.length, shot.first);
          const items = [...this.sequence.items];
          items[this.selected] = shot;
          return this.#commit(
            items,
            this.selected,
            this.sequence.clock,
            this.frame,
            true,
            chart && $("rampChartLink").checked
              ? RampChart.apply(items, this.sequence.meta, shot.plate)
              : this.sequence.meta,
            sound,
          );
        });
      } catch (error) {
        notify(error);
      }
    };
    $("editChild").onclick = () => this.#enterChild();
    $("returnToFilm").onclick = () => this.#leaveChild();
    const picker = (mode) => {
      $("plateFile").dataset.mode = mode;
      $("plateFile").click();
    };
    $("addPlate").onclick = () => picker("append");
    $("addSolid").onclick = () => this.addPlate(PlateAsset.solid(PlateAsset.color("#091225")));
    $("addTitle").onclick = async () => {
      const before = this.sequence;
      await this.addPlate(PlateAsset.solid([0, 0, 0, 0]), before.length ? "overlay" : "append", {
        type: "text",
        text: "Title",
        size: 64,
        color: "#FFFFFF",
        weight: "bold",
      });
      if (before !== this.sequence) $("titleText").select();
    };
    $("markers").onchange = () => {
      if ($("markers").value !== "") this.jumpTo(Number($("markers").value));
    };
    $("overlayPlate").onclick = () => picker("overlay");
    $("replacePlate").onclick = () => picker("replace");
    $("plateFile").onchange = (event) => {
      const file = event.target.files[0];
      event.target.value = "";
      if (file) this.addPlate(file, event.target.dataset.mode);
    };
    for (const id of [
      "plateScale",
      "plateX",
      "plateY",
      "plateFit",
      "plateOffset",
      "plateFps",
      "platePass",
      "plateExposure",
      "solidColor",
      "solidAlpha",
      "titleText",
      "titleSize",
      "titleColor",
      "titleSmooth",
      "sourceFirst",
      "sourceSpeed",
    ]) {
      $(id).onchange = () => this.#editPlate(false, id);
      if ($(id).tagName === "INPUT")
        $(id).onkeydown = (e) => {
          if (e.key === "Enter") $(id).blur();
        };
    }
    $("plateReset").onclick = () => this.#editPlate(true);
    $("plateGrade").onchange = () => {
      const grade = $("plateGrade").value;
      const items = this.sequence.items.map((shot) =>
        shot.plate
          ? {
              ...shot,
              plate: new PlateClip(shot.plate.asset, { ...shot.plate.settings, grade }),
            }
          : shot,
      );
      this.#commit(items, this.selected, this.sequence.clock, this.frame);
    };
    this.#placement();
    $("filmFps").onchange = () => {
      this.#commit(this.sequence.items, this.selected, $("filmFps").value, this.frame);
    };
    $("filmFps").onkeydown = (event) => {
      if (event.key === "Enter") $("filmFps").blur();
    };
    $("blurSettings").onclick = () => {
      $("studio").open = true;
      if ($("filmIO").hidden) $("filmToggle").click();
      $("shutterSamples").focus();
      $("shutterSamples").select();
    };
    for (const field of ["shutterSamples", "shutterAngle"]) {
      $(field).onchange = () => {
        const { sequence, selected, frame, preview } = this;
        this.#commit(sequence.items, selected, sequence.clock, frame, preview, {
          ...sequence.meta,
          shutter_samples: $("shutterSamples").valueAsNumber,
          shutter_deg: $("shutterAngle").valueAsNumber,
        });
      };
      $(field).onkeydown = (event) => {
        if (event.key === "Enter") $(field).blur();
      };
    }
    $("editSequence").onclick = () => {
      const open = $("editor").hidden;
      this.#open(open);
      if (!open && this.preview) this.#mode(false);
      else this.#paint();
    };
    $("sourceMode").onclick = () => this.#mode(false);
    $("programMode").onclick = () => this.#mode(true);
    $("layersToggle").onclick = () => {
      this.#layersOpen = !this.#layersOpen;
      this.#layersVisibility();
    };
    $("trackUp").onclick = () => this.#moveTrack(1);
    $("trackDown").onclick = () => this.#moveTrack(-1);
    $("addShot").onclick = () => add(false);
    $("overlayShot").onclick = () => add(true);
    const add = (overlay) => {
      try {
        const { tracks, items } = this.sequence;
        const selected = items[this.selected];
        const track = overlay ? tracks.length : (selected?.track ?? 0);
        const snapshot = this.preview ? selected : source();
        const { project, name, length } = snapshot;
        const shot = this.preview
          ? { ...selected, transition: "cut", nativeDissolve: false }
          : {
              project,
              name: name.slice(0, 80),
              first: 0,
              last: Math.min(71999, length - 1),
              rate: 1,
              transition: "cut",
              overlap: 12,
            };
        shot.track = track;
        shot.transparent = track > 0;
        shot.gap = overlay ? this.frame : 0;
        const position = tracks[track] ? tracks[track].at(-1).index + 1 : items.length;
        const next = [...items];
        next.splice(position, 0, shot);
        this.#commit(next, position);
      } catch (error) {
        notify(error);
      }
    };
    $("updateShot").onclick = () => {
      try {
        const { project, length } = source();
        const max = Math.min(length - 1, 71999);
        const shot = this.sequence.items[this.selected];
        const previous = shot.project.state;
        const sameClip =
          previous.scene === project.state.scene &&
          previous.gltfScene === project.state.gltfScene &&
          previous.clip === project.state.clip &&
          previous.model === project.state.model &&
          previous.track.lastFrame === project.state.track.lastFrame;
        this.#change(sameClip ? { project } : { project, first: 0, last: max });
      } catch (error) {
        notify(error);
      }
    };
    $("loadShot").onclick = () => {
      try {
        load(this.sequence.items[this.selected].project);
        notify("Editing the source. Choose Replace to update the selected shot.");
      } catch (error) {
        notify(error);
      }
    };
    $("undoShot").onclick = () => {
      const previous = this.#previous;
      this.#previous = null;
      this.sequence = previous.sequence;
      if (previous.sound && previous.linked === this.sound.track)
        this.sound.replaceTrack(previous.sound);
      this.selected = previous.selected;
      this.frame = previous.frame;
      this.#mode(this.preview);
    };
    $("leftShot").onclick = () => this.#move(-1);
    $("rightShot").onclick = () => this.#move(1);
    $("copyShot").onclick = () => {
      const items = [...this.sequence.items];
      const shot = items[this.selected];
      items.splice(this.selected + 1, 0, { ...shot, name: shot.name.slice(0, 75) + " copy" });
      this.#commit(items, this.selected + 1);
    };
    $("deleteShot").onclick = () => {
      const items = [...this.sequence.items];
      const [{ track }] = items.splice(this.selected, 1);
      if (this.sequence.tracks[track].length === 1)
        for (let i = this.selected; i < items.length; i++)
          items[i] = { ...items[i], track: items[i].track - 1 };
      this.#commit(items, Math.max(0, Math.min(items.length - 1, this.selected)));
    };
    for (const [id, field] of Object.entries(this.#fields)) {
      const input = $(id);
      input.onchange = () => {
        const value =
          field === "transparent"
            ? input.checked
            : field === "opacity"
              ? input.valueAsNumber / 100
              : ["name", "transition"].includes(field)
                ? input.value.trim()
                : input.type === "number"
                  ? input.valueAsNumber
                  : Number(input.value);
        this.#change({
          [field]: value,
          ...(field === "transition"
            ? { nativeDissolve: false, ...(value !== "cut" ? { gap: 0 } : {}) }
            : {}),
          ...(field === "gap" && value > 0 ? { transition: "cut", nativeDissolve: false } : {}),
        });
      };
      if (input.tagName === "INPUT")
        input.onkeydown = (event) => {
          if (event.key === "Enter") input.blur();
        };
    }
  }

  async addPlate(file, mode = "append", generator) {
    const version = ++this.#plateVersion;
    const source = this.sequence;
    try {
      if (file.size > 64 << 20) throw Error("Choose a plate file up to 64 MiB.");
      const asset =
        file instanceof PlateAsset
          ? file
          : await PlateAsset.open(file.name, new Uint8Array(await file.arrayBuffer()));
      if (version !== this.#plateVersion || source !== this.sequence) return;
      const { fps, items, tracks } = source;
      const selected = items[this.selected];
      const overlay = mode === "overlay";
      const replace = mode === "replace";
      const track = overlay ? tracks.length : (selected?.track ?? 0);
      const available = overlay ? Math.max(1, source.length - this.frame) : Math.round(fps * 4);
      const length = Math.min(
        72000,
        asset.video ? Math.max(1, Math.ceil(asset.duration * fps - 1e-6)) : available,
      );
      const grade =
        source.plateGrade ??
        (items.find((s) => s.project?.state.film?.grade)?.project.state.film.grade || "clip");
      const old = replace ? selected.plate.settings : {};
      if (old.pin) throw Error("Add a new shot instead of replacing a tracked plate.");
      const plate = new PlateClip(asset, {
        ...source.clock.fields(),
        length,
        grade,
        fit: old.fit,
        position: old.position,
        scale: old.scale,
        plate_exposure: old.plate_exposure,
        // Keep the compositing stack when replacing the underlying media.
        // Clocks, EXR channels and generator specifications belong to the old source.
        generator,
        plate_rect: old.plate_rect,
        plate_canvas: old.plate_canvas,
        effects: old.effects,
        transform: old.transform,
        blend: old.blend,
        fit_align: old.fit_align,
        parent: old.parent,
        matte_source: old.matte_source,
        matte_visible: old.matte_visible,
        track_matte: old.track_matte,
      });
      const shot = {
        rate: 1,
        transition: "cut",
        overlap: 12,
        gap: overlay ? this.frame : 0,
        ...(replace ? selected : {}),
        name: generator ? "Text" : asset.name.slice(0, 80),
        track,
        plate,
        first: 0,
        last: replace ? Math.min(length - 1, selected.last) : length - 1,
      };
      const position = replace
        ? this.selected
        : tracks[track]
          ? tracks[track].at(-1).index + 1
          : items.length;
      const next = [...items];
      next.splice(position, replace ? 1 : 0, shot);
      this.#open(true);
      this.#commit(next, position, source.clock, undefined, true);
    } catch (error) {
      this.notify(error);
    }
  }

  // The outline tracks the pointer immediately. Recompose once on release,
  // so even a high-resolution movie drag makes just one undoable edit.
  #placement() {
    const $ = this.$;
    const program = $("program");
    const outline = $("plateBounds");
    program.onwheel = program.ondblclick = (event) => event.stopPropagation();
    program.onpointerdown = (event) => {
      event.stopPropagation();
      const shot = this.sequence.items[this.selected];
      if (!event.isPrimary || event.button || !shot?.plate || !program.hasAttribute("data-place"))
        return;
      const { asset, settings } = shot.plate;
      const { position, fit, scale } = settings;
      const rect = program.getBoundingClientRect();
      const [left, top, w, h] = settings.plate_rect ?? [0, 0, 1, 1];
      const parent = program.parentElement.getBoundingClientRect();
      const [width, height] = settings.generator
        ? (settings.plate_canvas ?? this.sequence.meta.size ?? [rect.width, rect.height])
        : [asset.width, asset.height];
      const rx = (rect.width * w) / width,
        ry = (rect.height * h) / height;
      const factor = fit === "contain" ? Math.min(rx, ry) : Math.max(rx, ry);
      outline.style.width = rect.width * w * scale * (fit === "stretch" ? 1 : factor / rx) + "px";
      outline.style.height = rect.height * h * scale * (fit === "stretch" ? 1 : factor / ry) + "px";
      const move = (e) => {
        if (e.pointerId !== event.pointerId) return;
        const x = (100 * (position[0] + (e.clientX - event.clientX) / (rect.width * w))).toFixed(3);
        const y = (100 * (position[1] + (e.clientY - event.clientY) / (rect.height * h))).toFixed(
          3,
        );
        outline.style.left = rect.left - parent.left + rect.width * (left + (w * x) / 100) + "px";
        outline.style.top = rect.top - parent.top + rect.height * (top + (h * y) / 100) + "px";
        $("plateX").value = x;
        $("plateY").value = y;
      };
      const finish = (e) => {
        if (e.pointerId !== event.pointerId) return;
        program.onpointermove = program.onpointerup = program.onlostpointercapture = null;
        outline.hidden = true;
        if (
          e.type === "pointerup" &&
          this.sequence.items[this.selected] === shot &&
          (e.clientX !== event.clientX || e.clientY !== event.clientY)
        ) {
          move(e);
          this.#editPlate();
        } else this.#paint();
      };
      program.setPointerCapture(event.pointerId);
      program.onpointermove = move;
      program.onpointerup = program.onlostpointercapture = finish;
      move(event);
      outline.hidden = false;
    };
  }

  #editPlate(reset = false, field) {
    const $ = this.$;
    const shot = this.sequence.items[this.selected];
    try {
      const prev = shot.plate;
      let asset = prev.asset;
      if (field === "solidColor" || field === "solidAlpha") {
        const color =
          field === "solidColor" ? PlateAsset.color($("solidColor").value) : [...asset.solid];
        color[3] = field === "solidAlpha" ? $("solidAlpha").valueAsNumber / 100 : asset.solid[3];
        asset = PlateAsset.solid(color);
      }
      // Only write the changed control. Hidden fields and rounded UI values
      // must not alter an imported clock, placement or animation curve.
      const settings = { ...prev.settings };
      if (reset) {
        delete settings.plate_rect;
        settings.fit = asset.solid && !settings.generator ? "stretch" : "contain";
        settings.position = [0.5, 0.5];
        settings.scale = 1;
      } else if (["titleText", "titleSize", "titleColor", "titleSmooth"].includes(field)) {
        const title = { ...settings.generator };
        if (field === "titleText") title.text = $("titleText").value;
        if (field === "titleSize") title.size = $("titleSize").valueAsNumber;
        if (field === "titleSmooth") title.antialias = $("titleSmooth").checked;
        if (field === "titleColor")
          title.color = $("titleColor").value + (title.color?.slice(7) ?? "");
        settings.generator = title;
      } else if (field === "sourceFirst" || field === "sourceSpeed") {
        const clock = { ...settings.plate_clock };
        if (field === "sourceFirst") clock.first = $("sourceFirst").valueAsNumber;
        else clock.speed = Bloodshot.fraction($("sourceSpeed").value.trim());
        settings.plate_clock = clock;
      } else if (field === "plateFps") {
        delete settings.plate_rate;
        delete settings.plate_fps;
        Object.assign(settings, FrameRate.parse($("plateFps").value).fields("plate_"));
      } else if (field === "platePass") settings.exr_pass = $("platePass").value || undefined;
      else if (field === "plateExposure")
        settings.plate_exposure = $("plateExposure").valueAsNumber;
      else if (field === "plateOffset") settings.offset = $("plateOffset").valueAsNumber;
      else if (field === "plateScale") settings.scale = $("plateScale").valueAsNumber / 100;
      else if (field === "plateFit") settings.fit = $("plateFit").value;
      else if (field === "plateX" || field === "plateY" || !field) {
        settings.position = [...settings.position];
        if (field !== "plateY") settings.position[0] = $("plateX").valueAsNumber / 100;
        if (field !== "plateX") settings.position[1] = $("plateY").valueAsNumber / 100;
      }
      const plate = new PlateClip(asset, settings);
      const limit = plate.maxFrame;
      this.#change({ plate, last: Math.min(shot.last, limit) });
    } catch (error) {
      this.notify(error);
      this.#paint();
    }
  }

  #open(open) {
    this.$("editor").hidden = !open;
    this.$("editSequence").setAttribute("aria-expanded", String(open));
    document.body.toggleAttribute("data-editor", open);
  }

  get editingChild() {
    return !!this.#parent;
  }

  // Project and film downloads always include the containing sequence.
  // Still and movie exports use the timeline currently on screen.
  document() {
    if (!this.#parent)
      return { sequence: this.sequence, edit: this.state(), soundtrack: this.sound.track };
    const { sequence, id, edit, soundtrack } = this.#parent;
    return { sequence: sequence.withComposition(id, this.sequence), edit, soundtrack };
  }

  #enterChild() {
    const { shot, start, end } = this.sequence.entries[this.selected];
    const { composition: id, sequence } = shot.plate.asset;
    const parent = { ...this.document(), id, previous: this.#previous };
    const sample = this.sequence.sample(Math.min(end - 1, Math.max(start, this.frame)));
    const layer = sample.layers.find(({ index }) => index === this.selected);
    const frame = shot.plate.compositionFrame(layer.frame);
    const selected = sequence.sample(frame).layers.at(-1)?.index ?? 0;
    this.restore({ sequence, edit: { selected, frame, open: true, preview: true } }, parent);
  }

  #leaveChild() {
    const { sequence, edit, previous } = this.#parent;
    const film = this.document();
    const undo =
      sequence === film.sequence
        ? previous
        : { sequence, selected: edit.selected, frame: edit.frame };
    this.restore(film, undefined, undo);
  }

  restore({ sequence = new ShotSequence(), edit, soundtrack }, parent, undo) {
    this.#parent = parent;
    this.#plateVersion++;
    this.sequence = sequence;
    this.sound.restore(soundtrack, edit?.audio);
    this.#layersOpen =
      sequence.tracks.length > 1 ||
      sequence.items.some(
        (s) => s.gap || s.transparent || s.opacity !== 1 || s.fadeIn || s.fadeOut,
      );
    this.selected = edit?.selected ?? 0;
    this.frame = edit?.frame ?? 0;
    this.speed = edit?.speed ?? "1";
    this.#previous = undo;
    this.#open(Boolean(edit?.open));
    this.#mode(Boolean(edit?.preview));
  }

  state() {
    const { selected, frame, speed, preview } = this;
    return {
      selected,
      frame,
      speed,
      preview,
      open: !this.$("editor").hidden,
      ...this.sequence.clock.fields(),
      audio: this.sound.state(),
    };
  }

  sourceMode() {
    if (this.preview) this.#mode(false);
  }

  jumpTo(frame) {
    this.frame = Math.max(0, Math.min(frame, this.sequence.length - 1));
    this.#mode(true);
  }

  #mode(preview) {
    this.preview = Boolean(preview && this.sequence.length);
    const $ = this.$;
    $("program").hidden = $("programName").hidden = !this.preview;
    document.body.toggleAttribute("data-program", this.preview);
    this.#paint();
    this.switchView(this.preview);
  }

  #move(offset) {
    const items = [...this.sequence.items];
    const to = this.selected + offset;
    [items[this.selected], items[to]] = [items[to], items[this.selected]];
    this.#commit(items, to);
  }

  #moveTrack(offset) {
    const rows = [...this.sequence.tracks];
    const from = this.sequence.items[this.selected].track;
    const to = from + offset;
    [rows[from], rows[to]] = [rows[to], rows[from]];
    const ordered = rows.flat();
    const selected = ordered.findIndex((entry) => entry.index === this.selected);
    const items = rows.flatMap((row, track) => row.map(({ shot }) => ({ ...shot, track })));
    this.#commit(items, selected, this.sequence.clock, this.frame);
  }

  #layersVisibility() {
    const hasShots = Boolean(this.sequence.length);
    this.$("layersToggle").hidden = !hasShots;
    const open = this.#layersOpen && hasShots;
    this.$("layersToggle").setAttribute("aria-expanded", String(open));
    this.$("layerControls").hidden = !open;
  }

  #change(fields) {
    const items = [...this.sequence.items];
    items[this.selected] = { ...items[this.selected], ...fields };
    const keepTime = ["opacity", "transparent", "fadeIn", "fadeOut", "plate"].some(
      (field) => field in fields,
    );
    this.#commit(items, this.selected, this.sequence.clock, keepTime ? this.frame : undefined);
  }

  #commit(
    items,
    selected,
    clock = this.sequence.clock,
    frame,
    preview = this.preview,
    meta = this.sequence.meta,
    linked = null,
  ) {
    try {
      if (!items.length && this.sound.track.clips.length)
        throw Error("Remove the audio clips before deleting the last picture shot.");
      const next = new ShotSequence(
        items,
        typeof clock === "string" ? FrameRate.parse(clock) : clock,
        items.length ? meta : undefined,
      );
      // Validate the new revision before replacing the currently playable cut.
      if (this.#parent) this.#parent.sequence.withComposition(this.#parent.id, next);
      FilmGraphics.validate(next);
      this.#previous = { sequence: this.sequence, selected: this.selected, frame: this.frame };
      if (linked) {
        this.#previous.sound = this.sound.track;
        this.#previous.linked = linked;
        this.sound.replaceTrack(linked);
      }
      this.sequence = next;
      this.selected = selected;
      this.frame = Math.min(
        Math.max(0, next.length - 1),
        frame ?? next.entries[selected]?.start ?? 0,
      );
      this.#mode(preview);
      return true;
    } catch (error) {
      this.notify(error);
      this.#paint();
      return false;
    }
  }

  #paint() {
    const $ = this.$;
    this.sound.refresh();
    const entry = this.sequence.entries[this.selected];
    $("filmRate").hidden = !entry || this.editingChild;
    $("filmShutter").hidden = $("blurSettings").hidden = !entry;
    const { shutter_samples: samples = 1, shutter_deg: angle = 180 } = this.sequence.meta;
    const blurred = samples > 1 && angle > 0;
    $("shutterSamples").value = samples;
    $("shutterAngle").value = angle;
    $("blurSettings").toggleAttribute("data-active", blurred);
    $("blurSettings").dataset.label = blurred
      ? "Shutter · " + samples + "× " + angle + "°"
      : "Shutter";
    $("blurSettings").textContent = $("blurSettings").dataset.label;
    $("returnToFilm").hidden = !this.editingChild;
    $("childName").hidden = !this.editingChild;
    $("childName").textContent = this.#parent?.id ?? "";
    $("filmFps").value = this.sequence.clock.toString();
    const markers = $("markers");
    const stops = Object.entries(this.sequence.meta.markers ?? {}).sort((a, b) => a[1] - b[1]);
    markers.hidden = !stops.length;
    markers.replaceChildren(new Option("Markers", ""));
    for (const [name, frame] of stops) {
      const option = new Option(frame + " · " + name, String(frame));
      option.disabled = frame >= this.sequence.length;
      markers.append(option);
    }
    $("sourceMode").setAttribute("aria-pressed", String(!this.preview));
    $("programMode").setAttribute("aria-pressed", String(this.preview));
    $("programMode").disabled = !entry;
    $("addShot").hidden = this.preview || this.editingChild;
    const plate = entry?.shot.plate;
    const pinned = Boolean(entry?.pin);
    $("rate").disabled = pinned;
    $("rate").title = pinned ? "Pinned shots keep the authored tracking speed" : "";
    $("replacePlate").disabled = pinned;
    $("replacePlate").title = pinned
      ? "Add a new shot instead of replacing a tracked plate"
      : "Choose a different still or movie";
    $("editChild").hidden = plate?.asset.composition == null;
    $("updateShot").hidden = !entry || Boolean(plate) || this.preview;
    $("loadShot").hidden = !entry || Boolean(plate) || !this.preview;
    $("plateControls").hidden = !plate;
    $("transparent").parentElement.hidden = Boolean(plate);
    $("overlayPlate").disabled = this.sequence.items.length >= 32;
    if (plate) {
      const { fit, position, scale, offset } = plate.settings;
      const source = plate.settings.plate_clock;
      const ramp = plate.settings.plate_ramp;
      $("editRamp").hidden =
        pinned ||
        !plate.asset.video ||
        plate.asset.composition != null ||
        !!plate.timeline.keys.length;
      $("editRamp").toggleAttribute("data-active", !!ramp);
      $("editRamp").textContent = ramp ? "Ramp · " + ramp.keys.length + " keys" : "Speed ramp";
      $("sourceFirst").parentElement.hidden = $("sourceSpeed").parentElement.hidden =
        pinned || !source || !!ramp;
      if (source) {
        $("sourceFirst").value = source.first;
        $("sourceSpeed").value = source.speed[1] === 1 ? source.speed[0] : source.speed.join("/");
      }
      const solid = plate.asset.solid && !plate.settings.generator;
      const g = plate.settings.generator;
      const title = g?.type === "text";
      for (const key of ["titleText", "titleSize", "titleColor", "titleSmooth"])
        $(key).parentElement.hidden = !title;
      if (title) {
        $("titleText").value = g.text;
        $("titleSize").value = g.size ?? 64;
        $("titleColor").value = (g.color ?? "#ffffff").slice(0, 7);
        $("titleSmooth").checked = g.antialias ?? true;
      }
      $("solidColor").parentElement.hidden = $("solidAlpha").parentElement.hidden = !solid;
      if (solid) {
        $("solidColor").value = plate.asset.hex;
        $("solidAlpha").value = Number((100 * plate.asset.solid[3]).toFixed(5));
      }
      $("plateExposure").value = plate.settings.plate_exposure;
      $("plateGrade").value = plate.settings.grade;
      const pass = $("platePass");
      pass.parentElement.hidden = plate.asset.linear !== "exr";
      pass.replaceChildren();
      if (plate.asset.linear === "exr") {
        for (const [label, names] of [
          ["Color passes", plate.asset.groups],
          ["Single channels", plate.asset.channels],
        ]) {
          if (!names.length) continue;
          const group = document.createElement("optgroup");
          group.label = label;
          for (const name of names) group.append(new Option(name || "Default RGB", name));
          pass.append(group);
        }
        pass.value = plate.settings.exr_pass ?? "";
        pass.title = pass.selectedOptions[0]?.textContent ?? "";
      }
      $("plateFit").value = fit;
      $("plateX").value = Number((position[0] * 100).toFixed(6));
      $("plateY").value = Number((position[1] * 100).toFixed(6));
      $("plateScale").value = Number((scale * 100).toFixed(6));
      $("plateFps").value = plate.plateClock.toString();
      $("plateOffset").value = offset;
      $("plateFps").parentElement.hidden =
        pinned || !plate.asset.video || plate.asset.composition != null || !!ramp;
      $("plateOffset").parentElement.hidden = pinned || !plate.asset.video || !!ramp;
      $("plateSize").textContent = plate.settings.generator
        ? "Generated"
        : plate.asset.composition != null
          ? plate.asset.composition + " · " + plate.plateClock + " fps"
          : solid
            ? "Solid"
            : plate.asset.frames
              ? plate.asset.frames.length + " images"
              : plate.asset.width +
                "×" +
                plate.asset.height +
                (plate.asset.linear ? " · " + plate.asset.linear.toUpperCase() : "") +
                (plate.asset.video ? " · " + plate.asset.duration.toFixed(2) + " s" : "");
      if (pinned)
        $("plateSize").textContent += entry.pin.pictures ? " · Picture pin" : " · Tracked";
    }
    $("undoShot").disabled =
      !this.#previous || Boolean(this.sound.track.clips.length && !this.#previous.sequence.length);
    $("sequenceTime").value = entry
      ? (this.sequence.clock.seconds(this.sequence.length) / Number(this.speed)).toFixed(2) + " s"
      : "";
    const strip = $("strip");
    this.cues.bind(this.sequence);
    strip.replaceChildren();
    this.#buttons = [];
    this.#cursor = undefined;
    this.#layersVisibility();
    const { tracks } = this.sequence;
    const grid = tracks.length > 1 || this.sequence.items.some((s) => s.gap);
    strip.classList.toggle("stacked", grid);
    $("shotName").parentElement.hidden = !entry;
    if (!entry) {
      strip.textContent = "Choose a scene and clip, then add a shot to begin.";
      return;
    }
    const { shot, index } = entry;
    for (const [id, field] of Object.entries(this.#fields)) {
      if (field === "transparent") $(id).checked = shot[field];
      else
        $(id).value = field === "opacity" ? Number((shot.opacity * 100).toFixed(6)) : shot[field];
    }
    $("overlayShot").disabled =
      this.sequence.items.length >= 32 || (this.editingChild && !this.preview);
    $("overlayShot").title = this.preview
      ? "Copy selected shot to a transparent track at the playhead"
      : "Place the source on a new transparent track at the sequence playhead";
    $("trackNumber").value = "V" + (shot.track + 1);
    $("trackUp").disabled = shot.track === tracks.length - 1;
    $("trackDown").disabled = shot.track === 0;
    const first = entry === tracks[shot.track][0];
    $("shotOut").max = $("shotIn").max = shot.plate?.maxFrame ?? shot.project.state.track.lastFrame;
    $("transition").disabled = first;
    $("overlapLabel").hidden = first || shot.transition === "cut";
    $("leftShot").disabled = first;
    $("rightShot").disabled = entry === tracks[shot.track].at(-1);
    // Share the same frame boundaries across rows. Very short segments
    // expand to a clickable minimum without losing cross-track alignment.
    const breaks = [
      ...new Set([0, ...this.sequence.entries.flatMap(({ start, end }) => [start, end])]),
    ].sort((a, b) => a - b);
    if (grid) {
      strip.style.gridTemplateColumns =
        "30px " +
        breaks
          .slice(1)
          .map((end, i) => "minmax(50px," + (end - breaks[i]) + "fr)")
          .join(" ");
      for (const [track] of tracks.entries()) {
        const label = document.createElement("span");
        label.textContent = "V" + (track + 1);
        label.style.gridArea = tracks.length - track + " / 1";
        strip.append(label);
      }
      const head = document.createElement("i");
      head.style.gridRow = "1 / span " + tracks.length;
      head.setAttribute("aria-hidden", "true");
      strip.append(head);
      this.#cursor = { head, breaks };
    }
    for (const { shot, index, start, length, mix } of this.sequence.entries) {
      const button = document.createElement("button");
      if (shot.plate) button.dataset.plate = shot.plate.asset.video ? "movie" : "image";
      const detail = document.createElement("small");
      const title = document.createElement("strong");
      const mode =
        !index || shot.transition === "cut"
          ? ""
          : mix
            ? " · " + shot.transition + " " + mix + "f"
            : " · cut";
      title.textContent = index + 1 + "   " + shot.name;
      detail.textContent =
        length +
        "f  ·  " +
        shot.rate +
        "×" +
        mode +
        (shot.opacity < 1 ? " · " + Math.round(shot.opacity * 100) + "%" : "") +
        (shot.transparent ? " · α" : "");
      button.title =
        shot.name + " · frames " + start + "–" + (start + length - 1) + " · " + detail.textContent;
      button.append(title, detail);
      button.setAttribute("aria-pressed", String(index === this.selected));
      button.style.flexGrow = length;
      if (grid) {
        const next = this.sequence.entries[index + 1];
        const end =
          next?.shot.track === shot.track ? Math.min(start + length, next.start) : start + length;
        button.style.gridRow = tracks.length - shot.track;
        button.style.gridColumn = breaks.indexOf(start) + 2 + " / " + (breaks.indexOf(end) + 2);
      }
      button.onclick = () => {
        this.selected = index;
        this.frame = start;
        this.#mode(true);
      };
      strip.append(button);
      this.#buttons.push(button);
    }
    this.#buttons[index].scrollIntoView({ block: "nearest", inline: "nearest" });
  }

  show(frame, speed, playing) {
    this.sound.show(frame);
    this.cues.show(frame);
    const layers = this.sequence.sample(frame).layers;
    const $ = this.$;
    const shutter = $("blurSettings");
    const label =
      playing && shutter.hasAttribute("data-active")
        ? "Shutter · 1× preview"
        : shutter.dataset.label;
    if (label && shutter.textContent !== label) shutter.textContent = label;
    const place =
      !playing && layers.some(({ index, shot }) => index === this.selected && shot.plate);
    $("program").toggleAttribute("data-place", place);
    $("program").title = place ? "Drag to place the selected image or movie" : "";
    const labels = layers.map(
      ({ index, shot, operation }, i) =>
        (i === 0 ? "" : operation === "hold" || operation === "over" ? "  +  " : "  →  ") +
        (index + 1) +
        "  " +
        shot.name,
    );
    $("programName").value =
      (this.sequence.clock.seconds(frame) / speed).toFixed(2) +
      " s   ·   " +
      (layers.length > 3 ? layers.length + " layers" : labels.join("") || "Empty frame");
    $("sequenceTime").value =
      (this.sequence.clock.seconds(this.sequence.length) / speed).toFixed(2) + " s";
    for (const { index, start, length } of this.sequence.entries) {
      const button = this.#buttons[index];
      const active = frame >= start && frame < start + length;
      button.toggleAttribute("data-live", active);
      if (active && !this.#cursor)
        button.style.setProperty("--head", (100 * (frame - start + 0.5)) / length + "%");
    }
    // A single grid playhead also shows time in the gaps between clips.
    if (this.#cursor) {
      const { head, breaks } = this.#cursor;
      const index = breaks.findLastIndex((t) => t <= frame);
      const fraction = (frame - breaks[index] + 0.5) / (breaks[index + 1] - breaks[index]);
      head.style.gridColumn = String(index + 2);
      head.style.setProperty("--head", fraction * 100 + "%");
    }
  }
}
