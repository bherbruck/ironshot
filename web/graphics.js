// A sequence revision is immutable. Compile its controls, glyph outlines
// and LUTs once, then stream decoded video planes to the Rust renderer.
class FilmGraphics {
  // Resolve shutter times in Rust with the native film clock. Each layer
  // keeps its own pose, but the media pool shares matching source pictures.
  static plan(sequence, frame, preview = false) {
    // During real-time playback, spend the frame budget on the center pose.
    // Pausing, stills and movie exports always request the full exposure.
    if (preview) return { ...sequence.sample(frame), preview };
    const { shutter_samples: count, shutter_deg: angle } = sequence.meta;
    if (!(count > 1 && angle > 0)) return sequence.sample(frame);
    const { n, d } = sequence.clock;
    const times = wasm_bindgen.shutter_frames(frame, n, d, count, angle);
    const taps = Array.from(times, (time) => sequence.sample(frame, time));
    const grade = sequence.plateGrade || sequence.items[0]?.project?.state.film?.grade || "clip";
    return { frame, grade, meta: sequence.meta, taps, layers: taps.flatMap((tap) => tap.layers) };
  }

  static required(sequence) {
    return (
      !!sequence &&
      ((sequence.meta.shutter_samples > 1 && sequence.meta.shutter_deg > 0) ||
        !!sequence.meta.compositions ||
        !!sequence.meta.groups ||
        !!sequence.meta.luts ||
        sequence.items.some(({ plate }) => {
          const s = plate?.settings;
          return (
            s &&
            (s.generator ||
              s.pin ||
              s.transform ||
              s.fit_align ||
              s.effects?.length ||
              s.blend ||
              s.parent ||
              s.track_matte ||
              s.matte_source)
          );
        }))
    );
  }

  static validate(sequence) {
    if (!FilmGraphics.required(sequence)) return;
    for (const [id, child] of Object.entries(sequence.meta.compositions ?? {})) {
      try {
        new FilmGraphics(child).free();
      } catch (e) {
        throw Error("Composition " + id + ". " + (e.message ?? e));
      }
    }
    new FilmGraphics(sequence).free();
  }

  #indices = new Map();
  constructor(sequence) {
    this.sequence = sequence;
    const { groups, group_canvas, luts, resources } = sequence.meta;
    const files = new Map(resources?.map(({ name, bytes }) => [name, bytes]));
    const resource = (name) => {
      if (!files.has(name)) throw Error("Missing local resource " + name);
      return files.get(name);
    };
    const spans = [],
      producers = new Map(),
      consumers = [];
    const scope = (group) => {
      for (let n = 0; group != null; n++) {
        if (n >= 64 || !groups || !Object.hasOwn(groups, group))
          throw Error("Invalid group " + group);
        if (groups[group]?.isolate) return group;
        group = groups[group]?.parent;
      }
    };
    for (const { shot, start, end } of sequence.entries) {
      const s = shot.plate?.settings;
      if (!s?.matte_source || s.matte_visible) spans.push([start, end, shot.track, s?.parent]);
      if (s?.matte_source) {
        if (producers.has(s.matte_source) || s.track_matte)
          throw Error("Invalid matte source " + s.matte_source);
        producers.set(s.matte_source, scope(s.parent));
      }
      if (s?.track_matte) consumers.push(s);
    }
    for (const {
      track_matte: { clip },
      parent,
    } of consumers) {
      if (!producers.has(clip)) throw Error("Missing matte source " + clip);
      if (scope(parent) !== producers.get(clip))
        throw Error("Matte crosses an isolation boundary.");
    }
    this.mixer = new wasm_bindgen.MotionMixer(JSON.stringify({ groups, group_canvas, spans }));
    try {
      for (const [id, path] of Object.entries(luts ?? {})) this.mixer.lut(id, resource(path));
      for (const { shot, index, pin, length } of sequence.entries) {
        if (!shot.plate) continue;
        const s = shot.plate.settings;
        let font = new Uint8Array();
        if (s.generator?.type === "text") {
          const { font: name = "system", weight = "regular" } = s.generator;
          font = ["system", "tabular", "mono"].includes(name)
            ? FilmFonts.bundled(name, weight)
            : resource(name);
        }
        try {
          const placement = pin ? { ...s, pin, length } : s;
          this.#indices.set(index, this.mixer.add(JSON.stringify(placement), font));
        } catch (e) {
          throw Error("Clip " + shot.name + ". " + (e.message ?? e));
        }
      }
    } catch (e) {
      this.free();
      throw e;
    }
  }
  free() {
    this.mixer.free();
  }
  // Render the entire child in its own pixel grid. Its parent applies the
  // display transform after resampling and compositing every layer.
  picture(plan) {
    const [width, height] = plan.meta.size;
    const taps = plan.taps ?? [plan];
    for (const [i, { frame, layers }] of taps.entries()) {
      for (const layer of this.begin(width, height, frame, plan.grade, layers)) this.push(layer);
      this.integrate(i, taps.length);
    }
    return this.mixer.finish_linear();
  }
  integrate(index, count) {
    if (count === 1) return;
    this.mixer.accumulate(index === 0, 1 / count);
    if (index + 1 === count) this.mixer.resolve();
  }
  begin(width, height, frame, grade, layers) {
    this.mixer.begin(width, height, frame, grade ?? "clip");
    // Resolve matte sources before consumers regardless of track order.
    const sources = [],
      visible = [];
    for (const layer of layers) {
      const s = layer.shot.plate?.settings;
      if (s?.matte_source) {
        sources.push({ ...layer, producer: s.matte_source, operation: "over", amount: 0 });
        if (!s.matte_visible) continue;
      }
      visible.push(layer);
    }
    return [...sources, ...visible];
  }
  static info({ shot, opacity, amount, operation, producer, frame, sourceFrame, elapsed }) {
    const { parent, blend, track_matte } = shot.plate?.settings ?? {};
    return JSON.stringify({
      parent,
      blend,
      track_matte,
      matte_source: producer,
      local: elapsed,
      source: sourceFrame ?? frame,
      opacity,
      amount,
      operation,
    });
  }
  push(layer) {
    const { index, shot, media, decode } = layer;
    const clip = this.#indices.get(index);
    const info = FilmGraphics.info(layer);
    if (shot.plate.settings.generator) this.mixer.generate(clip, info);
    else if (decode || shot.plate.asset.composition != null)
      this.mixer.linear_plate(clip, info, media);
    else this.mixer.plate(clip, info, media, shot.plate.asset.width);
  }
}
