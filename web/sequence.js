// Source bounds are inclusive. Program intervals are half-open so the
// same sample plan works for scrubbing, playback, PNG, GIF and WebM.
class ShotSequence {
  length = 0;
  entries = [];

  constructor(items = [], fps = 24) {
    if (!Number.isInteger(fps) || fps < 1 || fps > 240)
      throw RangeError("Choose a sequence frame rate from 1 to 240 fps.");
    this.fps = fps;
    if (!Array.isArray(items) || items.length > 32) throw RangeError("Use up to 32 shots.");
    this.items = items;
    for (const [index, shot] of items.entries()) {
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
      const previous = this.entries.at(-1);
      // Always leave a clean frame between two transitions. This bounds
      // simultaneous scene decoding and compositing to two layers.
      const mix =
        !previous || transition === "cut"
          ? 0
          : Math.min(overlap, previous.length - previous.mix - 1, length - 1);
      const start = this.length - mix;
      this.length = start + length;
      if (this.length > 72000) throw RangeError("Trim the sequence to 72,000 frames or fewer.");
      this.entries.push({ index, shot, start, length, mix });
    }
  }

  sample(frame) {
    if (!Number.isInteger(frame) || frame < 0 || frame >= this.length)
      throw RangeError("Frame outside the sequence.");
    const last = this.entries.findLast((entry) => entry.start <= frame);
    const layer = ({ index, shot, start }) => {
      const offset = Math.min(shot.last - shot.first, (frame - start) * Math.abs(shot.rate));
      return { index, shot, frame: shot.rate < 0 ? shot.last - offset : shot.first + offset };
    };
    const incoming = layer(last);
    if (frame >= last.start + last.mix) return { layers: [incoming], transition: "cut", mix: 0 };
    return {
      layers: [layer(this.entries[last.index - 1]), incoming],
      transition: last.shot.transition,
      mix:
        last.shot.nativeDissolve && last.shot.transition === "dissolve"
          ? (frame - last.start) / last.mix
          : (frame - last.start + 1) / (last.mix + 1),
    };
  }
}

// Keep only the two most recently rendered scenes decoded. Project assets
// stay in their original file form in shared typed arrays until needed again.
class SequenceRenderer {
  #players = new Map();
  #reader;

  constructor(prepare, output, gpu) {
    this.prepare = prepare;
    this.output = output;
    this.gpu = gpu;
  }

