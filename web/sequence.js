// Source bounds are inclusive. Program intervals are half-open so the
// same sample plan works for scrubbing, playback, PNG, GIF and WebM.
class ShotSequence {
  length = 0;
  entries = [];
  tracks = [];

  constructor(items = [], fps = 24) {
    if (!Number.isInteger(fps) || fps < 1 || fps > 240)
      throw RangeError("Choose a sequence frame rate from 1 to 240 fps.");
    this.fps = fps;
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
      const { track, gap, opacity, transparent, fadeIn, fadeOut } = shot;
      if (
        !Number.isInteger(track) ||
        track < 0 ||
        track > this.tracks.length ||
        track > 7 ||
        track < this.tracks.length - 1
      )
        throw RangeError("Group shots in up to eight picture tracks, background first.");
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
      const max = shot.project?.state?.track?.lastFrame;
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
      row.push(entry);
      this.entries.push(entry);
    }
  }

  sample(frame) {
    if (!Number.isInteger(frame) || frame < 0 || frame >= this.length)
      throw RangeError("Frame outside the sequence.");
    const layers = [];
    const layer = ({ index, shot, start, end }, operation, amount = 0) => {
      const elapsed = frame - start;
      const offset = Math.min(shot.last - shot.first, elapsed * Math.abs(shot.rate));
      const fadeIn = shot.fadeIn ? Math.min(1, elapsed / shot.fadeIn) : 1;
      const fadeOut = shot.fadeOut ? Math.min(1, (end - frame) / shot.fadeOut) : 1;
      return {
        index,
        shot,
        frame: shot.rate < 0 ? shot.last - offset : shot.first + offset,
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
    return { layers, transition, mix };
  }
}

// Keep only the two most recently rendered scenes decoded. Project assets
// stay in their original file form in shared typed arrays until needed again.
class SequenceRenderer {
  #players = new Map();
  #reader;
  #mixer;

  constructor(prepare, output, gpu) {
    this.prepare = prepare;
    this.output = output;
    this.gpu = gpu;
  }

  clear() {
    for (const { player } of this.#players.values()) player.free();
    this.#players.clear();
    this.#reader = null;
    this.#mixer?.free();
    this.#mixer = null;
    this.output.width = 1;
    this.output.height = 1;
  }

  #pose({ shot, frame }, aspect, traceDevice) {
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
    }
    this.#players.set(project, ready);
    const { player, timeline, activeTrack } = ready;
    const view = activeTrack.sample(frame) ?? project.state.camera;
    player.framing(
      view.panX / 100,
      view.panY / 100,
      (view.roll * Math.PI) / 180,
      activeTrack.turntable,
    );
    player.pose(timeline.phase(frame), aspect, view.yaw, view.pitch, view.zoom, view.ortho);
    if (traceDevice) {
      traceDevice.bounces(project.state.studio.bounces);
      if (!view.ortho) player.lens(view.aperture / 100, view.focus / 100);
    }
    return player;
  }

  job({ layers }, width, height, device, limit, flatten = false) {
    const canvas = this.output;
    if (canvas.width !== width) canvas.width = width;
    if (canvas.height !== height) canvas.height = height;
    // Keep the CPU timeline on a software canvas. Switching its backing
    // store after frequent reads changes rounding of partially covered RGB
    // when the browser unpremultiplies a saved PNG.
    const output = canvas.getContext("2d", { alpha: true, willReadFrequently: !device });
    // No copy or readback for ordinary GPU cuts. Composite only when needed.
    const direct = layers.length === 1 && layers[0].opacity === 1 && !layers[0].shot.transparent;
    if (!direct) {
      this.#mixer ??= new wasm_bindgen.FrameMixer();
      this.#mixer.begin(width, height);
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
    const step = () => {
      while (layer < layers.length) {
        const { shot, operation, amount, opacity } = layers[layer];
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
          this.#mixer.capture(bytes, operation, amount, opacity);
        } else if (direct) {
          image = player.pixels(width, height);
        } else {
          this.#mixer.render(player, shot.transparent, operation, amount, opacity);
        }
        player = null;
        layer++;
        if (limit && layer < layers.length) return Math.floor((layer * limit) / layers.length);
      }
      if (!direct) image = this.#mixer.finish(flatten);
      output.putImageData(image, 0, 0);
      return limit;
    };
    return {
      step,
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
  sequence = new ShotSequence();
  selected = 0;
  frame = 0;
  speed = "1";
  preview = false;
  #layersOpen = false;
  #buttons = [];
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
    $("filmFps").onchange = () => {
      this.#commit(this.sequence.items, this.selected, $("filmFps").valueAsNumber, this.frame);
    };
    $("filmFps").onkeydown = (event) => {
      if (event.key === "Enter") $("filmFps").blur();
    };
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

  #open(open) {
    this.$("editor").hidden = !open;
    this.$("editSequence").setAttribute("aria-expanded", String(open));
    document.body.toggleAttribute("data-editor", open);
  }

  restore({ sequence = new ShotSequence(), edit, soundtrack }) {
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
    this.#previous = null;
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
      fps: this.sequence.fps,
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
    this.#commit(items, selected, this.sequence.fps, this.frame);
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
    const keepTime = ["opacity", "transparent", "fadeIn", "fadeOut"].some(
      (field) => field in fields,
    );
    this.#commit(items, this.selected, this.sequence.fps, keepTime ? this.frame : undefined);
  }

  #commit(items, selected, fps = this.sequence.fps, frame) {
    try {
      if (!items.length && this.sound.track.clips.length)
        throw Error("Remove the audio clips before deleting the last picture shot.");
      const next = new ShotSequence(items, fps);
      this.#previous = { sequence: this.sequence, selected: this.selected, frame: this.frame };
      this.sequence = next;
      this.selected = selected;
      this.frame = frame ?? next.entries[selected]?.start ?? 0;
      this.#mode(this.preview);
    } catch (error) {
      this.notify(error);
      this.#paint();
    }
  }

  #paint() {
    const $ = this.$;
    this.sound.refresh();
    const entry = this.sequence.entries[this.selected];
    $("filmRate").hidden = !entry;
    $("filmFps").value = this.sequence.fps;
    $("sourceMode").setAttribute("aria-pressed", String(!this.preview));
    $("programMode").setAttribute("aria-pressed", String(this.preview));
    $("programMode").disabled = !entry;
    $("addShot").hidden = this.preview;
    $("updateShot").hidden = !entry || this.preview;
    $("loadShot").hidden = !entry || !this.preview;
    $("undoShot").disabled =
      !this.#previous || Boolean(this.sound.track.clips.length && !this.#previous.sequence.length);
    $("sequenceTime").value = entry
      ? (this.sequence.length / this.sequence.fps / Number(this.speed)).toFixed(2) + " s"
      : "";
    const strip = $("strip");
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
    $("overlayShot").disabled = tracks.length >= 8 || this.sequence.items.length >= 32;
    $("overlayShot").title = this.preview
      ? "Copy selected shot to a transparent track at the playhead"
      : "Place the source on a new transparent track at the sequence playhead";
    $("trackNumber").value = "V" + (shot.track + 1);
    $("trackUp").disabled = shot.track === tracks.length - 1;
    $("trackDown").disabled = shot.track === 0;
    const first = entry === tracks[shot.track][0];
    $("shotOut").max = $("shotIn").max = shot.project.state.track.lastFrame;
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

  show(frame, speed) {
    this.sound.show(frame);
    const layers = this.sequence.sample(frame).layers;
    const $ = this.$;
    const labels = layers.map(
      ({ index, shot, operation }, i) =>
        (i === 0 ? "" : operation === "hold" || operation === "over" ? "  +  " : "  →  ") +
        (index + 1) +
        "  " +
        shot.name,
    );
    $("programName").value =
      (frame / this.sequence.fps / speed).toFixed(2) +
      " s   ·   " +
      (labels.join("") || "Empty frame");
    $("sequenceTime").value = (this.sequence.length / this.sequence.fps / speed).toFixed(2) + " s";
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
