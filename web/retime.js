// Retiming never modifies media. Keep the draft apart from the live
// sequence until both the picture and its optional sound are valid.
class SpeedRamp {
  static speed(text) {
    const [n, d = 1] = text.split("/").map(Number);
    return n / d;
  }

  static reduce(n, d) {
    let a = n,
      b = d;
    while (b) [a, b] = [b, a % b];
    return [n / a, d / a];
  }

  // Convert decimal entry to the exact rational string expected by Bloodshot.
  static rational(input) {
    const text = input.trim();
    if (/^\d{1,9}(\/\d{1,9})?$/.test(text)) return text;
    if (!/^\d{0,2}\.\d{1,6}$/.test(text))
      throw Error("Use a speed from 1/16 to 16, such as 0.75 or 3/2.");
    const d = 10 ** text.split(".")[1].length;
    const n = Math.round(Number(text) * d);
    const [num, den] = SpeedRamp.reduce(n, d);
    return den === 1 ? String(num) : num + "/" + den;
  }

  // Inserting a point on an existing line must not shift its integrated
  // picture clock. Even a tiny rounding error at 1/3 can lose a whole frame.
  static interpolate(a, b, at) {
    if (a.hold || a.speed === b.speed) return a.speed;
    const [an, ad = 1n] = a.speed.split("/").map(BigInt);
    const [bn, bd = 1n] = b.speed.split("/").map(BigInt);
    const n = an * bd * BigInt(b.at - at) + bn * ad * BigInt(at - a.at);
    const d = ad * bd * BigInt(b.at - a.at);
    const [num, den] = SpeedRamp.reduce(n, d);
    if (den > 1000000n) return null;
    return den === 1n ? String(num) : num + "/" + den;
  }

  // A new curve spans the visible cut, before any separate editor rate.
  // Keep an authored curve's original domain and crop when editing it.
  static draft({ plate, first, last }) {
    const { length, plate_clock: clock, plate_ramp: ramp } = plate.settings;
    const source = clock?.first ?? 0;
    if (ramp)
      return {
        first,
        last,
        length,
        source,
        offset: ramp.offset ?? 0,
        keys: ramp.keys.map((key) => ({ ...key })),
      };
    const [n, d] = clock?.speed ?? [1, 1];
    const span = last - first + 1;
    // Advance Source in by whole pictures. Keep any fractional phase as a
    // curve offset, so trimming one frame at 1/2 still starts at 1/2.
    const [num, den] = SpeedRamp.reduce(Math.abs(n), d);
    const forward = n / d >= 1 / 16 && n / d <= 16;
    const offset = forward ? first % den : 0;
    const advance = forward ? Math.floor(first / den) * num : Math.floor((first * n) / d);
    const speed = forward ? (den === 1 ? String(num) : num + "/" + den) : "1";
    return {
      first: 0,
      last: span - 1,
      length: span,
      source: source + advance,
      offset,
      keys: [
        { at: 0, speed },
        { at: span + offset, speed },
      ],
    };
  }

  static clock(plate, spec, first, length = plate.settings.length) {
    const { n, d } = plate.clock;
    if (!Number.isInteger(first) || first < 0 || first > 0xffffffff)
      throw Error("Use a nonnegative whole source frame.");
    return wasm_bindgen.ramp_clock(JSON.stringify(spec), n, d, first, length);
  }

  static matchingSound(entry, soundtrack) {
    const { shot, start, length } = entry;
    const { plate } = shot;
    if (!soundtrack.clips.length || shot.rate !== 1) return -1;
    const { plate_ramp, plate_clock, offset } = plate.settings;
    const first = plate_clock?.first ?? 0;
    const [n, d] = plate_clock?.speed ?? [1, 1];
    const table = plate_ramp && SpeedRamp.clock(plate, plate_ramp, first);
    const seconds = (frame) =>
      table ? table[2 + frame * 2] : offset + plate.clock.seconds(first + (frame * n) / d);
    const matches = [];
    for (const [i, clip] of soundtrack.clips.entries()) {
      if (
        clip.start !== start ||
        clip.end !== start + length ||
        clip.audio_offset_samples !== undefined ||
        clip.offset ||
        !clip.asset.movie ||
        (clip.asset.movie !== plate.asset && clip.asset.movie?.bytes !== plate.asset.bytes)
      )
        continue;
      if (clip.keys.length !== (table ? length + 1 : 2)) continue;
      if (clip.keys.every(([at, time]) => Math.abs(time - seconds(shot.first + at)) < 1e-9))
        matches.push(i);
    }
    return matches.length === 1 ? matches[0] : -1;
  }

