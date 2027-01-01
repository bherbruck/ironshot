// The browser editor works on a private JSON draft. Rust remains the authority
// for node semantics and validates the replacement before it becomes current.
class ShaderPanel {
  static limit = 32 * 1024 * 1024;

  static read(bytes) {
    if (bytes.byteLength > ShaderPanel.limit) throw Error("Choose a GLB no larger than 32 MiB.");
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const word = (at) => view.getUint32(at, true);
    if (
      bytes.length < 20 ||
      word(0) !== 0x46546c67 ||
      word(4) !== 2 ||
      word(8) !== bytes.length ||
      word(16) !== 0x4e4f534a
    )
      throw Error("Expected a GLB 2.0 model with a JSON chunk.");
    for (let at = 12; at < bytes.length;) {
      if (at + 8 > bytes.length || word(at) % 4 || at + 8 + word(at) > bytes.length)
        throw Error("Invalid GLB chunk length.");
      at += 8 + word(at);
    }
    const end = 20 + word(12);
    const text = new TextDecoder("utf-8", { fatal: true }).decode(bytes.subarray(20, end));
    const json = JSON.parse(text);
    const materials = [];
    for (const [index, material] of (json.materials ?? []).entries()) {
      const graph = material?.extras?.ironshot_shader;
      if (
        graph?.version !== 1 ||
        !Array.isArray(graph.nodes) ||
        graph.nodes.length > 512 ||
        !Array.isArray(graph.size) ||
        graph.size.length !== 2 ||
        !graph.nodes.every((node) => typeof node?.op === "string")
      )
        continue;
      materials.push({ index, name: material.name || "Material " + (index + 1), graph });
    }
    return { json, materials, tail: bytes.subarray(end) };
  }

  static write({ json, tail }) {
    const chunk = new TextEncoder().encode(JSON.stringify(json));
    const padding = (4 - (chunk.length % 4)) % 4;
    const end = 20 + chunk.length + padding;
    const length = end + tail.length;
    if (length > ShaderPanel.limit) throw Error("The edited GLB exceeds 32 MiB.");
    const bytes = new Uint8Array(length);
    const view = new DataView(bytes.buffer);
    [0x46546c67, 2, length, end - 20, 0x4e4f534a].forEach((value, i) =>
      view.setUint32(i * 4, value, true),
    );
    bytes.set(chunk, 20);
    bytes.fill(0x20, 20 + chunk.length, end);
    bytes.set(tail, end);
    return bytes;
  }

  static hex(rgb) {
    return (
      "#" +
      rgb
        .slice(0, 3)
        .map((c) => {
          const x = Math.max(0, Math.min(1, c));
          const s = x <= 0.0031308 ? 12.92 * x : 1.055 * x ** (1 / 2.4) - 0.055;
          return Math.round(255 * s)
            .toString(16)
            .padStart(2, "0");
        })
        .join("")
    );
  }

