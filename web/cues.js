// Source events are immutable. Every edit resolves them again against
// the displayed pictures, including repeated frames and linked clips.
class CuePanel {
  #sequence;
  #events = [];
  #visible = [];
  #index = -1;
  #frame = 0;

  constructor($, onSeek) {
    this.$ = $;
    this.onSeek = onSeek;
    const panel = $("cuePanel");
    panel.innerHTML = `
      <div id="cueError" role="alert" hidden></div>
      <div class="cueLine">
        <button id="cueToggle" type="button" aria-controls="cueBrowser" aria-expanded="false" title="Browse media events">
          <svg aria-hidden="true"><use href="#down"/></svg><span id="cueCount"></span>
        </button>
        <button id="cueRail" type="button" aria-label="Seek to the nearest cue">
          <canvas id="cueDots" aria-hidden="true"></canvas><i aria-hidden="true"></i>
        </button>
        <button id="cuePrev" type="button" aria-label="Previous cue" title="Previous cue"><svg><use href="#next"/></svg></button>
        <button id="cueNow" type="button" title="Seek to selected event"></button>
        <button id="cueNext" type="button" aria-label="Next cue" title="Next cue"><svg><use href="#next"/></svg></button>
      </div>
      <section id="cueBrowser" aria-label="Media events" hidden>
        <div class="cueFilters">
          <input id="cueSearch" type="search" aria-label="Filter cues" placeholder="ID, tag or clip" spellcheck="false">
          <select id="cueKind" aria-label="Event kind"></select>
          <select id="cueList" aria-label="Seek to event"></select>
          <button id="cueClear" type="button">Reset filter</button>
        </div>
        <div class="cueReadout">
          <div id="cueDetails" role="group" aria-label="Selected event"></div>
          <span id="cueTrimmed" hidden></span>
        </div>
      </section>`;
    const toggle = (open) => {
      $("cueToggle").setAttribute("aria-expanded", String(open));
      $("cueBrowser").hidden = !open;
      if (open) {
        this.#details();
        $("cueBrowser").scrollIntoView({ block: "nearest" });
      }
    };
    $("cueToggle").onclick = () => toggle($("cueBrowser").hidden);
    $("cuePrev").onclick = () => this.#go(this.#neighbor(-1));
    $("cueNext").onclick = () => this.#go(this.#neighbor(1));
    $("cueNow").onclick = () => this.#go(this.#index);
    $("cueList").onchange = () => this.#go(Number($("cueList").value));
    $("cueSearch").oninput = $("cueKind").onchange = () => this.#filter();
    $("cueClear").onclick = () => {
      $("cueSearch").value = $("cueKind").value = "";
      this.#filter();
    };
    panel.onkeydown = (e) => {
      e.stopPropagation();
      if (e.key === "Escape" && !$("cueBrowser").hidden) {
        toggle(false);
        $("cueToggle").focus();
      } else if (e.target === $("cueSearch") && e.key === "Enter") {
        this.#go(this.#index);
      }
    };
    const rail = $("cueRail");
    const target = (event) => {
      const box = rail.getBoundingClientRect();
      return this.#nearest(((event.clientX - box.left) * this.#sequence.length) / box.width - 0.5);
    };
    rail.onclick = (event) => this.#go(event.detail ? target(event) : this.#index);
    rail.onpointermove = (event) => {
      const hit = this.#visible[target(event)];
      rail.title = hit ? this.#label(hit) : "";
    };
    new ResizeObserver(() => this.#draw()).observe(rail);
  }

  bind(sequence) {
    if (this.#sequence === sequence) return;
    const $ = this.$;
    const panel = $("cuePanel");
    const reset = !this.#sequence || this.#sequence.meta.events !== sequence.meta.events;
    this.#sequence = sequence;
    this.#events = this.#visible = [];
    panel.hidden = true;
    $("cueError").hidden = true;
    const children = Object.values(sequence.meta.compositions ?? {});
    if (![sequence, ...children].some((seq) => seq.meta.events)) return;
    let result;
    try {
      result = BloodshotEvents.sample(sequence);
    } catch (error) {
      panel.hidden = false;
      this.$("cueError").hidden = false;
      this.$("cueError").textContent = "Cues unavailable. " + error.message;
      return;
    }
    const { events, trimmed_out } = result;
    if (!events.length && !trimmed_out.length) return;
    this.#events = events;
    const trimmed = $("cueTrimmed");
    trimmed.hidden = !trimmed_out.length;
    const skipped = [...new Set(trimmed_out)];
    const summary = skipped.slice(0, 100).join(", ");
    trimmed.textContent =
      "Skipped · " +
      summary +
      (skipped.length > 100 ? " and " + (skipped.length - 100) + " more" : "");
    trimmed.title = "Source events with no displayed picture";
    const kinds = [...new Set(events.map((e) => e.kind))].sort();
    const kind = $("cueKind");
    const prior = kind.value;
    kind.replaceChildren(new Option("All kinds", ""));
    for (const k of kinds) kind.add(new Option(k, k));
    if (!reset && kinds.includes(prior)) kind.value = prior;
    if (reset) $("cueSearch").value = "";
    panel.hidden = false;
    this.#filter();
  }

  show(frame) {
    if (this.$("cuePanel").hidden) return;
    this.#frame = frame;
    const rail = this.$("cueRail");
    rail.style.setProperty("--head", (100 * (frame + 0.5)) / this.#sequence.length + "%");
    const current = this.#visible[this.#index];
    this.#select(current?.frame === frame ? this.#index : this.#nearest(frame));
  }

  #filter() {
    const $ = this.$;
    const kind = $("cueKind").value;
    const query = $("cueSearch").value.trim().toLowerCase();
    this.#visible = this.#events.filter(
      (e) =>
        (!kind || kind === e.kind) &&
        (!query ||
          [e.id, e.kind, e.media, e.clip, e.composition, e.outer, ...e.tags].some(
            (x) => x && String(x).toLowerCase().includes(query),
          )),
    );
    $("cueClear").disabled = !query && !kind;
    const count = this.#visible.length;
    $("cueCount").textContent =
      "Cues · " + count + (query || kind ? "/" + this.#events.length : "");
    $("cueRail").disabled = !count;
    this.#index = -1;
    this.#select(this.#nearest(this.#frame), true);
    this.#draw();
  }

  #nearest(frame) {
    const list = this.#visible;
    if (!list.length) return -1;
    let lo = 0,
      hi = list.length;
    while (lo < hi) {
      const m = (lo + hi) >>> 1;
      if (list[m].frame < frame) lo = m + 1;
      else hi = m;
    }
    if (!lo) return 0;
    if (lo === list.length || frame - list[lo - 1].frame < list[lo].frame - frame) return lo - 1;
    return lo;
  }

  #neighbor(direction) {
    const hit = this.#visible[this.#index];
    if (!hit) return -1;
    return Math.sign(hit.frame - this.#frame) === direction ? this.#index : this.#index + direction;
  }

  #go(index) {
    const hit = this.#visible[index];
    if (!hit) return;
    this.#frame = hit.frame;
    this.#select(index);
    this.onSeek(hit.frame);
  }