  static withSound(soundtrack, index, table, length, first = 0) {
    const keys = Array.from({ length: length + 1 }, (_, i) => [i, table[2 + (first + i) * 2]]);
    return new Soundtrack(
      soundtrack.clips.map((clip, i) => (i === index ? { ...clip, keys } : clip)),
    );
  }
}

// In the speed study the chart is itself a set of portable picture
// layers. Regenerate those regular paths and animation keys at edit
// time so a native renderer can draw the graph without editor state.
class RampChart {
  static available(sequence, entry) {
    const { items, meta } = sequence;
    const find = (name, type) =>
      items.filter((s) => s.name === name && s.plate?.settings.generator?.type === type).length ===
      1;
    return (
      entry.start === 0 &&
      entry.shot.first === 0 &&
      entry.shot.rate === 1 &&
      entry.shot.name === "assembly" &&
      entry.length === sequence.length &&
      meta.groups?.speed?.parent === "cursor" &&
      find("curve", "path") &&
      find("chartFill", "path") &&
      find("levels", "text") &&
      find("bounds", "text")
    );
  }

  static apply(items, meta, plate) {
    const {
      length,
      plate_ramp: { offset = 0, keys },
    } = plate.settings;
    // Evaluate exact viewport endpoints, including trims through a hold.
    const value = (key) => SpeedRamp.speed(key.speed);
    const boundary = (t) => {
      const i = keys.findLastIndex((k) => k.at <= t);
      const a = keys[i],
        b = keys[i + 1];
      const v =
        !b || a.hold ? value(a) : value(a) + ((value(b) - value(a)) * (t - a.at)) / (b.at - a.at);
      return { at: t - offset, v, hold: a.hold };
    };
    const points = [
      boundary(offset),
      ...keys
        .filter((k) => k.at > offset && k.at < offset + length)
        .map((k) => ({ at: k.at - offset, v: value(k), hold: k.hold })),
      boundary(offset + length),
    ];
    const rates = points.map((p) => p.v);
    const high = Math.max(...rates),
      low = Math.min(...rates);
    const ceiling = 2 * Math.max(1, Math.ceil(high / 2));
    const commands = [],
      ty = [];
    for (const [i, { at, v, hold }] of points.entries()) {
      const x = 2 + (288 * at) / length;
      const y = 128 * (1 - v / ceiling);
      if (points[i - 1]?.hold) commands.push(["L", x, ty[i - 1].value + 2]);
      commands.push([i ? "L" : "M", x, y + 2]);
      ty.push({ at, value: y, ...(hold ? { ease: "hold" } : {}) });
    }

    const label = (n) => Number(n.toFixed(3)) + "×";
    const changes = new Map([
      ["curve", { commands }],
      ["chartFill", { commands: [...commands, ["L", 290, 130], ["L", 2, 130], ["Z"]] }],
      ["bounds", { text: low === high ? label(high) : label(low) + " – " + label(high) }],
      ["levels", { text: [ceiling, ceiling / 2, 0].map(label).join("\n") }],
    ]);
    for (const [i, shot] of items.entries()) {
      if (!changes.has(shot.name) || !shot.plate?.settings.generator) continue;
      const { settings, asset } = shot.plate;
      const generator = { ...settings.generator, ...changes.get(shot.name) };
      items[i] = { ...shot, plate: new PlateClip(asset, { ...settings, generator }) };
    }
    const { groups } = meta,
      { speed } = groups;
    return {
      ...meta,
      groups: { ...groups, speed: { ...speed, transform: { ...speed.transform, ty } } },
    };
  }
}