  static linear(hex) {
    if (!/^#[\da-f]{6}$/i.test(hex)) throw Error("Use a six-digit sRGB color.");
    return [1, 3, 5].map((i) => {
      const x = parseInt(hex.slice(i, i + 2), 16) / 255;
      return x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4;
    });
  }

  static title(key) {
    return key === "uv" || key === "ior"
      ? key.toUpperCase()
      : key.replaceAll("_", " ").replace(/^./, (c) => c.toUpperCase());
  }

  static preferred(graph) {
    const base = graph.outputs?.base_color?.node;
    if (graph.nodes[base]?.op === "ramp") return base;
    return graph.nodes.findIndex((node) => node.op === "ramp");
  }

  constructor($, onApply) {
    this.$ = $;
    this.onApply = onApply;
    const dialog = (this.dialog = $("shaderDialog"));
    dialog.setAttribute("aria-labelledby", "shaderHeading");
    dialog.innerHTML = `
      <form id="shaderForm">
        <div class="shaderHead">
          <div><h2 id="shaderHeading">Material nodes</h2><span id="shaderFile"></span></div>
          <button type="button" id="shaderCancel" aria-label="Close without applying">×</button>
        </div>
        <div class="shaderPick">
          <label>Material<select id="shaderMaterial"></select></label>
          <label>Node<select id="shaderNode" autofocus></select></label>
        </div>
        <div id="shaderBody">
          <div class="shaderHeading"><h3 id="shaderName" aria-live="polite"></h3><span id="shaderInfo"></span></div>
          <div id="shaderRamp"></div>
          <div id="shaderSockets"></div>
          <div id="shaderFeeds"></div>
        </div>
        <div id="shaderStatus" role="status" aria-live="polite"></div>
        <div class="shaderActions">
          <button id="shaderUndo" type="button">Undo apply</button>
          <button id="shaderReset" type="button">Reset original</button>
          <button id="shaderDownload" type="button">Download GLB</button>
          <button id="shaderApply" type="submit">Apply</button>
        </div>
      </form>`;
    dialog.onkeydown = (event) => event.stopPropagation();
    dialog.onclose = () => {
      if (dialog.open) return;
      this.draft = this.graph = null;
      for (const id of ["shaderRamp", "shaderSockets", "shaderFeeds"]) $(id).replaceChildren();
    };
    $("shaderEdit").onclick = () => this.open();
    $("shaderCancel").onclick = () => dialog.close();
    $("shaderMaterial").onchange = () => this.#select(Number($("shaderMaterial").value));
    $("shaderNode").onchange = () => this.#select(this.material, Number($("shaderNode").value));
    $("shaderForm").onsubmit = (event) => {
      event.preventDefault();
      this.#commit("apply");
    };
    for (const action of ["Undo", "Reset", "Download"])
      $("shader" + action).onclick = () => this.#commit(action.toLowerCase());
  }

  bind(model) {
    // Loading the edited bytes can synchronously rebind a copy with an
    // updated scene index. Keep undo and original bytes across this callback.
    if (this.pending && model?.bytes === this.pending.bytes) {
      this.pending = { ...this.pending, ...model };
      return;
    }
    if (model && this.model?.bytes === model.bytes) {
      this.model = model;
      return;
    }
    if (this.dialog.open) this.dialog.close();
    this.model = this.original = this.previous = this.draft = this.graph = null;
    this.$("shaderEdit").hidden = true;
    if (!model) return;
    try {
      const { materials } = ShaderPanel.read(model.bytes);
      if (!materials.length) return;
      // Lead with a color ramp when the first material is a plain shader.
      this.material = (
        materials.find((m) => ShaderPanel.preferred(m.graph) >= 0) ?? materials[0]
      ).index;
      this.node = undefined;
      this.model = model;
      this.original = model.bytes;
      this.$("shaderEdit").hidden = false;
    } catch {
      // OBJ, STL and arbitrary user models do not necessarily carry shader graphs.
    }
  }

  open() {
    if (!this.model || this.dialog.open) return;
    const $ = this.$;
    this.draft = ShaderPanel.read(this.model.bytes);
    this.dirty = false;
    $("shaderFile").textContent = this.model.name;
    $("shaderMaterial").replaceChildren(
      ...this.draft.materials.map(({ name, index }) => new Option(name, index)),
    );
    $("shaderUndo").disabled = !this.previous;
    $("shaderReset").disabled = this.model.bytes === this.original;
    this.#select(this.material, this.node, true);
    this.#status("Edit a value, then apply to rebuild the material.");
    this.dialog.showModal();
  }

  #status(message, error = false) {
    const status = this.$("shaderStatus");
    status.textContent = message;
    status.toggleAttribute("data-error", error);
  }