  #label(hit) {
    return "F" + String(hit.frame).padStart(3, "0") + " · " + hit.id;
  }

  #select(index, refresh = false) {
    const $ = this.$;
    const hit = this.#visible[index];
    const changed = this.#index !== index;
    this.#index = index;
    $("cuePrev").disabled = !this.#visible[this.#neighbor(-1)];
    $("cueNext").disabled = !this.#visible[this.#neighbor(1)];
    $("cueNow").toggleAttribute("data-active", hit?.frame === this.#frame);
    if (!changed && !refresh) return;
    $("cueNow").disabled = !hit;
    $("cueNow").textContent = hit ? this.#label(hit) : "No matches";
    $("cueNow").title = hit ? "Seek to " + this.#label(hit) : "";
    if (!$("cueBrowser").hidden) this.#details();
  }

  #details() {
    const $ = this.$;
    const hit = this.#visible[this.#index];
    const list = $("cueList");
    const host = $("cueDetails");
    host.replaceChildren();
    list.disabled = !hit;
    if (!hit) {
      list.replaceChildren(new Option("No matching cues", ""));
      return;
    }
    // Bound the native select on heavily retimed edits. Keep the two
    // endpoints reachable and move the window with the playhead.
    const last = this.#visible.length - 1;
    const start = Math.max(0, Math.min(this.#index - 50, last - 100));
    const choices = new Set([0]);
    for (let n = start; n <= Math.min(last, start + 100); n++) choices.add(n);
    choices.add(last);
    list.replaceChildren(
      ...Array.from(choices, (n) => {
        const e = this.#visible[n];
        return new Option([this.#label(e), e.kind, e.clip].join(" · "), String(n));
      }),
    );
    list.value = String(this.#index);
    const field = (name, label, value = hit[name]) => {
      if (value == null || value === "") return;
      const tag = document.createElement("span");
      const data = document.createElement("b");
      data.dataset.field = name;
      data.textContent = Array.isArray(value) ? value.join(", ") : String(value);
      tag.append(label + " ", data);
      host.append(tag);
    };
    const source = hit.composition
      ? this.#sequence.meta.compositions?.[hit.composition]
      : this.#sequence;
    const info = source?.meta.events?.[hit.media]?.events.find(
      (event) => event.id === hit.id,
    )?.meta;
    field("picture", "Picture");
    field("sample_48k", "48 kHz sample");
    field("occurrence", "Hit", hit.occurrence + 1 + "/" + hit.occurrences);
    if (info?.label != null) field("label", "Label", info.label);
    field("source_frame", "Source frame");
    field("clip", "Clip");
    field("media", "Media");
    field("composition", "Composition");
    field("comp_frame", "Comp frame");
    field("outer", "Parent clip");
    field("sample_offset", "Sample offset");
    field("sub_frame_ppm", "Subframe ppm");
    field("tags", "Tags", hit.tags.join(", "));
    field("uv_ppm", "UV ppm");
    field("world_pos_mm", "XYZ mm");
    field("intensity_ppm", "Intensity ppm");
    for (const [name, value] of Object.entries(info ?? {})) {
      if (name !== "label") field("meta." + name, name, value);
    }
  }

  #draw() {
    const canvas = this.$("cueDots");
    const w = canvas.clientWidth;
    const h = canvas.clientHeight;
    if (!w || !h) return;
    const scale = Math.min(2, devicePixelRatio);
    canvas.width = Math.ceil(w * scale);
    canvas.height = Math.ceil(h * scale);
    const ctx = canvas.getContext("2d");
    ctx.scale(scale, scale);
    ctx.fillStyle = "#354152";
    ctx.fillRect(0, Math.floor(h / 2), w, 1);
    ctx.fillStyle = "#ffbb73";
    let prev = -1;
    for (const hit of this.#visible) {
      const x = Math.floor(((hit.frame + 0.5) * w) / this.#sequence.length);
      if (x === prev) continue;
      prev = x;
      ctx.fillRect(x, 5, 1, h - 10);
      ctx.beginPath();
      ctx.moveTo(x - 3.5, h / 2);
      ctx.lineTo(x + 0.5, h / 2 - 4);
      ctx.lineTo(x + 4.5, h / 2);
      ctx.lineTo(x + 0.5, h / 2 + 4);
      ctx.fill();
    }
  }
}