class RampEditor {
  constructor($) {
    this.$ = $;
    const dialog = (this.dialog = $("rampDialog"));
    $("rampCancel").onclick = () => dialog.close();
    dialog.onclose = () => {
      this.shot = this.apply = this.drag = null;
    };
    $("rampKey").onchange = () => this.select(Number($("rampKey").value));
    $("rampAdd").onclick = () => this.insert();
    $("rampDelete").onclick = () => {
      this.keys.splice(this.index, 1);
      this.select(this.index - 1);
    };
    $("rampClear").onclick = () => {
      this.keys = [
        { at: 0, speed: "1" },
        { at: this.length, speed: "1" },
      ];
      $("rampOffset").value = 0;
      this.select(0);
    };
    for (const id of ["rampSpeed", "rampAt", "rampEase", "rampFirst", "rampOffset"])
      $(id).oninput = () => this.update();
    $("rampForm").onsubmit = (e) => {
      e.preventDefault();
      this.update(true);
    };
    this.canvas = $("rampChart");
    this.bindChart();
    new ResizeObserver(() => {
      if (dialog.open && this.shot) this.draw();
    }).observe(this.canvas);
  }

  open(entry, frame, sound, chart, apply) {
    const $ = this.$;
    const { plate, rate } = entry.shot;
    if (plate.timeline.keys.length) throw Error("Use a plate without existing time remap keys.");
    if (plate.settings.offset)
      throw Error(
        "Clear the plate offset before creating a ramp. Use Source in to set a starting frame.",
      );
    const { length, first, last, source, offset, keys } = SpeedRamp.draft(entry.shot);
    this.shot = { ...entry.shot, first, last };
    this.length = length;
    this.keys = keys;
    this.apply = apply;
    this.cursor = Math.min(
      last,
      Math.max(first, (rate < 0 ? last : first) + Math.max(0, frame - entry.start) * rate),
    );
    $("rampSource").textContent = entry.shot.name;
    $("rampDuration").textContent = length + " frames · " + plate.clock + " fps";
    $("rampFirst").value = source;
    $("rampOffset").value = offset;
    this.soundIndex = SpeedRamp.matchingSound(entry, sound);
    $("rampLink").hidden = this.soundIndex < 0;
    $("rampSound").checked = this.soundIndex >= 0;
    $("rampArtwork").hidden = !chart;
    $("rampChartLink").checked = chart;
    this.dialog.showModal();
    this.select(this.keys.findLastIndex((k) => k.at <= this.cursor + offset));
  }

  select(i) {
    this.index = Math.max(0, Math.min(i, this.keys.length - 1));
    const $ = this.$,
      key = this.keys[this.index];
    $("rampKey").replaceChildren(
      ...this.keys.map((_, j) => new Option(j + 1 + " / " + this.keys.length, j)),
    );
    $("rampKey").value = this.index;
    $("rampAt").value = key.at;
    $("rampAt").disabled = this.index === 0;
    $("rampSpeed").value = key.speed;
    $("rampEase").value = key.hold ? "hold" : "linear";
    $("rampEase").disabled = this.index === this.keys.length - 1;
    $("rampDelete").disabled = this.index === 0 || this.index === this.keys.length - 1;
    this.update();
  }

  insert(frame, value) {
    if (this.keys.length >= 256) return;
    let i = this.keys.findIndex((k) => k.at > frame);
    if (frame === undefined) {
      i = Math.min(this.index + 1, this.keys.length - 1);
      if (this.keys[i].at - this.keys[i - 1].at < 2)
        i = this.keys.findIndex((k, j) => j > 0 && k.at - this.keys[j - 1].at > 1);
      if (i < 1) return;
      frame = Math.floor((this.keys[i - 1].at + this.keys[i].at) / 2);
    }
    if (i < 1 || frame <= this.keys[i - 1].at) return;
    const prev = this.keys[i - 1],
      next = this.keys[i];
    const speed =
      value === undefined
        ? SpeedRamp.interpolate(prev, next, frame)
        : SpeedRamp.rational(String(value));
    if (speed === null) {
      this.$("rampStatus").textContent =
        "The exact speed here exceeds the fraction limit. Double-click to choose a speed.";
      return;
    }
    this.keys.splice(i, 0, {
      at: frame,
      speed,
      ...(prev.hold ? { hold: true } : {}),
    });
    this.select(i);
  }