  clear() {
    for (const { player } of this.#players.values()) player.free();
    this.#players.clear();
    this.#reader = null;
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

  job({ layers, transition, mix }, width, height, device, limit) {
    const canvas = this.output;
    if (canvas.width !== width) canvas.width = width;
    if (canvas.height !== height) canvas.height = height;
    const output = canvas.getContext("2d", { alpha: false });
    if (device && layers.length > 1) {
      this.#reader ??= document
        .createElement("canvas")
        .getContext("2d", { willReadFrequently: true, alpha: false });
      if (this.#reader.canvas.width !== width) this.#reader.canvas.width = width;
      if (this.#reader.canvas.height !== height) this.#reader.canvas.height = height;
    }
    let layer = 0,
      player,
      image,
      lastSamples = 0;
    const bytes = (image) =>
      new Uint8Array(image.data.buffer, image.data.byteOffset, image.data.byteLength);
    const step = () => {
      while (layer < layers.length) {
        player ??= this.#pose(layers[layer], width / height, limit ? device : null);
        let rendered;
        if (device) {
          // Cuts can stay on the GPU all the way to the presentation
          // canvas or WebCodecs. Only transitions and GIF need CPU bytes.
          if (layers.length === 1) {
            if (limit) {
              const samples = device.refine(player, width, height);
              if (samples > lastSamples) output.drawImage(this.gpu, 0, 0);
              lastSamples = samples;
              return samples;
            }
            device.capture(player, width, height);
            output.drawImage(this.gpu, 0, 0);
            return 0;
          }
          if (limit) {
            const samples = device.refine(player, width, height);
            if (samples < limit) return Math.floor((layer * limit + samples) / layers.length);
          } else device.capture(player, width, height);
          this.#reader.drawImage(this.gpu, 0, 0);
          rendered = this.#reader.getImageData(0, 0, width, height);
        } else {
          rendered = player.pixels(width, height);
          // CPU pixels are a view into Wasm memory. Decoding a second
          // scene or allocating blend buffers may grow and detach it.
          if (layers.length > 1) rendered = new ImageData(rendered.data.slice(), width, height);
        }
        if (image) wasm_bindgen.blend_frames(bytes(image), bytes(rendered), width, transition, mix);
        else image = rendered;
        player = null;
        layer++;
        // Each layer has its own accumulation on the shared GPU surface.
        if (limit && layer < layers.length) return Math.floor(limit / layers.length);
      }
      output.putImageData(image, 0, 0);
      return limit;
    };
    return {
      step,
      get pixels() {
        if (!image) return output.getImageData(0, 0, width, height).data;
        return !device && layers.length === 1 ? image.data.slice() : image.data;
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
  #previous;
  #fields = {
    shotName: "name",
    shotIn: "first",
    shotOut: "last",
    rate: "rate",
    transition: "transition",
    overlap: "overlap",
  };

  constructor($, { source, load, switchView, notify }) {
    this.$ = $;
    this.switchView = switchView;
    this.notify = notify;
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
    $("addShot").onclick = () => {
      try {
        const { project, name, length } = source();
        const shot = {
          project,
          name: name.slice(0, 80),
          first: 0,
          last: Math.min(71999, length - 1),
          rate: 1,
          transition: "cut",
          overlap: 12,
        };
        this.#commit([...this.sequence.items, shot], this.sequence.items.length);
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
      items.splice(this.selected, 1);
      this.#commit(items, Math.max(0, Math.min(items.length - 1, this.selected)));
    };
    for (const [id, field] of Object.entries(this.#fields)) {
      const input = $(id);
      input.onchange = () => {
        const value = ["name", "transition"].includes(field)
          ? input.value.trim()
          : input.type === "number"
            ? input.valueAsNumber
            : Number(input.value);
        this.#change({
          [field]: value,
          ...(field === "transition" ? { nativeDissolve: false } : {}),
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

  restore({ sequence = new ShotSequence(), edit }) {
    this.sequence = sequence;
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
    };
  }

  sourceMode() {
    if (this.preview) this.#mode(false);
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

  #change(fields) {
    const items = [...this.sequence.items];
    items[this.selected] = { ...items[this.selected], ...fields };
    this.#commit(items, this.selected);
  }

  #commit(items, selected, fps = this.sequence.fps, frame) {
    try {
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
    const entry = this.sequence.entries[this.selected];
    $("filmRate").hidden = !entry;
    $("filmFps").value = this.sequence.fps;
    $("sourceMode").setAttribute("aria-pressed", String(!this.preview));
    $("programMode").setAttribute("aria-pressed", String(this.preview));
    $("programMode").disabled = !entry;
    $("addShot").hidden = this.preview;
    $("updateShot").hidden = !entry || this.preview;
    $("loadShot").hidden = !entry || !this.preview;
    $("undoShot").disabled = !this.#previous;
    $("sequenceTime").value = entry
      ? (this.sequence.length / this.sequence.fps / Number(this.speed)).toFixed(2) + " s"
      : "";
    const strip = $("strip");
    strip.replaceChildren();
    $("shotName").parentElement.hidden = !entry;
    if (!entry) {
      strip.textContent = "Choose a scene and clip, then add a shot to begin.";
      return;
    }
    const { shot, index } = entry;
    for (const [id, field] of Object.entries(this.#fields)) $(id).value = shot[field];
    $("shotOut").max = $("shotIn").max = shot.project.state.track.lastFrame;
    $("transition").disabled = index === 0;
    $("overlapLabel").hidden = index === 0 || shot.transition === "cut";
    $("leftShot").disabled = index === 0;
    $("rightShot").disabled = index === this.sequence.items.length - 1;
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
      detail.textContent = length + "f  ·  " + shot.rate + "×" + mode;
      button.title =
        shot.name + " · frames " + start + "–" + (start + length - 1) + " · " + detail.textContent;
      button.append(title, detail);
      button.setAttribute("aria-pressed", String(index === this.selected));
      button.style.flexGrow = length;
      button.onclick = () => {
        this.selected = index;
        this.frame = start;
        this.#mode(true);
      };
      strip.append(button);
    }
    strip.children[index].scrollIntoView({ block: "nearest", inline: "nearest" });
  }

  show(frame, speed) {
    const layers = this.sequence.sample(frame).layers;
    const $ = this.$;
    const labels = layers.map(({ index, shot }) => index + 1 + "  " + shot.name);
    $("programName").value =
      (frame / this.sequence.fps / speed).toFixed(2) + " s   ·   " + labels.join("  →  ");
    $("sequenceTime").value = (this.sequence.length / this.sequence.fps / speed).toFixed(2) + " s";
    for (const { index, start, length } of this.sequence.entries) {
      const button = $("strip").children[index];
      const active = frame >= start && frame < start + length;
      button.toggleAttribute("data-live", active);
      if (active) button.style.setProperty("--head", (100 * (frame - start + 0.5)) / length + "%");
    }
  }
}