  #changed() {
    this.dirty = true;
    this.#status("Unapplied changes · Download also applies this edit.");
  }

  #commit(action) {
    try {
      const editing = action === "apply" || action === "download";
      if (editing && !this.$("shaderForm").reportValidity()) return;
      const current = this.model.bytes;
      const bytes = editing
        ? this.dirty
          ? ShaderPanel.write(this.draft)
          : current
        : action === "undo"
          ? this.previous
          : this.original;
      if (!bytes) return;
      if (bytes !== current) {
        this.pending = { ...this.model, bytes };
        try {
          this.onApply(this.pending);
          this.model = this.pending;
          this.previous = action === "undo" ? null : current;
        } finally {
          this.pending = null;
        }
      }
      if (action === "download") {
        const link = document.createElement("a");
        link.download = this.model.name.replace(/\.glb$/i, "") + "-material.glb";
        link.href = URL.createObjectURL(new Blob([bytes], { type: "model/gltf-binary" }));
        link.click();
        setTimeout(() => URL.revokeObjectURL(link.href), 30000);
      }
      this.dialog.close();
    } catch (error) {
      this.#status(error.message || String(error), true);
    }
  }

  #nodeName(i) {
    if (i === -1) return "Principled BSDF";
    const node = this.graph.nodes[i];
    const name = { ramp: "Color ramp", noise: "Noise texture", image: "Image texture" }[node.op];
    return i + 1 + " · " + (name || ShaderPanel.title(node.op));
  }

  #select(material, node, opening = false) {
    const $ = this.$;
    if (!opening && !$("shaderForm").reportValidity()) {
      $("shaderMaterial").value = this.material;
      $("shaderNode").value = this.node;
      return;
    }
    this.material = material;
    this.graph = this.draft.materials.find((m) => m.index === material).graph;
    const { nodes, size } = this.graph;
    this.node = node ?? ShaderPanel.preferred(this.graph);
    $("shaderMaterial").value = material;
    const menu = $("shaderNode");
    menu.replaceChildren(
      new Option(this.#nodeName(-1), -1),
      ...nodes.map((_, i) => new Option(this.#nodeName(i), i)),
    );
    menu.value = this.node;
    const selected = nodes[this.node] ?? this.graph.outputs ?? {};
    $("shaderName").textContent = this.#nodeName(this.node);
    const mode = selected.operation ?? selected.kind ?? selected.interpolation;
    $("shaderInfo").textContent = [mode, size.join(" × ") + " px"].filter(Boolean).join(" · ");
    $("shaderRamp").replaceChildren();
    if (selected.op === "ramp") this.#ramp(selected);
    this.#sockets(selected);
    $("shaderBody").scrollTop = 0;
  }

  #link(index, text) {
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = text;
    button.onclick = () => {
      this.#select(this.material, index);
      this.$("shaderNode").focus();
    };
    return button;
  }

  #number(name, value, change, bounds = {}) {
    const input = document.createElement("input");
    // Avoid filling narrow fields with decimal noise from f32 exports. Keep
    // the original value in the graph until this specific field is edited.
    const display = Number(value.toPrecision(7));
    Object.assign(input, {
      type: "number",
      step: "any",
      required: true,
      value: display,
      ...bounds,
    });
    input.setAttribute("aria-label", name);
    input.oninput = () => {
      if (!input.validity.valid) return;
      change(input.valueAsNumber);
      this.#changed();
    };
    return input;
  }

  #ramp(node) {
    const host = this.$("shaderRamp");
    const strip = document.createElement("div");
    strip.className = "shaderStrip";
    const { stops } = node;
    const refresh = () => {
      const sorted = [...stops].sort((a, b) => a[0] - b[0]);
      const swatch = ([, r, g, b, a]) =>
        ShaderPanel.hex([r, g, b]) +
        Math.round(255 * Math.max(0, Math.min(1, a)))
          .toString(16)
          .padStart(2, "0");
      const colors = sorted.map((stop, i) => {
        const at = stop[0];
        const end =
          node.interpolation === "CONSTANT" && sorted[i + 1]
            ? " " + 100 * sorted[i + 1][0] + "%"
            : "";
        return swatch(stop) + " " + 100 * at + "%" + end;
      });
      const direction = globalThis.CSS?.supports(
        "background",
        "linear-gradient(in srgb-linear,red,blue)",
      )
        ? "to right in srgb-linear"
        : "to right";
      const gradient =
        colors.length === 1 ? swatch(stops[0]) + "," + swatch(stops[0]) : colors.join(",");
      strip.style.backgroundImage =
        "linear-gradient(" + direction + "," + gradient + "), var(--checker)";
      strip.replaceChildren(
        ...stops.map(([at, ...rgb]) => {
          const mark = document.createElement("i");
          mark.style.left = 100 * at + "%";
          mark.style.backgroundColor = ShaderPanel.hex(rgb);
          return mark;
        }),
      );
    };
    const headings = document.createElement("div");
    headings.className = "shaderStop";
    for (const text of ["sRGB color", "Position", "Alpha"]) {
      const span = document.createElement("span");
      span.textContent = text;
      headings.append(span);
    }
    host.append(strip, headings);
    for (const [i, stop] of stops.entries()) {
      const name = "Stop " + (i + 1);
      const row = document.createElement("div");
      row.className = "shaderStop";
      const color = document.createElement("input");
      const hex = document.createElement("input");
      color.type = "color";
      color.setAttribute("aria-label", name + " color");
      hex.setAttribute("aria-label", name + " hex color");
      Object.assign(hex, { required: true, pattern: "#[0-9a-fA-F]{6}", maxLength: 7 });
      color.value = hex.value = ShaderPanel.hex(stop.slice(1));
      color.oninput = () => {
        hex.value = color.value;
        hex.oninput();
      };
      hex.oninput = () => {
        if (!hex.validity.valid) return;
        color.value = hex.value;
        stop.splice(1, 3, ...ShaderPanel.linear(hex.value));
        refresh();
        this.#changed();
      };
      const picker = document.createElement("div");
      picker.append(color, hex);
      row.append(
        picker,
        this.#number(
          name + " position",
          stop[0],
          (v) => {
            stop[0] = v;
            refresh();
          },
          { min: 0, max: 1 },
        ),
        this.#number(name + " alpha", stop[4], (v) => {
          stop[4] = v;
          refresh();
        }),
      );
      host.append(row);
    }
    refresh();
  }

  #sockets(selected) {
    const defaults = {
      principled: {
        base_color: [0.8, 0.8, 0.8],
        metallic: 0,
        roughness: 0.5,
        alpha: 1,
        transmission: 0,
        ior: 1.5,
        coat: 0,
        coat_roughness: 0.03,
        coat_ior: 1.5,
        emission: [0, 0, 0],
        emission_strength: 1,
        anisotropy: 0,
      },
      noise: { scale: 5, detail: 2, roughness: 0.5, lacunarity: 2, distortion: 0, normalize: true },
      mapping: { location: 0, rotation: 0, scale: 1 },
      hue: { hue: 0.5, saturation: 1, value: 1, factor: 1 },
      bump: { height: 0, strength: 1, distance: 1, invert: false },
      normal_map: { strength: 1 },
      checker: { scale: 5, a: 0.8, b: 0.2 },
      ramp: { factor: 0.5 },
      combine: { x: 0, y: 0, z: 0 },
      mix: { factor: 0.5, a: 0, b: 1 },
      value: { value: 0 },
    };
    const op = selected.op ?? "principled";
    const host = this.$("shaderSockets");
    host.replaceChildren();
    const write = (key, value) => {
      if (this.node === -1) this.graph.outputs ??= selected;
      selected[key] = value;
    };
    for (const [key, value] of Object.entries({ ...defaults[op], ...selected })) {
      if (key === "stops" || typeof value === "string") continue;
      const label = ShaderPanel.title(key);
      const row = document.createElement("div");
      const name = document.createElement("span");
      const control = document.createElement("div");
      name.textContent = key === "rotation" ? label + " (rad)" : label;
      row.append(name, control);
      if (Number.isInteger(value?.node)) {
        control.append(this.#link(value.node, "From " + this.#nodeName(value.node)));
      } else if (typeof value === "boolean") {
        const toggle = document.createElement("input");
        toggle.type = "checkbox";
        toggle.checked = value;
        toggle.setAttribute("aria-label", label);
        toggle.onchange = () => {
          write(key, toggle.checked);
          this.#changed();
        };
        control.append(toggle);
      } else if (Array.isArray(value) || op === "mapping") {
        const values = Array.isArray(value) ? [...value] : [value, value, value];
        const channels = ["color", "base_color", "emission"].includes(key) ? "RGBA" : "XYZW";
        values.forEach((v, i) => {
          control.append(
            this.#number(label + " " + channels[i], v, (x) => {
              values[i] = x;
              write(key, values);
            }),
          );
        });
      } else if (typeof value === "number") {
        const bounds = key === "channel" ? { min: 0, max: 3, step: 1 } : {};
        control.append(this.#number(label, value, (v) => write(key, v), bounds));
      } else continue;
      host.append(row);
    }
    if (!host.childElementCount)
      host.textContent = op === "uv" ? "Mesh UV coordinates" : "No numeric inputs";
    const feeds = this.$("shaderFeeds");
    feeds.replaceChildren();
    if (this.node < 0) return;
    const targets = [...this.graph.nodes, this.graph.outputs ?? {}];
    targets.forEach((target, i) => {
      for (const [socket, value] of Object.entries(target)) {
        if (value?.node !== this.node) continue;
        const index = i === this.graph.nodes.length ? -1 : i;
        if (!feeds.childElementCount) {
          const caption = document.createElement("span");
          caption.textContent = "Feeds";
          feeds.append(caption);
        }
        feeds.append(this.#link(index, this.#nodeName(index) + " / " + ShaderPanel.title(socket)));
      }
    });
  }
}