  update(apply = false) {
    const $ = this.$;
    const key = this.keys[this.index],
      { plate } = this.shot;
    const first = $("rampFirst").valueAsNumber,
      offset = $("rampOffset").valueAsNumber;
    let error = false;
    try {
      const speed = SpeedRamp.rational($("rampSpeed").value);
      if (!(SpeedRamp.speed(speed) >= 1 / 16 && SpeedRamp.speed(speed) <= 16))
        throw Error("Use a speed between 1/16 and 16.");
      const at = $("rampAt").valueAsNumber;
      if (
        !Number.isInteger(at) ||
        at < 0 ||
        at > 2147483647 ||
        at <= this.keys[this.index - 1]?.at ||
        at >= this.keys[this.index + 1]?.at
      )
        throw Error("Use a whole frame between the neighboring keys.");
      key.at = at;
      key.speed = speed;
      if ($("rampEase").value === "hold") key.hold = true;
      else delete key.hold;
      const linked = this.soundIndex >= 0 && $("rampSound").checked;
      const spec = { keys: this.keys.map((k) => ({ ...k })), offset };
      if (linked || (this.soundIndex < 0 && plate.settings.plate_ramp?.sound))
        spec.sound = "varispeed";
      const table = SpeedRamp.clock(plate, spec, first, this.length);
      const count = plate.asset.frames?.length ?? MovieClock.frames(plate.asset, plate.clock);
      const current = Math.min(this.length - 1, Math.max(0, Math.floor(this.cursor)));
      $("rampReadout").textContent = "Frame " + current + " → Picture " + table[1 + current * 2];
      if (table[0] > count)
        throw Error(
          "The curve needs " +
            table[0] +
            " pictures. This source has " +
            count +
            ". Lower a speed or shorten the curve.",
        );
      $("rampStatus").textContent =
        "Source pictures " +
        table[1] +
        "–" +
        table.at(-4) +
        " of " +
        count +
        " · " +
        this.keys.length +
        " keys";
      if (apply) {
        const clock = { first, speed: [1, 1], rate: [plate.clock.n, plate.clock.d] };
        const next = new PlateClip(plate.asset, {
          ...plate.settings,
          length: this.length,
          plate_clock: clock,
          plate_ramp: spec,
        });
        if (this.apply({ ...this.shot, plate: next }, linked ? this.soundIndex : -1, table))
          this.dialog.close();
        else throw Error("Could not apply this ramp. Check the clip bounds.");
      }
    } catch (e) {
      error = true;
      $("rampStatus").textContent = e.message ?? String(e);
    }
    $("rampStatus").toggleAttribute("data-error", error);
    $("rampAdd").disabled = this.keys.length >= 256 || this.keys.at(-1).at < this.keys.length;
    $("rampApply").disabled = error;
    if (this.dialog.open) this.draw();
  }

  bindChart() {
    const canvas = this.canvas;
    const point = (e) => {
      const r = canvas.getBoundingClientRect();
      const px = e.clientX - r.left,
        py = e.clientY - r.top;
      const { left, bottom, w, h, max, end } = this.view;
      const frame = Math.round(((px - left) * end) / w);
      const value = Math.max(
        1 / 16,
        Math.min(16, Math.round((((bottom - py) * max) / h) * 20) / 20),
      );
      return { frame, value, px, py };
    };
    canvas.ondblclick = (e) => {
      const { frame, value } = point(e);
      this.insert(frame, value);
    };
    canvas.onpointerdown = (e) => {
      const { px, py } = point(e);
      let best = 16,
        selected = -1;
      this.points.forEach(([x, y], i) => {
        const d = Math.hypot(x - px, y - py);
        if (d < best) {
          best = d;
          selected = i;
        }
      });
      if (selected < 0) return;
      this.select(selected);
      this.drag = { pointer: e.pointerId, px, py, view: this.view };
      canvas.setPointerCapture(e.pointerId);
    };
    canvas.onpointermove = (e) => {
      if (!this.drag || e.pointerId !== this.drag.pointer) return;
      const { frame, value, px, py } = point(e);
      if (Math.hypot(px - this.drag.px, py - this.drag.py) < 3) return;
      const i = this.index;
      if (i > 0 && i < this.keys.length - 1)
        this.$("rampAt").value = Math.max(
          this.keys[i - 1].at + 1,
          Math.min(frame, this.keys[i + 1].at - 1),
        );
      this.$("rampSpeed").value = String(value);
      this.update();
    };
    canvas.onlostpointercapture = () => {
      this.drag = null;
      if (this.dialog.open) this.draw();
    };
  }

  draw() {
    const canvas = this.canvas,
      scale = devicePixelRatio || 1;
    const width = canvas.clientWidth,
      height = canvas.clientHeight;
    canvas.width = width * scale;
    canvas.height = height * scale;
    const ctx = canvas.getContext("2d");
    ctx.scale(scale, scale);
    const values = this.keys.map((k) => SpeedRamp.speed(k.speed));
    const left = 45,
      w = width - left - 20,
      bottom = height - 28,
      h = bottom - 16;
    const end = this.keys.at(-1).at;
    const max = this.drag?.view.max ?? Math.ceil(Math.max(1, ...values) * 2.2) / 2;
    this.view = { left, bottom, w, h, max, end };
    const x = (t) => left + (t * w) / end,
      y = (v) => bottom - (v * h) / max;
    const line = (a, b, c, d, color) => {
      ctx.beginPath();
      ctx.moveTo(a, b);
      ctx.lineTo(c, d);
      ctx.strokeStyle = color;
      ctx.stroke();
    };
    ctx.font = "11px Consolas, monospace";
    ctx.textAlign = "right";
    const step = max <= 2 ? 0.5 : Math.ceil(max / 5);
    for (let v = 0; v <= max; v += step) {
      line(left, y(v), left + w, y(v), v === 1 ? "#526681" : "#283244");
      ctx.fillStyle = "#98a9be";
      ctx.fillText(v + "×", left - 9, y(v) + 4);
    }
    ctx.textAlign = "center";
    const divisions = Math.min(width > 500 ? 6 : 3, end);
    for (let i = 0; i <= divisions; i++) {
      const t = Math.round((end * i) / divisions);
      line(x(t), y(0), x(t), y(max), "#212c3c");
      ctx.fillStyle = "#98a9be";
      ctx.fillText(t, x(t), bottom + 18);
    }

    const offset = this.$("rampOffset").valueAsNumber || 0;
    ctx.fillStyle = "#0008";
    ctx.fillRect(left, y(max), x(offset) - left, h);
    if (offset + this.length < end)
      ctx.fillRect(x(offset + this.length), y(max), x(end) - x(offset + this.length), h);
    const marker = x(Math.min(end, offset + Math.max(0, this.cursor)));
    line(marker, y(0), marker, y(max), "#e2e8f2");
    this.points = this.keys.map((k, i) => [x(k.at), y(values[i])]);
    ctx.beginPath();
    for (const [i, [px, py]] of this.points.entries()) {
      if (i && this.keys[i - 1].hold) ctx.lineTo(px, this.points[i - 1][1]);
      ctx.lineTo(px, py);
    }
    ctx.lineWidth = 2;
    ctx.strokeStyle = "#ff8261";
    ctx.stroke();
    ctx.lineTo(x(end), y(0));
    ctx.lineTo(x(0), y(0));
    ctx.closePath();
    const fill = ctx.createLinearGradient(0, 0, 0, bottom);
    fill.addColorStop(0, "#ff64365c");
    fill.addColorStop(1, "#ff643609");
    ctx.fillStyle = fill;
    ctx.fill();
    for (const [i, [px, py]] of this.points.entries()) {
      ctx.beginPath();
      ctx.arc(px, py, this.index === i ? 6 : 4, 0, Math.PI * 2);
      ctx.fillStyle = this.index === i ? "#fff" : "#141b28";
      ctx.fill();
      ctx.stroke();
    }
  }
}
