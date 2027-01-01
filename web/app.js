// Canvas presentation stays separate from the model so switching adapters
// preserves the selected asset, pose and timeline.
(async () => {
  const $ = (id) => document.getElementById(id);
  const viewport = $("viewport"),
    cpu = $("cpu"),
    gpu = $("gpu");
  const scene = $("scene"),
    backend = $("backend"),
    seek = $("seek"),
    clip = $("clip"),
    elapsed = $("elapsed");
  const loading = $("loading");
  const trace = new IdleTrace();
  const quality = $("quality");
  let preferredSamples = quality.value;
  let causticRadius = 0;
  let explicitPhotons = false;
  let explicitDenoise = false;
  const photonLimitNotice =
    "WebGPU uses up to 1,048,576 photons per shot. The original count is kept for export.";
  const progress = $("progress");
  let busy = false;
  let animation = null;
  let baseFinish = "original";
  const overrides = new Map();
  const part = $("part");
  let engine,
    device,
    timeline,
    orbit,
    active,
    timer,
    current,
    raf = 0;
  const materials = new ShaderPanel($, (model) => {
    if (current !== "local" || busy || sourceTimeline)
      throw Error("Return to the source model before editing a material.");
    const project = snapshot();
    project.model = model.bytes;
    project.sample = model.sample;
    // Stage the new player before retiring the old one so invalid graphs
    // cannot replace the current model, camera or lighting.
    const ready = prepareProject(project, true);
    activateProject(project, ready, true);
    queueDraw();
  }, () => {
    const duration = engine.clip_duration() ?? timeline.clock.seconds(timeline.length);
    return { clip: engine.clip_index() ?? null, duration, time: timeline.phase() * duration };
  }, (time, index) => {
    if (sourceTimeline || sourceFilm || (engine.clip_index() ?? 0) !== (index ?? 0)) return;
    if (timeline.duration === null) timeline.seek(Math.round(time * timeline.fps));
    else timeline.seekSeconds(time);
    cameraDraft = false;
    toggle(false);
  });
  $("shaderEdit").addEventListener("click", () => {
    if (timeline.playing) toggle(false);
  }, true);
  let localModel = null;
  let localHdr = null;
  let sourceFilm = null;
  let importId = 0;
  const cameras = new Map();
  let track,
    undoTrack,
    cameraDraft = false;
  let activeMarker;
  const pad = (n) => String(n).padStart(3, "0");
  const compositor = new SequenceRenderer(prepareProject, $("program"), gpu);
  const preview = new SoundPreview();
  let sourceTimeline;
  const editor = new SequenceEditor($, {
    source() {
      if (cameraDraft) throw Error("Record your camera change with K before adding a shot.");
      const name = clip.options.length
        ? clip.selectedOptions[0].textContent
        : scene.selectedOptions[0].textContent;
      return { project: snapshot(), name: name.trim() || "Shot", length: timeline.length };
    },
    load(project) {
      const ready = prepareProject(project);
      ++importId;
      editor.sourceMode();
      activateProject(project, ready, true);
    },
    switchView(preview) {
      toggle(false);
      showProjectAssets();
      if (preview) {
        sourceTimeline ??= timeline;
        timeline = new Timeline(editor.sequence.length, editor.sequence.clock);
        timeline.seek(editor.frame);
        $("speed").value = editor.speed;
        timeline.setSpeed(Number(editor.speed), performance.now());
        viewport.classList.remove("picking");
      } else if (sourceTimeline) {
        timeline = sourceTimeline;
        sourceTimeline = null;
        $("speed").value = speedText(timeline);
        compositor.clear();
      }
      syncTimeline();
    },
    notify,
  });
  function speedText(t) {
    return String(t.speed).replace(/^0\./, ".");
  }
  let revision = 0;
  // A heavy layered film can take longer to composite than a video frame.
  // Adapt only the live program monitor. Pausing or exporting restores full resolution.
  let playbackEdge = 768;
  function sequenceJob(frame, width, height, limit = 0, flatten = false, plan) {
    return compositor.job(
      plan ?? FilmGraphics.plan(editor.sequence, frame, timeline.playing && !busy),
      width,
      height,
      active === "gpu" ? device : null,
      limit,
      flatten,
      editor.sequence,
    );
  }
  function notify(message) {
    clearTimeout(timer);
    $("notice").textContent = String(message);
    $("notice").hidden = false;
    timer = setTimeout(() => ($("notice").hidden = true), 5400);
  }
  function queueDraw() {
    revision++;
    trace.cancel();
    if (animation) {
      cancelAnimationFrame(animation.raf);
      animation.encoder?.free();
      animation = null;
    }
    if (busy) exportState(false);
    progress.hidden = true;
    if (!$("causticHelp").hidden) causticHint();
    $("selected").hidden = true;
    if (!raf) raf = requestAnimationFrame(render);
  }
  async function render(now) {
    raf = 0;
    const ticket = revision;
    if (timeline.playing) timeline.tick(preview.time(now));
    try {
      const plan =
        sourceTimeline && editor.sequence.plateGrade
          ? await compositor.resolveFrame(
              editor.sequence,
              timeline.frame,
              () => ticket === revision,
              timeline.playing,
            )
          : undefined;
      if (ticket !== revision) return;
      draw(false, plan);
    } catch (error) {
      if (ticket === revision) failure(error);
      return;
    }
    if (timeline.playing) raf = requestAnimationFrame(advance);
    else syncPlay();
  }
  function advance(now) {
    raf = 0;
    if (!timeline.playing) return;
    if (timeline.tick(preview.time(now))) render(now);
    else raf = requestAnimationFrame(advance);
  }
  function failure(error) {
    console.error(error);
    toggle(false);
    cancelAnimationFrame(raf);
    raf = 0;
    notify("Could not draw this view. " + error);
  }
  function useBackend(kind) {
    if (kind === "gpu" && !device) kind = "cpu";
    active = kind;
    gpu.hidden = kind !== "gpu";
    cpu.hidden = !gpu.hidden;
    document.body.dataset.backend = backend.value = kind;
    quality.disabled = kind !== "gpu" || Boolean(device.trace_error());
    quality.value = quality.disabled ? "0" : preferredSamples;
    $("qualityHelp").textContent =
      kind !== "gpu"
        ? device && !backend.options[0].disabled
          ? "Switch to WebGPU for path tracing."
          : "Path tracing requires a WebGPU device."
        : quality.disabled
          ? "Path tracing is unavailable on this device."
          : "Pause to refine. Higher sample counts reduce noise.";
    if (kind === "gpu" && quality.disabled) console.warn("Path tracing", device.trace_error());
    syncTracingControls();
  }
  function causticHint() {
    $("causticHelp").textContent =
      Number($("caustics").value) > ViewerProject.photonLimit
        ? photonLimitNotice
        : $("caustics").disabled
          ? "Enable WebGPU path tracing to render caustics."
          : "Use direct lighting and closed glass. Smaller radii sharpen the pattern but add noise.";
  }
  function restoreCaustics(studio = {}) {
    explicitDenoise = studio.denoise !== undefined;
    $("denoise").checked = studio.denoise === true;
    const input = $("caustics");
    input.querySelector("[data-imported]")?.remove();
    const count = studio.caustics ?? 0;
    if (!input.querySelector(`[value="${count}"]`)) {
      const custom = new Option(count.toLocaleString("en-US") + " photons", String(count));
      custom.dataset.imported = "";
      input.add(custom);
    }
    input.value = String(count);
    explicitPhotons = studio.caustics !== undefined;
    causticRadius = studio.causticRadius ?? 0;
    $("causticRadius").value = causticRadius || "";
  }
  function causticOptions() {
    const count = Number($("caustics").value);
    if (!count && !explicitPhotons) return {};
    return ViewerProject.causticSettings(count, count && causticRadius ? causticRadius : undefined);
  }
  function syncTracingControls() {
    const enabled = !quality.disabled && Number(quality.value) > 0;
    lightSize();
    $("animationSamples").disabled = !enabled;
    if (!enabled) $("animationSamples").value = "0";
    $("bounces").disabled = !enabled;
    $("guiding").disabled = !enabled || Number($("bounces").value) === 0;
    $("guideHelp").hidden = $("guiding").disabled || $("guiding").value === "0";
    const caustics = $("caustics").value !== "0";
    $("caustics").disabled = !enabled;
    $("denoise").disabled = !enabled;
    $("causticRadius").disabled = !enabled || !caustics;
    $("causticRadius").parentElement.hidden = !caustics;
    $("causticHelp").hidden = !caustics;
    if (caustics) causticHint();
    const lensEnabled = enabled && $("projection").selectedIndex === 0;
    for (const id of ["aperture", "focus", "pickFocus"]) $(id).disabled = !lensEnabled;
    $("lensHelp").textContent = !enabled
      ? "Enable WebGPU path tracing for lens, caustics and bounce controls."
      : !lensEnabled
        ? "Choose Perspective for depth of field."
        : "Aperture diameter and focus distance are relative to the camera’s distance from the model center.";
    viewport.classList.remove("picking");
    const finish = $("finish");
    finish.querySelector('[value="glass"]').disabled = !enabled;
  }
  function syncFinish() {
    const id = Number(part.value);
    $("finish").querySelector('[value="inherit"]').disabled = !id;
    $("finish").value = id ? (overrides.get(id) ?? "inherit") : baseFinish;
    $("clearParts").hidden = overrides.size === 0;
    $("clearParts").textContent = `Clear part finishes (${overrides.size})`;
  }
  function clearParts() {
    engine.clear_part_finishes();
    resetPartMenu();
  }
  function resetPartMenu() {
    overrides.clear();
    part.length = 1;
    part.value = "0";
    syncFinish();
  }
  function changeFinish() {
    const id = Number(part.value);
    const finish = $("finish").value;
    if (!id) {
      baseFinish = finish;
      applyLook();
      return;
    }
    try {
      engine.part_finish(id, finish);
      if (finish === "inherit") overrides.delete(id);
      else overrides.set(id, finish);
      syncFinish();
      queueDraw();
    } catch (error) {
      syncFinish();
      notify(error);
    }
  }
  function syncPanels() {
    const enabled = ["focus", "strip", "catalog", "film-softbox"].includes($("light").value);
    for (const id of ["spread", "lightShape"]) {
      $(id).closest("label").hidden = !enabled;
      $(id).disabled = !enabled;
    }
  }
  function panels() {
    if ($("spread").disabled) return {};
    const field = $("spread");
    return ViewerProject.panelSettings($("light").value, {
      spread: field.value || field.validity.badInput ? field.valueAsNumber : undefined,
      light_shape: $("lightShape").value || undefined,
    });
  }
  function applyLook() {
    syncPanels();
    $("degrees").value = $("angle").value + "°";
    $("gain").value = Number($("strength").value).toFixed(2) + "×";
    $("stops").value = Number($("ev").value).toFixed(1) + " EV";
    try {
      const panel = panels();
      engine.look(
        baseFinish,
        $("light").value,
        Number($("ev").value),
        Number($("angle").value),
        $("floor").checked,
        Number($("strength").value),
        panel.spread,
        panel.light_shape,
      );
      document.body.toggleAttribute(
        "data-bright",
        $("floor").checked || $("light").value !== "original" || Number($("ev").value) > 1,
      );
      queueDraw();
    } catch (error) {
      notify(error);
    }
  }
  function optics() {
    $("diameter").value = Number($("aperture").value) ? $("aperture").value + "%" : "Off";
    $("distance").value = $("focus").value + "%";
    $("depth").value = $("bounces").value;
  }
  function pickSurface(event) {
    if (!viewport.classList.contains("picking") || event.button !== 0) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    viewport.classList.remove("picking");
    const rect = viewport.getBoundingClientRect();
    const x = event.clientX - rect.left,
      y = event.clientY - rect.top;
    const uv = [rect.width / rect.height, x / rect.width, y / rect.height];
    if (viewport.dataset.pick === "part") {
      const id = engine.part_at(...uv);
      if (id === undefined) {
        notify("No model surface at that point.");
        return;
      }
      $("notice").hidden = true;
      if (![...part.options].some((option) => option.value === String(id)))
        part.add(new Option(`Part ${id}`, String(id)));
      part.value = String(id);
      syncFinish();
      $("studio").open = true;
      $("finish").focus({ preventScroll: true });
      part.scrollIntoView({ block: "nearest" });
      const marker = $("selected");
      marker.style.left = x + "px";
      marker.style.top = y + "px";
      marker.hidden = false;
      return;
    }
    const distance = engine.focus_at(...uv);
    if (distance === undefined) {
      notify("No model surface at that point.");
      return;
    }
    $("focus").value = distance * 100;
    if (Number($("aperture").value) === 0) $("aperture").value = "2";
    optics();
    notify("Focus set to " + $("distance").value + " of the model distance.");
    cameraChanged();
  }
  function reportSamples(samples, limit) {
    if (device && !sourceTimeline && !$("causticHelp").hidden && samples === limit) {
      const launches = device.caustic_launches();
      const radius = device.caustic_radius();
      $("causticHelp").textContent =
        launches && radius
          ? `Launched ${launches.toLocaleString("en-US")} photons. Radius ${Number(radius.toPrecision(4))} scene units.`
          : "No photons launched. Use closed glass and a direct light source.";
      if (Number($("caustics").value) > ViewerProject.photonLimit)
        $("causticHelp").textContent += " " + photonLimitNotice;
    }
    if (device && !sourceTimeline && !$("guideHelp").hidden && samples === limit) {
      const cells = device.guiding_cells();
      $("guideHelp").textContent = cells
        ? `Trained ${cells} directional distributions on the CPU for this view.`
        : "No useful directions found. Using standard sampling.";
    }
    progress.hidden = false;
    progress.value =
      samples === limit ? `Path traced · ${limit} spp` : `Tracing · ${samples} / ${limit} spp`;
    progress.style.setProperty("--ratio", samples / limit);
  }
  function traceFailed(error) {
    console.warn("Path tracing stopped", error);
    quality.value = preferredSamples = "0";
    syncTracingControls();
    notify("Switched to preview. " + error);
    queueDraw();
  }
  function disableGpu() {
    backend.options[0].disabled = true;
    useBackend("cpu");
  }
  function cameraControls() {
    return {
      yaw: orbit.yaw,
      pitch: orbit.pitch,
      zoom: orbit.zoom,
      panX: Number($("panX").value),
      panY: Number($("panY").value),
      roll: Number($("roll").value),
      aperture: Number($("aperture").value),
      focus: Number($("focus").value),
      ortho: $("projection").selectedIndex === 1,
    };
  }
  function syncFraming() {
    $("scale").value = orbit.zoom * 100;
    for (const field of ["scale", "panX", "panY", "roll"]) {
      $(field + "Text").value = $(field).value + (field === "roll" ? "°" : "%");
    }
  }
  function followCamera(view) {
    orbit.yaw = view.yaw;
    orbit.pitch = view.pitch;
    orbit.zoom = view.zoom;
    for (const field of ["panX", "panY", "roll", "aperture", "focus"]) $(field).value = view[field];
    if ($("projection").selectedIndex !== Number(view.ortho)) {
      $("projection").selectedIndex = Number(view.ortho);
      syncTracingControls();
    }
    syncFraming();
    optics();
  }
  function cameraChanged(change) {
    if (change === "reset") {
      for (const field of ["panX", "panY", "roll"]) $(field).value = "0";
    }
    syncFraming();
    cameraDraft = track.keys.length > 0;
    if (cameraDraft && timeline.playing) toggle(false);
    else queueDraw();
  }
  function trackId() {
    return current === "local" ? "local-" + (engine.clip_index() ?? "static") : current;
  }
  function syncKeyActions(frame) {
    const key = track.at(frame);
    const label = key ? "Update key" : "Add key";
    $("recordKey").querySelector("span").textContent = label;
    $("quickKey").toggleAttribute("data-key", Boolean(key));
    $("quickKey").toggleAttribute("data-draft", cameraDraft);
    $("quickKey").title = label + " at frame " + pad(frame) + " (K)";
    $("quickKey").setAttribute("aria-label", $("quickKey").title);
    $("removeKey").disabled = !key;
    $("moveRow").hidden = !key;
    $("moveFrame").disabled = !key;
    if (document.activeElement !== $("moveFrame")) $("moveFrame").value = frame;
    $("keyList").value = key ? String(frame) : "";
    if (key && !cameraDraft) $("ease").value = key.ease;
    activeMarker?.removeAttribute("aria-current");
    activeMarker = key ? $("key-" + frame) : null;
    if (activeMarker) activeMarker.setAttribute("aria-current", "true");
    $("keyHelp").textContent = cameraDraft
      ? "Press K to record this view. Seeking or playing discards the unsaved change."
      : "Press K to save the current view. Each transition leads to the next key.";
  }
  function rebuildKeys() {
    const count = track.keys.length;
    $("keyCount").value = count + (count === 1 ? " key" : " keys");
    $("keyList").replaceChildren(new Option("Choose a key", ""));
    $("keyMarkers").replaceChildren();
    for (const { frame } of track.keys) {
      const label = "Frame " + pad(frame);
      $("keyList").add(new Option(label, String(frame)));
      const marker = document.createElement("button");
      marker.id = "key-" + frame;
      marker.title = "Camera key · " + label;
      marker.setAttribute("aria-label", marker.title);
      marker.style.left = (100 * frame) / Math.max(1, timeline.maxFrame) + "%";
      marker.onclick = () => jump(frame);
      $("keyMarkers").append(marker);
    }
    for (const id of ["saveKeys", "clearKeys", "keyList"]) $(id).disabled = !count;
    $("undoKey").disabled = !undoTrack;
    $("turntableRow").hidden =
      current !== "local" || Boolean(engine.clip_count()) || engine.camera_index() !== undefined;
    $("turntable").checked = track.turntable;
    $("moveFrame").max = timeline.maxFrame;
    syncKeyActions(timeline.frame);
  }
  function commitTrack(next, previous = JSON.stringify(track)) {
    undoTrack = previous;
    track = next;
    cameras.set(trackId(), track);
    cameraDraft = false;
    rebuildKeys();
    toggle(false);
  }
  function editTrack(edit) {
    const previous = JSON.stringify(track);
    try {
      edit(track);
      commitTrack(track, previous);
    } catch (error) {
      notify(error);
    }
  }
  function recordKey() {
    if (busy) return;
    const view = cameraDraft
      ? cameraControls()
      : (track.sample(timeline.frame) ?? cameraControls());
    timeline.seek(timeline.frame);
    editTrack((keys) => keys.set(timeline.frame, view, $("ease").value));
  }
  async function openTrack(file) {
    if (!file) return;
    if (file.size > 1024 * 1024) return notify("Choose a camera JSON file up to 1 MiB.");
    const shot = timeline;
    try {
      const text = await file.text();
      if (timeline !== shot) return;
      commitTrack(CameraTrack.read(text, timeline.maxFrame));
    } catch (error) {
      notify("Cannot load camera keys. " + error);
    }
  }
  function pose(aspect, index) {
    device?.transparent(false);
    // An export samples absolute indices without moving the editing controls.
    const sampled =
      cameraDraft && index === undefined ? null : track.sample(index ?? timeline.frame);
    const view = sampled ?? cameraControls();
    if (sampled && index === undefined) followCamera(view);
    engine.framing(view.panX / 100, view.panY / 100, (view.roll * Math.PI) / 180, track.turntable);
    const frame = index ?? (timeline.playing ? timeline.frame : undefined);
    engine.pose(timeline.phase(frame), aspect, view.yaw, view.pitch, view.zoom, view.ortho);
    if (!view.ortho && !quality.disabled && Number(quality.value) > 0) {
      engine.lens(view.aperture / 100, view.focus / 100);
    }
    if (!$("bounces").disabled) {
      device.bounces(Number($("bounces").value));
      device.guiding(Number($("guiding").value));
      const { caustics, causticRadius } = causticOptions();
      device.caustics(ViewerProject.webPhotons(caustics), causticRadius ?? 0);
      device.set_denoise($("denoise").checked);
    }
  }
  function paintCpu(width, height) {
    if (cpu.width !== width) cpu.width = width;
    if (cpu.height !== height) cpu.height = height;
    const image = engine.pixels(width, height);
    cpu.getContext("2d", { alpha: false }).putImageData(image, 0, 0);
    return image.data;
  }
  function frameDimensions() {
    const w = Math.max(1, viewport.clientWidth),
      h = Math.max(1, viewport.clientHeight);
    const size = sourceTimeline && editor.sequence.meta.size;
    if (!size) return [w, h];
    const k = Math.min(w / size[0], h / size[1]);
    return [size[0] * k, size[1] * k];
  }
  function viewportSize(w, h, limit, moving = false, exporting = false) {
    // Cap the bitmap, not the logical viewport. Keep orbit math independent of density.
    // GPU tracing also needs linear color, ray accumulation and picking buffers.
    const cap =
      active === "gpu" ? (limit ? 1800 : 3200) : exporting ? 2048 : timeline.playing ? 850 : 1350;
    const density = Math.min(
      devicePixelRatio * (active === "gpu" ? 1.35 : 1),
      (moving ? Math.min(cap, playbackEdge) : cap) / Math.max(w, h),
    );
    return [Math.max(1, Math.round(w * density)), Math.max(1, Math.round(h * density))];
  }
  function draw(exporting = false, plan) {
    const [w, h] = frameDimensions();
    const limit = quality.disabled ? 0 : Number(quality.value);
    const moving =
      sourceTimeline && timeline.playing && !exporting && FilmGraphics.required(editor.sequence);
    const [width, height] = viewportSize(w, h, limit, moving, exporting);
    if (sourceTimeline) {
      $("program").style.width = w + "px";
      $("program").style.height = h + "px";
      try {
        const start = performance.now();
        sequenceJob(timeline.frame, width, height, 0, false, plan).step();
        if (moving) {
          const budget = 780 / Math.min(60, editor.sequence.fps * timeline.speed);
          const elapsed = Math.max(1, performance.now() - start);
          if (elapsed > budget * 1.12 || elapsed < budget * 0.65) {
            const edge = Math.max(width, height) * Math.sqrt(budget / elapsed);
            playbackEdge = Math.max(448, Math.min(1280, Math.round(edge / 64) * 64));
          }
        }
        if (
          limit &&
          !timeline.playing &&
          !exporting &&
          (!plan || plan.layers.some((layer) => !layer.shot.plate))
        ) {
          const job = sequenceJob(timeline.frame, width, height, limit, false, plan);
          trace.start(limit, job.step, reportSamples, traceFailed);
        }
        showFrame();
        return;
      } catch (error) {
        if (active !== "gpu") throw error;
        disableGpu();
        notify("WebGPU stopped. Switched to CPU rendering.");
        return draw(exporting, plan);
      }
    }
    pose(w / h);
    if (active === "gpu") {
      try {
        if (exporting) device.capture(engine, width, height);
        else device.draw(engine, width, height);
        if (!timeline.playing && !exporting) {
          trace.start(
            limit,
            () => device.refine(engine, width, height),
            reportSamples,
            traceFailed,
          );
        }
      } catch (error) {
        console.warn("WebGPU unavailable", error);
        disableGpu();
        notify("WebGPU stopped. Switched to CPU rendering.");
        return draw(exporting);
      }
    } else {
      paintCpu(width, height);
    }
    showFrame();
  }
  function showFrame(frame) {
    const index = frame ?? timeline.frame;
    seek.value = index;
    seek.parentElement.style.setProperty(
      "--played",
      (100 * index) / Math.max(1, timeline.maxFrame) + "%",
    );
    $("frame").value = pad(index);
    if (sourceTimeline) {
      if (frame === undefined) editor.frame = index;
      editor.show(index, timeline.speed, timeline.playing);
      return;
    }
    if (frame === undefined) {
      syncKeyActions(index);
      materials.syncTime();
    }
    if (timeline.duration !== null && document.activeElement !== elapsed) {
      elapsed.value = timeline.seconds(timeline.playing ? index : frame).toFixed(3);
    }
  }
  function syncPlay() {
    const play = timeline.playing;
    $("play").setAttribute("aria-label", play ? "Pause" : "Play");
    $("play")
      .querySelector("use")
      .setAttribute("href", play ? "#pause" : "#start");
  }
  function toggle(play) {
    if (play) {
      if (!sourceTimeline) cameraDraft = false;
      const now = performance.now();
      timeline.play(now);
      if (sourceTimeline) preview.play(editor.sound.track, timeline, notify, now);
    } else {
      preview.stop();
      if (timeline.playing) timeline.seek(timeline.frame);
      timeline.pause();
    }
    syncPlay();
    cancelAnimationFrame(raf);
    raf = 0;
    queueDraw();
  }
  function jump(frame) {
    if (!sourceTimeline) cameraDraft = false;
    toggle(false);
    timeline.seek(frame);
    if (sourceTimeline) editor.frame = timeline.frame;
  }
  function setup(name, restoredTimeline, film = null) {
    editor.sourceMode();
    sourceFilm = film;
    document.body.toggleAttribute("data-film", Boolean(film));
    current = name;
    materials.bind(name === "local" ? localModel : null);
    scene.value = name;
    localHdr = null;
    showProjectAssets();
    $("appearance").reset();
    syncPanels();
    baseFinish = "original";
    resetPartMenu();
    $("optics").reset();
    if (!restoredTimeline && name === "celadon") {
      preferredSamples = "32";
      if (!quality.disabled) quality.value = preferredSamples;
      $("bounces").value = "5";
      restoreCaustics({ denoise: true });
    } else if (!restoredTimeline && name === "local" && localModel?.sample === "lens") {
      preferredSamples = "32";
      if (!quality.disabled) quality.value = preferredSamples;
      $("bounces").value = "4";
      restoreCaustics({ caustics: 65536 });
      if (quality.disabled) notify("Showing the lens in preview. Caustics require WebGPU tracing.");
    } else restoreCaustics();
    syncTracingControls();
    $("keyframes").reset();
    orbit.yaw = name === "planetary" ? 0.12 : 0;
    orbit.pitch = name === "planetary" ? 0.19 : 0;
    orbit.zoom = 1;
    syncFraming();
    optics();
    $("gain").value = "1.00×";
    viewport.classList.remove("picking");
    $("environment").disabled = true;
    $("environment").textContent = "HDR panorama";
    document.body.removeAttribute("data-bright");
    $("degrees").value = "0°";
    $("stops").value = "0.0 EV";
    const scenes = $("gltfScene");
    scenes.replaceChildren();
    for (let i = 0; i < engine.scene_count(); i++)
      scenes.add(new Option(engine.scene_name(i), String(i)));
    $("gltfSceneRow").hidden = scenes.length < 2;
    scenes.value = String(engine.scene_index() ?? "");
    const views = $("gltfCamera");
    views.replaceChildren(new Option("Fit model", ""));
    for (let i = 0; i < engine.camera_count(); i++)
      views.add(new Option(engine.camera_name(i) || "Camera " + (i + 1), String(i)));
    $("gltfCameraRow").hidden = views.length === 1 || Boolean(sourceFilm?.zUp);
    views.value = String(engine.camera_index() ?? "");
    const clips = document.createDocumentFragment();
    const count = engine.clip_count();
    for (let i = 0; i < count; i++) {
      clips.append(new Option(engine.clip_name(i), String(i)));
    }
    clip.replaceChildren(clips);
    $("clipControls").hidden = !count;
    $("loop").checked = restoredTimeline?.loop ?? true;
    setupTimeline(restoredTimeline);
    $("parts").textContent =
      engine.parts().toLocaleString("en-US") + (engine.parts() === 1 ? " part" : " parts");
    const triangles = engine.triangles();
    $("tris").textContent =
      triangles.toLocaleString("en-US") + (triangles === 1 ? " triangle" : " triangles");
  }
  function sceneTimeline(name, duration) {
    if (duration !== undefined) return Timeline.clip(duration);
    if (name === "celadon") return new Timeline(120, 60);
    return new Timeline(name === "planetary" ? 288 : name === "bearing" ? 96 : 192, 24);
  }
  function setupTimeline(restoredTimeline) {
    const duration = engine.clip_duration();
    timeline =
      restoredTimeline ??
      (sourceFilm ? new FilmTimeline(sourceFilm) : sceneTimeline(current, duration));
    if (duration !== undefined) {
      timeline.loop = $("loop").checked;
      clip.value = String(engine.clip_index());
      clip.title = clip.selectedOptions[0].textContent;
      elapsed.max = duration;
      $("duration").value = duration.toFixed(3) + " s";
    }
    timeline.setSpeed(Number($("speed").value), performance.now());
    cameraDraft = false;
    undoTrack = null;
    const saved = cameras.get(trackId());
    if (saved && saved.toJSON().lastFrame !== timeline.maxFrame) {
      // Inactive clips are decoded lazily when selected. Their durations
      // cannot be checked without also decoding the model for each clip.
      cameras.delete(trackId());
      notify("Saved camera keys do not match this clip length. Open a matching camera file.");
    }
    track = cameras.get(trackId()) ?? new CameraTrack(timeline.maxFrame);
    rebuildKeys();
    syncTimeline();
  }
  function syncTimeline() {
    exportOptions();
    for (const id of ["prev", "nextFrame", "seek", "play", "loop", "elapsed"]) {
      $(id).disabled = !timeline.maxFrame;
    }
    seek.max = timeline.maxFrame;
    $("total").textContent = " / " + pad(timeline.maxFrame);
    $("marks").replaceChildren();
    for (let i = 0; i <= 4; i++) {
      const tick = document.createElement("span");
      tick.textContent = pad(Math.min(timeline.maxFrame, Math.round((i * timeline.length) / 4)));
      $("marks").append(tick);
    }
    showFrame();
    toggle(false);
  }
  async function openModel(file) {
    if (!file) return;
    if (/\.ironshot$/i.test(file.name)) return openProject(file);
    const id = ++importId;
    $("file").value = "";
    if (file.size > 128 * 1024 * 1024) {
      notify(`This file is ${Math.ceil(file.size / 1048576)} MiB. The browser accepts 128 MiB per model. Open the original in the native renderer.`);
      return;
    }
    try {
      const bytes = new Uint8Array(await file.arrayBuffer());
      if (id !== importId) return;
      loadModel({ name: file.name, bytes });
      $("notice").hidden = true;
    } catch (e) {
      if (id === importId) notify(e);
    }
  }
  function openFiles(list, film = false) {
    const files = Array.from(list);
    if (!files.length) return;
    if (film || files.some((file) => /\.json$/i.test(file.name)))
      return openProject(files[0], files);
    if (files.length === 1 && PlateAsset.accepts(files[0].name)) {
      $("file").value = "";
      return editor.addPlate(files[0]);
    }
    if (files.length === 1 && /\.wav$/i.test(files[0].name)) {
      $("file").value = "";
      if ($("editor").hidden) $("editSequence").click();
      return editor.sound.add(files[0]);
    }
    if (files.length !== 1)
      return notify("Choose a single file or a film JSON together with its models and media.");
    return openModel(files[0]);
  }
  function loadModel(model, sceneIndex) {
    engine.open(model.name, model.bytes, sceneIndex);
    for (const key of cameras.keys()) if (key.startsWith("local-")) cameras.delete(key);
    setLocalModel(model);
    setup("local");
  }
  const examples = new Map([
    ["coupling", "F6 coupling"],
    ["coated", "F6 thin film"],
    ["patina", "Patina dial"],
    ["flux", "Flux · animated enamel"],
    ["lens", "Lens · glass caustics"],
  ]);
  function setLocalModel(model) {
    localModel = model ? { ...model, sceneIndex: engine.scene_index() } : null;
    scene.querySelector('[value="local"]')?.remove();
    for (const [key, label] of examples) {
      scene.querySelector(`[value="${key}"]`)?.remove();
      scene.add(new Option(label, model?.sample === key ? "local" : key));
    }
    if (model && !model.sample) scene.add(new Option(model.name, "local"));
  }
  function openExample(sample) {
    let binary;
    if (sample === "lens") binary = atob("__LENS__");
    else if (sample === "flux") binary = atob("__FLUX__");
    else if (sample === "patina") binary = atob("__PATINA__");
    else binary = atob(sample === "coated" ? "__COATED__" : "__COUPLING__") + atob("__ASSEMBLY__");
    const bytes = Uint8Array.from(binary, (c) => c.charCodeAt(0));
    loadModel({ name: sample + ".glb", bytes, sample });
    engine.select_camera(0);
    $("gltfCamera").value = "0";
    queueDraw();
  }
  function showProjectAssets() {
    if (editor.sequence.length) {
      $("projectAssets").hidden = false;
      $("projectAssets").textContent =
        editor.sound.track.clips.length || editor.sequence.plateGrade
          ? "Saved projects include complete media files, even for trimmed clips, and all scene assets."
          : "Saved projects include the source, all shots and their local files.";
      return;
    }
    const assets = [];
    if (current === "local") assets.push("model");
    if (localHdr) assets.push("HDR");
    $("projectAssets").hidden = !assets.length;
    $("projectAssets").textContent = "Saved projects include the " + assets.join(" and ") + ".";
  }
  const exportFields = [
    "format",
    "resolution",
    "frameStep",
    "animationSamples",
    "gifSize",
    "movieSize",
  ];
  function snapshot() {
    const source = sourceTimeline ?? timeline;
    const model = current === "local" ? localModel : null;
    const otherTracks = [];
    if (model && engine.clip_count()) {
      for (const [id, camera] of cameras) {
        if (id.startsWith("local-") && id !== trackId())
          otherTracks.push([Number(id.slice(6)), camera]);
      }
    }
    const state = {
      scene: current,
      model: model?.name ?? null,
      hdr: localHdr?.name ?? null,
      clip: engine.clip_index() ?? null,
      gltfScene: engine.scene_index() ?? null,
      gltfCamera: engine.camera_index() ?? null,
      film: sourceFilm ?? undefined,
      clipDuration: engine.clip_duration(),
      frame: source.frame,
      seconds: source.duration === null ? null : source.seconds(),
      loop: source.loop,
      speed: speedText(source),
      camera: cameraControls(),
      draft: cameraDraft,
      track,
      otherTracks,
      studio: {
        light: $("light").value,
        ...panels(),
        strength: Number($("strength").value),
        angle: Number($("angle").value),
        ev: Number($("ev").value),
        floor: $("floor").checked,
        bounces: Number($("bounces").value),
        ...($("guiding").value !== "0" && { guiding: Number($("guiding").value) }),
        ...causticOptions(),
        ...(explicitDenoise && { denoise: $("denoise").checked }),
        finish: baseFinish,
        part: Number(part.value),
        parts: Array.from(part.options)
          .slice(1)
          .map((option) => {
            const id = Number(option.value);
            return [id, overrides.get(id) ?? "inherit"];
          }),
      },
      output: {
        backend: active,
        quality: preferredSamples,
        ...Object.fromEntries(exportFields.map((id) => [id, $(id).value])),
      },
    };
    return { state: JSON.parse(JSON.stringify(state)), model: model?.bytes, hdr: localHdr?.bytes };
  }
  function saveProject() {
    if (busy) return;
    try {
      if (timeline.playing) toggle(false);
      const project = snapshot();
      if (sourceTimeline) editor.frame = timeline.frame;
      if (editor.sequence.length) {
        const { sequence, edit, soundtrack } = editor.document();
        downloadBlob(
          ViewerProject.packSequence(project, sequence, edit, soundtrack),
          "sequence.ironshot",
        );
      } else {
        downloadBlob(
          ViewerProject.pack(project.state, project.model, project.hdr),
          basename() + ".ironshot",
        );
      }
    } catch (error) {
      notify("Could not save project. " + error);
    }
  }
  function saveFilm(bundle) {
    if (busy) return;
    try {
      if (timeline.playing) toggle(false);
      const filmEdit = editor.document();
      let sequence = filmEdit.sequence,
        speed = Number(filmEdit.edit.speed);
      if (!sequence.length) {
        if (cameraDraft) throw Error("Record camera changes with K first.");
        const project = snapshot();
        sequence = new ShotSequence(
          [
            {
              name: "Source",
              project,
              first: 0,
              last: timeline.length - 1,
              rate: 1,
              transition: "cut",
              overlap: 12,
            },
          ],
          timeline.clock,
        );
        speed = timeline.speed;
      }
      const film = FilmProject.write(sequence, speed, filmEdit.soundtrack, bundle);
      const blob = bundle
        ? filmArchive(film)
        : new Blob([film.bytes], { type: "application/json" });
      downloadBlob(blob, bundle ? "film.zip" : "film.json");
      const tip = bundle
        ? "Extract the ZIP before rendering film.json."
        : film.assets.size
          ? "Place film.json beside its models and media files."
          : "Saved film.json.";
      $("studio").open = false;
      notify([tip, ...film.notices].join(" "));
    } catch (error) {
      $("studio").open = false;
      notify("Cannot save native film. " + (error.message ?? error));
    }
  }
  // Stage all fallible imports in a separate player. A corrupt asset or a
  // missing clip cannot replace the current model or its camera keys.
  function prepareProject({ state, model, hdr }, shaderEdit = false) {
    const player = new wasm_bindgen.Player(state.scene === "local" ? "bearing" : state.scene);
    try {
      if (
        state.film?.variant != null &&
        (!Number.isInteger(state.film.variant) ||
          state.film.variant < 0 ||
          state.film.variant > 32767)
      )
        throw Error("Invalid glTF variant index.");
      if (state.model && state.film)
        player.open_film(
          state.model,
          model,
          state.gltfScene ?? undefined,
          state.clip ?? undefined,
          state.film.variant ?? undefined,
        );
      else if (state.model) player.open(state.model, model, state.gltfScene ?? undefined);
      if (state.gltfCamera != null) player.select_camera(state.gltfCamera);
      // Adding the first shader key to a static asset creates a clip.
      // Removing the last one restores the static turntable timeline.
      if (shaderEdit && !state.film && (state.clip !== null) !== Boolean(player.clip_count())) {
        state.clip = player.clip_index() ?? null;
        state.clipDuration = player.clip_duration();
        const target = sceneTimeline(state.scene, state.clipDuration);
        state.frame = Math.min(state.frame, target.maxFrame);
        state.seconds = target.duration === null ? null : target.seconds(state.frame);
        state.track.lastFrame = target.maxFrame;
      }
      if ((state.clip !== null) !== Boolean(player.clip_count()))
        throw Error("Missing or unexpected animation clip.");
      if (state.clip !== null) {
        if (state.clip >= player.clip_count()) throw Error("Unknown animation clip.");
        player.select_clip(state.clip);
      }
      if (state.hdr) player.environment(hdr);
      const t = state.film
        ? new FilmTimeline(state.film)
        : sceneTimeline(state.scene, player.clip_duration());
      if (state.film) player.film_settings(state.film.world, state.film.zUp, state.film.grade);
      // Legacy viewer projects did not serialize a clip's exact duration.
      if (state.clip !== null) state.clipDuration = player.clip_duration();
      if (state.frame > t.maxFrame || (state.seconds === null) !== (t.duration === null))
        throw Error("Frame is outside this timeline.");
      if (state.seconds !== null && state.seconds !== t.seconds(state.frame)) {
        if (state.seconds > t.duration) throw Error("Time exceeds clip duration.");
        t.seekSeconds(state.seconds);
        if (t.frame !== state.frame) throw Error("Clip frame and time disagree.");
      } else t.seek(state.frame);
      t.loop = state.loop;
      const activeTrack = CameraTrack.fromObject(state.track, t.maxFrame);
      const others = new Map();
      for (const pair of state.otherTracks) {
        if (!Array.isArray(pair) || pair.length !== 2) throw Error("Invalid camera track.");
        const [index, data] = pair;
        if (
          !Number.isSafeInteger(index) ||
          index < 0 ||
          index >= player.clip_count() ||
          index === state.clip ||
          others.has(index) ||
          !Number.isSafeInteger(data?.lastFrame) ||
          data.lastFrame < 0
        )
          throw Error("Unknown or repeated camera track.");
        others.set(index, CameraTrack.fromObject(data, data.lastFrame));
      }
      const look = state.studio;
      player.look(
        look.finish,
        look.light,
        look.ev,
        look.angle,
        look.floor,
        look.strength,
        look.spread,
        look.light_shape,
      );
      player.part_finishes(JSON.stringify(look.parts));
      const camera = state.draft ? state.camera : (activeTrack.sample(t.frame) ?? state.camera);
      player.framing(
        camera.panX / 100,
        camera.panY / 100,
        (camera.roll * Math.PI) / 180,
        activeTrack.turntable,
      );
      player.pose(
        t.phase(),
        viewport.clientWidth / Math.max(1, viewport.clientHeight),
        camera.yaw,
        camera.pitch,
        camera.zoom,
        camera.ortho,
      );
      player.lens(camera.aperture / 100, camera.focus / 100);
      return { player, timeline: t, activeTrack, others };
    } catch (error) {
      player.free();
      throw error;
    }
  }
  function openStudy(study) {
    const asset = (name, data, type) =>
      new File([Uint8Array.from(atob(data), (c) => c.charCodeAt(0))], name, { type });
    if (study !== "titles") {
      const source = "__MOTION_FILES__";
      const target = {
        shutter: { marker: "swipe", shot: "card1" },
        motion: { marker: "fan", shot: "card3" },
        retime: { marker: "rush", shot: "assembly" },
        events: { marker: "rush", shot: "assembly" },
        pin: { marker: "swing", shot: "drawing" },
        weave: { marker: "rise", shot: "weave" },
      };
      const files = source
        .filter(([name]) => {
          if (study === "pin" || study === "weave")
            return name === study + ".json" || name === (study === "pin" ? "deck.track" : "weave.track");
          if (name.endsWith(".track")) return false;
          if (study === "retime" || study === "events")
            return name === study + ".json" || name === "coupling.webm";
          return !Object.hasOwn(target, name.split(".")[0]) || name === study + ".json";
        })
        .map((args) => asset(...args));
      return openProject(files[0], files, target[study]);
    }
    const film = asset("coating.json", "__TITLE_EDIT__", "application/json");
    return openProject(film, [film, asset("coated.webm", "__TITLE_PLATE__", "video/webm")], {
      marker: "explode",
      shot: "titlecard",
    });
  }
  async function openProject(file, filmFiles, showcase = false) {
    if (!file) return;
    const id = ++importId;
    $("studio").open = false;
    $("file").value = $("projectFile").value = "";
    try {
      const project = filmFiles
        ? await FilmProject.read(filmFiles, snapshot().state.output)
        : await ViewerProject.unpack(file);
      if (id !== importId) return;
      FilmGraphics.validate(project.sequence);
      if (showcase) {
        project.edit.frame = project.sequence.meta.markers[showcase.marker];
        project.edit.selected = project.sequence.items.findIndex(
          (shot) => shot.name === showcase.shot,
        );
      }
      // Check every referenced camera and model before touching the active
      // source. Drop staged players one at a time to bound the live set.
      for (const { index, shot } of project.sequence?.entries ?? []) {
        if (shot.plate) continue;
        try {
          prepareProject(shot.project).player.free();
        } catch (error) {
          throw Error("Shot " + (index + 1) + ". " + (error.message ?? error));
        }
        await new Promise((resolve) => requestAnimationFrame(resolve));
        if (id !== importId) return;
      }
      const ready = prepareProject(project);
      editor.sourceMode();
      activateProject(project, ready, false, Boolean(showcase));
      editor.restore(project);
      if (
        project.state.studio.caustics > ViewerProject.photonLimit ||
        project.sequence?.items.some(
          (shot) => shot.project?.state.studio.caustics > ViewerProject.photonLimit,
        )
      )
        notify(photonLimitNotice);
      else if (filmFiles && !showcase)
        notify(
          "Opened " +
            project.sequence.items.length +
            " shots at " +
            project.sequence.clock +
            " fps." +
            (project.warning ? " " + project.warning : ""),
        );
    } catch (error) {
      if (id === importId) notify("Could not open project. " + error);
    }
  }
  function activateProject(project, ready, editing = false, showcase = false) {
    const { state, model, hdr } = project;
    const { output, studio } = state;
    toggle(false);
    engine.free();
    engine = ready.player;
    setLocalModel(state.model ? { name: state.model, bytes: model, sample: project.sample } : null);
    cameras.clear();
    const activeId = state.scene === "local" ? "local-" + (state.clip ?? "static") : state.scene;
    cameras.set(activeId, ready.activeTrack);
    for (const [index, camera] of ready.others) cameras.set("local-" + index, camera);
    $("speed").value = state.speed;
    setup(state.scene, ready.timeline, state.film);
    if (state.hdr) {
      localHdr = { name: state.hdr, bytes: hdr };
      $("environment").disabled = false;
      $("environment").textContent = state.hdr;
    }
    showProjectAssets();
    baseFinish = studio.finish;
    const options = document.createDocumentFragment();
    for (const [id, finish] of studio.parts) {
      options.append(new Option(`Part ${id}`, String(id)));
      if (finish !== "inherit") overrides.set(id, finish);
    }
    part.append(options);
    part.value = String(studio.part);
    syncFinish();
    $("floor").checked = studio.floor;
    $("spread").value = studio.spread ?? "";
    $("lightShape").value = studio.light_shape ?? "";
    $("guiding").value = String(studio.guiding ?? 0);
    restoreCaustics(studio);
    for (const field of ["light", "angle", "ev", "strength", "bounces"])
      $(field).value = studio[field];
    followCamera(state.camera);
    cameraDraft = state.draft;
    if (editing) {
      syncTracingControls();
      applyLook();
      return;
    }
    preferredSamples = output.quality;
    useBackend(output.backend === "gpu" && backend.options[0].disabled ? "cpu" : output.backend);
    for (const field of exportFields) $(field).value = output[field];
    const fallback = [];
    if (active !== output.backend) fallback.push("Switched to CPU.");
    if (output.format === "webm" && $("webm").disabled) {
      $("format").value = "gif";
      fallback.push("WebM unavailable. Selected GIF.");
    }
    syncTracingControls();
    exportOptions();
    applyLook();
    if (!showcase || fallback.length) notify(["Project opened.", ...fallback].join(" "));
  }
  function stillSize() {
    const edge = Number($("resolution").value);
    const canvas = sourceTimeline && editor.sequence.meta.size;
    $("resolution").options[0].textContent = canvas ? "Project canvas" : "Current view";
    const size = outputSize(
      ...(canvas || frameDimensions()),
      edge || (canvas ? Math.max(...canvas) : 1),
    );
    $("imageSize").hidden = !edge && !canvas;
    $("imageSize").textContent = size.join(" × ") + " px";
    return size;
  }
  function animationSize(movie) {
    const dimensions = outputSize(
      ...frameDimensions(),
      Number($(movie ? "movieSize" : "gifSize").value),
    );
    // The chroma planes in the VP8 stream are subsampled in both axes.
    return movie ? dimensions.map((x) => x + (x % 2)) : dimensions;
  }
  function exportOptions() {
    lightSize();
    const format = $("format").value;
    const movie = format === "webm";
    $("pngOptions").hidden = format !== "png";
    $("animationOptions").hidden = format === "png";
    $("gifSize").parentElement.hidden = movie;
    $("movieSize").parentElement.hidden = !movie;
    if (format !== "png") {
      const step = Number($("frameStep").value);
      $("imageSize").hidden = false;
      try {
        const { clock, frames } = animationPlan(timeline, step, movie);
        $("imageSize").textContent =
          `${animationSize(movie).join(" × ")} px · ${frames} frames · ${clock} fps`;
      } catch (error) {
        $("imageSize").textContent = error.message;
      }
      if (sourceTimeline && editor.sound.track.clips.length)
        $("imageSize").textContent += movie ? " · Opus stereo" : " · Silent GIF";
    } else stillSize();
    if (!busy) exportState(false);
  }
  function exportState(running) {
    busy = running;
    $("exportPasses").disabled = busy;
    $("saveProject").disabled = busy;
    $("saveFilm").disabled = $("saveBundle").disabled = busy;
    document.body.toggleAttribute("data-exporting", busy);
    const button = $("export");
    button.classList.toggle("busy", busy);
    const format = $("format").value;
    const label = busy
      ? "Cancel render"
      : "Export " + (format === "webm" ? "WebM" : format.toUpperCase());
    button.title = label;
    button.setAttribute("aria-label", label);
    button.querySelector("span").textContent = label;
  }
  function basename() {
    if (sourceTimeline) return "sequence";
    return current === "local" ? localModel.name.split(".").slice(0, -1).join(".") : current;
  }
  function renderAnimation() {
    if (!sourceTimeline && cameraDraft)
      return notify("Press K to record this camera change or seek to discard it.");
    $("notice").hidden = true;
    toggle(false);
    cancelAnimationFrame(raf);
    raf = 0;
    const movie = $("format").value === "webm";
    const format = movie ? "WebM" : "GIF";
    const [width, height] = animationSize(movie);
    const { clock, frames, step } = animationPlan(timeline, Number($("frameStep").value), movie);
    const limit = Number($("animationSamples").value);
    // Copy the GPU canvas while its current texture is still presented.
    // CPU frames already have directly accessible RGBA bytes.
    let reader;
    if (!sourceTimeline && active === "gpu") {
      const canvas = document.createElement("canvas");
      canvas.width = width;
      canvas.height = height;
      reader = canvas.getContext("2d", { willReadFrequently: !movie });
      if (!reader) throw Error("Could not read rendered frames.");
    }
    const encoder = movie
      ? new WebMovie(
          width,
          height,
          clock,
          sourceTimeline && editor.sound.track.clips.length
            ? {
                track: editor.sound.track,
                fps: timeline.clock.scaled(timeline.speed),
                length: timeline.length,
                frames,
              }
            : null,
        )
      : wasm_bindgen.GifEncoder.with_rate(width, height, clock.n, clock.d);
    const job = { encoder, raf: 0 };
    animation = job;
    exportState(true);
    let index = 0;
    let posed = false;
    let composite;
    function report(samples) {
      const fraction = (index + (limit ? samples / limit : 0)) / frames;
      progress.hidden = false;
      progress.value =
        `${format} · ${Math.min(index + 1, frames)} / ${frames} frames` +
        (limit ? ` · ${samples} / ${limit} spp` : "");
      progress.style.setProperty("--ratio", fraction);
    }
    async function tick() {
      try {
        if (movie && encoder.busy) {
          job.raf = requestAnimationFrame(tick);
          return;
        }
        if (!posed) {
          if (sourceTimeline) {
            const plan = editor.sequence.plateGrade
              ? await compositor.resolveFrame(
                  editor.sequence,
                  index * step,
                  () => animation === job,
                )
              : undefined;
            if (animation !== job) return;
            composite = sequenceJob(index * step, width, height, limit, true, plan);
          } else pose(width / height, index * step);
          showFrame(index * step);
          posed = true;
        }
        let pixels;
        if (composite) {
          const samples = composite.step();
          if (samples < limit) {
            report(samples);
            job.raf = requestAnimationFrame(tick);
            return;
          }
          if (!movie) pixels = composite.pixels;
        } else if (reader) {
          if (limit) {
            const samples = device.refine(engine, width, height);
            report(samples);
            if (samples < limit) {
              job.raf = requestAnimationFrame(tick);
              return;
            }
          } else device.capture(engine, width, height);
          reader.drawImage(gpu, 0, 0);
          if (!movie) pixels = reader.getImageData(0, 0, width, height).data;
        } else {
          const rgba = paintCpu(width, height);
          if (!movie) pixels = rgba.slice();
        }
        if (movie) encoder.push(composite ? $("program") : (reader?.canvas ?? cpu), index);
        else encoder.push(pixels);
        index++;
        if (index === frames) {
          if (movie) {
            progress.value = "Finishing WebM…";
            const blob = await encoder.finish(frames);
            if (animation !== job) return;
            downloadBlob(blob, basename() + ".webm");
          } else {
            job.encoder = null;
            const bytes = encoder.finish();
            downloadBlob(new Blob([bytes], { type: "image/gif" }), basename() + ".gif");
          }
          queueDraw();
          return;
        }
        posed = false;
        report(0);
        job.raf = requestAnimationFrame(tick);
      } catch (error) {
        if (animation !== job) return;
        notify(`Could not export ${format}. ${error}`);
        queueDraw();
      }
    }
    report(0);
    job.raf = requestAnimationFrame(tick);
  }
  function lightSize() {
    const hidden = !!sourceTimeline || quality.disabled || !Number(quality.value);
    $("lightOptions").hidden = hidden;
    if (hidden) return;
    const size = outputSize(
      Math.max(1, viewport.clientWidth),
      Math.max(1, viewport.clientHeight),
      Number($("passSize").value),
    );
    const mb = Math.ceil((size[0] * size[1] * 136 + 16 * size[1] + 2048) / 1e6);
    $("passInfo").textContent =
      `Beauty + 10 linear passes · ${size.join(" × ")} px · about ${mb} MB`;
    return size;
  }
  async function renderPasses(event) {
    event.preventDefault();
    const size = lightSize();
    if (busy || !size) return;
    const [width, height] = size;
    const samples = Number(quality.value);
    $("notice").hidden = true;
    toggle(false);
    cancelAnimationFrame(raf);
    raf = 0;
    const ticket = revision;
    exportState(true);
    try {
      pose(width / height);
      const job = device.light_passes(engine, width, height, samples, $("passAlpha").checked);
      const blob = await lightPassFile(
        job,
        height,
        () => ticket === revision,
        (row) => {
          progress.hidden = false;
          progress.value = `EXR · ${samples} spp · ${row} / ${height} rows`;
          progress.style.setProperty("--ratio", row / height);
        },
      );
      if (blob && ticket === revision)
        downloadBlob(blob, basename() + "-" + pad(timeline.frame) + ".exr");
    } catch (error) {
      if (ticket === revision) notify("Could not export lighting passes. " + error);
    } finally {
      if (ticket === revision) queueDraw();
    }
  }
  async function renderStill(viewSize) {
    $("notice").hidden = true;
    toggle(false);
    cancelAnimationFrame(raf);
    raf = 0;
    const [width, height] =
      viewSize ??
      (Number($("resolution").value) || (sourceTimeline && editor.sequence.meta.size)
        ? stillSize()
        : outputSize(
            Math.max(1, viewport.clientWidth),
            Math.max(1, viewport.clientHeight),
            Math.max(
              1,
              Math.min(
                2048,
                Math.max(viewport.clientWidth, viewport.clientHeight) * devicePixelRatio,
              ),
            ),
          ));
    const ticket = revision;
    let plan;
    if (sourceTimeline && editor.sequence.plateGrade) {
      exportState(true);
      try {
        plan = await compositor.resolveFrame(
          editor.sequence,
          timeline.frame,
          () => ticket === revision,
        );
      } catch (error) {
        if (ticket === revision) throw error;
      }
      if (ticket !== revision) return;
    }
    const composite = sourceTimeline
      ? sequenceJob(timeline.frame, width, height, Number(quality.value), false, plan)
      : null;
    if (!composite) pose(width / height);
    if (active === "gpu" && Number(quality.value)) {
      // Reuse the viewport surface at output resolution. A control change
      // cancels the job before any partial file can be downloaded.
      exportState(true);
      const report = (count, limit) => {
        progress.hidden = false;
        progress.value = `PNG · ${width} × ${height} · ${count} / ${limit} spp`;
        progress.style.setProperty("--ratio", count / limit);
        if (count === limit) {
          download(composite);
          queueDraw();
        }
      };
      const limit = Number(quality.value);
      report(0, limit);
      trace.start(
        limit,
        composite?.step ?? (() => device.refine(engine, width, height)),
        report,
        (error) => {
          notify("Could not render this PNG. " + error);
          queueDraw();
        },
        0,
      );
      return;
    }
    if (composite) composite.step();
    else if (active === "gpu") device.capture(engine, width, height);
    else paintCpu(width, height);
    download(composite);
    queueDraw();
  }
  async function save() {
    try {
      if (busy) return queueDraw();
      if ($("format").value !== "png") return renderAnimation();
      if (
        Number($("resolution").value) ||
        (sourceTimeline && (editor.sequence.plateGrade || editor.sequence.meta.size))
      )
        return await renderStill();
      // A raster fallback would silently lose the photon pass when Save
      // is pressed before the first sample, including just after a seek.
      const limit = Number(quality.value);
      if (active === "gpu" && trace.samples < limit) {
        const photons = sourceTimeline
          ? editor.sequence
              .sample(timeline.frame)
              .layers.some(({ shot }) => shot.project?.state.studio.caustics)
          : $("caustics").value !== "0";
        if (photons) return await renderStill(viewportSize(...frameDimensions(), limit));
      }
      if (sourceTimeline) {
        if (timeline.playing || !trace.samples) {
          toggle(false);
          draw(true);
        }
      } else if (active === "gpu" && trace.samples > 0) {
        // Present the existing accumulation again in the same task as toBlob.
        device.snapshot(engine, gpu.width, gpu.height);
      } else {
        toggle(false);
        draw(true);
      }
      download();
    } catch (e) {
      notify("Could not export this frame. " + e);
      queueDraw();
    }
  }
  function download(composite) {
    const canvas = sourceTimeline ? $("program") : active === "gpu" ? gpu : cpu;
    const filename = basename() + "-" + pad(timeline.frame) + ".png";
    if (composite?.png) {
      downloadBlob(new Blob([composite.png()], { type: "image/png" }), filename);
      return;
    }
    // Request the snapshot before WebGPU presents and releases the texture.
    canvas.toBlob((blob) => {
      if (!blob) {
        notify("This browser could not export the canvas.");
        return;
      }
      downloadBlob(blob, filename);
    }, "image/png");
  }
  function downloadBlob(blob, filename) {
    const a = document.createElement("a");
    a.download = filename;
    a.href = URL.createObjectURL(blob);
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 30000);
  }
  try {
    await wasm_bindgen({
      module_or_path: Uint8Array.from(atob("__WASM__"), (c) => c.charCodeAt(0)),
    });
    engine = new wasm_bindgen.Player("bearing");
    orbit = new OrbitControls(viewport, cameraChanged);
    useBackend("cpu");
    setLocalModel(null);
    setup("bearing");
    backend.disabled = true;
    $("open").onclick = () => $("file").click();
    $("sampleFilm").onclick = () => openStudy("titles");
    $("sampleMotion").onclick = () => openStudy("motion");
    $("sampleShutter").onclick = () => openStudy("shutter");
    $("sampleRetime").onclick = () => openStudy("retime");
    $("sampleEvents").onclick = () => openStudy("events");
    $("samplePin").onclick = () => openStudy("pin");
    $("sampleWeave").onclick = () => openStudy("weave");
    $("file").onchange = (event) => openFiles(event.target.files);
    for (const [button, input] of [
      ["openFilm", "filmFiles"],
      ["openFilmFolder", "filmFolder"],
    ]) {
      $(button).onclick = () => $(input).click();
      $(input).onchange = (event) => {
        openFiles(event.target.files, true);
        event.target.value = "";
      };
    }
    $("openFilmFolder").hidden = !("webkitdirectory" in $("filmFolder"));
    $("saveFilm").onclick = () => saveFilm(false);
    $("saveBundle").onclick = () => saveFilm(true);
    $("openProject").onclick = () => $("projectFile").click();
    $("projectFile").onchange = (event) => openProject(event.target.files[0]);
    $("saveProject").onclick = saveProject;
    $("export").onclick = save;
    $("lightOptions").onsubmit = renderPasses;
    $("lightOptions").onchange = () => {
      if (busy) queueDraw();
      lightSize();
    };
    $("play").onclick = () => toggle(!timeline.playing);
    $("prev").onclick = () => jump(timeline.frame - 1);
    $("nextFrame").onclick = () => jump(timeline.frame + 1);
    $("fitView").onclick = () => orbit.reset();
    $("in").onclick = () => orbit.zoomBy(1.25);
    $("out").onclick = () => orbit.zoomBy(0.8);
    $("projection").onchange = () => {
      syncTracingControls();
      cameraChanged();
    };
    WebMovie.supported().then((available) => {
      $("webm").disabled = !available;
      if (!available) {
        $("webm").textContent = "WebM unavailable";
        $("webm").title = "WebM export requires the WebCodecs VP8 encoder.";
      }
    });
    for (const id of exportFields) {
      $(id).onchange = () => {
        if (busy) queueDraw();
        exportOptions();
      };
    }
    for (const id of ["tune", "motion", "filmToggle"]) {
      const button = $(id);
      const panel = $(button.getAttribute("aria-controls"));
      button.onclick = () => {
        panel.hidden = !panel.hidden;
        button.setAttribute("aria-expanded", String(!panel.hidden));
      };
    }
    $("quickKey").onclick = $("recordKey").onclick = recordKey;
    $("removeKey").onclick = () => editTrack((keys) => keys.remove(timeline.frame));
    $("keyframes").onsubmit = (event) => {
      event.preventDefault();
      const target = $("moveFrame").valueAsNumber;
      editTrack((keys) => {
        keys.move(timeline.frame, target);
        timeline.seek(target);
      });
    };
    $("clearKeys").onclick = () => {
      const empty = new CameraTrack(timeline.maxFrame);
      empty.turntable = track.turntable;
      commitTrack(empty);
    };
    $("undoKey").onclick = () => {
      if (undoTrack) commitTrack(CameraTrack.read(undoTrack, timeline.maxFrame), null);
    };
    $("keyList").onchange = (event) => {
      if (event.target.value) jump(Number(event.target.value));
    };
    $("ease").onchange = () => {
      const key = track.at(timeline.frame);
      if (key && !cameraDraft) editTrack((keys) => keys.set(key.frame, key, $("ease").value));
    };
    $("turntable").onchange = () =>
      editTrack((keys) => {
        keys.turntable = $("turntable").checked;
      });
    $("keyframes").oninput = (event) => {
      if (event.target.type !== "range") return;
      if (event.target.id === "scale") orbit.zoom = Number(event.target.value) / 100;
      cameraChanged();
    };
    $("loadKeys").onclick = () => $("keyFile").click();
    $("keyFile").onchange = (event) => {
      const file = event.target.files[0];
      event.target.value = "";
      openTrack(file);
    };
    $("saveKeys").onclick = () => {
      if (cameraDraft) return notify("Press K to record this camera change or seek to discard it.");
      downloadBlob(
        new Blob([JSON.stringify(track, null, 2)], { type: "application/json" }),
        basename() + "-camera.json",
      );
    };
    $("optics").onsubmit = (event) => {
      event.preventDefault();
      $("causticRadius").blur();
    };
    $("causticRadius").onblur = () => {
      $("causticRadius").value = causticRadius || "";
    };
    $("optics").oninput = (event) => {
      if (event.target.id === "denoise") {
        explicitDenoise = true;
        if (sourceTimeline || busy) return queueDraw();
        if (active === "gpu" && !quality.disabled && Number(quality.value)) {
          try {
            device.set_denoise(event.target.checked);
            if (trace.samples > 0) device.snapshot(engine, gpu.width, gpu.height);
          } catch (error) {
            traceFailed(error);
          }
        }
        return;
      }
      optics();
      if (event.target.id === "causticRadius") {
        const field = event.target;
        const radius = field.value || field.validity.badInput ? field.valueAsNumber : 0;
        try {
          ViewerProject.causticSettings(Number($("caustics").value), radius === 0 ? undefined : radius);
          causticRadius = radius;
        } catch (error) {
          notify(error.message);
          return;
        }
        queueDraw();
      } else if (["bounces", "guiding", "caustics"].includes(event.target.id)) {
        if (event.target.id === "caustics") explicitPhotons = true;
        syncTracingControls();
        $("guideHelp").textContent = "Training runs on the CPU once per view. Enable for difficult indirect light.";
        queueDraw();
      } else cameraChanged();
    };
    function startPick(kind) {
      toggle(false);
      $("studio").open = false;
      viewport.dataset.pick = kind;
      viewport.classList.add("picking");
      notify(
        kind === "part"
          ? "Click a part to change its finish. Escape cancels."
          : "Click a model surface to focus. Escape cancels.",
      );
    }
    $("pickFocus").onclick = () => startPick("focus");
    $("pickPart").onclick = () => startPick("part");
    viewport.addEventListener("pointerdown", pickSurface, { capture: true });
    quality.onchange = () => {
      preferredSamples = quality.value;
      syncTracingControls();
      queueDraw();
    };
    $("appearance").oninput = (event) => {
      if (event.target === part) return syncFinish();
      if (event.target === $("finish")) return changeFinish();
      applyLook();
    };
    $("clearParts").onclick = () => {
      clearParts();
      queueDraw();
    };
    $("loadHdr").onclick = () => $("hdrFile").click();
    $("hdrFile").onchange = async (event) => {
      const file = event.target.files[0];
      event.target.value = "";
      if (!file) return;
      if (file.size > 16 * 1024 * 1024) return notify("Choose an HDR file no larger than 16 MiB.");
      const shot = timeline;
      try {
        const bytes = new Uint8Array(await file.arrayBuffer());
        if (shot !== timeline) return;
        engine.environment(bytes);
        localHdr = { name: file.name, bytes };
        showProjectAssets();
        $("environment").disabled = false;
        $("environment").textContent = file.name;
        $("light").value = "hdri";
        applyLook();
      } catch (error) {
        notify(error);
      }
    };
    $("restore").onclick = () => {
      $("appearance").reset();
      baseFinish = "original";
      clearParts();
      $("optics").reset();
      restoreCaustics();
      syncTracingControls();
      optics();
      applyLook();
    };
    document.addEventListener("pointerdown", (event) => {
      if (!$("studio").contains(event.target)) {
        $("studio").open = false;
        $("selected").hidden = true;
      }
      if (!viewport.contains(event.target)) viewport.classList.remove("picking");
    });
    backend.onchange = () => {
      useBackend(backend.value);
      queueDraw();
    };
    $("speed").onchange = (e) => {
      const now = preview.time(performance.now());
      timeline.setSpeed(Number(e.target.value), now);
      if (sourceTimeline) {
        editor.speed = e.target.value;
        preview.play(editor.sound.track, timeline, notify, now);
        editor.sound.refresh();
      }
      exportOptions();
      queueDraw();
    };
    seek.oninput = () => jump(Number(seek.value));
    $("gltfScene").onchange = (event) => {
      try {
        ++importId;
        loadModel(localModel, Number(event.target.value));
      } catch (error) {
        event.target.value = String(engine.scene_index());
        notify(error);
      }
    };
    $("gltfCamera").onchange = (event) => {
      const value = event.target.value;
      try {
        engine.select_camera(value === "" ? undefined : Number(value));
        $("turntableRow").hidden = Boolean(engine.clip_count()) || value !== "";
        queueDraw();
      } catch (error) {
        event.target.value = String(engine.camera_index() ?? "");
        notify(error);
      }
    };
    clip.onchange = () => {
      try {
        engine.select_clip(Number(clip.value));
        setupTimeline();
        applyLook();
      } catch (error) {
        clip.value = String(engine.clip_index());
        notify(error);
      }
    };
    elapsed.onfocus = () => toggle(false);
    elapsed.onchange = () => {
      cameraDraft = false;
      if (Number.isFinite(elapsed.valueAsNumber)) timeline.seekSeconds(elapsed.valueAsNumber);
      elapsed.value = timeline.seconds().toFixed(3);
      toggle(false);
    };
    elapsed.onkeydown = (event) => {
      if (event.key === "Enter") elapsed.blur();
    };
    $("loop").onchange = () => {
      timeline.loop = $("loop").checked;
    };
    scene.onchange = () => {
      importId++;
      try {
        if (examples.has(scene.value)) return openExample(scene.value);
        if (scene.value === "local") {
          engine.open(localModel.name, localModel.bytes, localModel.sceneIndex);
          if (localModel.sample) engine.select_camera(0);
        } else engine.example(scene.value);
        setup(scene.value);
      } catch (error) {
        scene.value = current;
        notify(error);
      }
    };
    $("fullscreen").hidden = !document.fullscreenEnabled;
    $("fullscreen").onclick = async () => {
      try {
        if (document.fullscreenElement) await document.exitFullscreen();
        else await document.documentElement.requestFullscreen();
      } catch (e) {
        notify(e);
      }
    };
    window.addEventListener("keydown", (e) => {
      if ($("rampDialog").open) return;
      if (e.target.closest("#editor input,#editor textarea,#editor select,#filmFps")) return;
      if (
        !sourceTimeline &&
        e.code === "KeyK" &&
        !e.ctrlKey &&
        !e.metaKey &&
        !e.altKey &&
        e.target !== elapsed
      ) {
        if (!e.repeat) recordKey();
        e.preventDefault();
        return;
      }
      if (e.code === "Escape" && (busy || viewport.classList.contains("picking"))) {
        viewport.classList.remove("picking");
        $("notice").hidden = true;
        queueDraw();
        return;
      }
      if (e.code === "Escape" && $("studio").open) {
        $("studio").open = false;
        $("selected").hidden = true;
        $("studio").querySelector("summary").focus();
        return;
      }
      if ($("studio").contains(e.target)) return;
      if (e.target.matches("input,select") || e.altKey || e.metaKey || e.ctrlKey) return;
      switch (e.code) {
        case "Space":
          if (!e.repeat) toggle(!timeline.playing);
          break;
        case "ArrowLeft":
          jump(timeline.frame - 1);
          break;
        case "ArrowRight":
          jump(timeline.frame + 1);
          break;
        case "KeyR":
          if (!sourceTimeline) orbit.reset();
          break;
        default:
          return;
      }
      e.preventDefault();
    });
    window.addEventListener("dragover", (e) => {
      e.preventDefault();
      $("drop").hidden = false;
    });
    window.addEventListener("dragleave", (e) => {
      if (!e.relatedTarget) $("drop").hidden = true;
    });
    window.addEventListener("drop", (e) => {
      e.preventDefault();
      $("drop").hidden = true;
      openFiles(e.dataTransfer.files);
    });
    new ResizeObserver(() => {
      exportOptions();
      queueDraw();
    }).observe(viewport);
    if (navigator.gpu) {
      try {
        const timeout = new Promise((_, reject) =>
          setTimeout(() => reject(new Error("GPU startup timed out")), 8000),
        );
        device = await Promise.race([wasm_bindgen.WebGpu.attach(gpu), timeout]);
        useBackend("gpu");
      } catch (e) {
        console.warn("WebGPU initialization", e);
        disableGpu();
      }
    } else disableGpu();
    backend.disabled = false;
    if (location.hash === "#celadon") {
      scene.value = "celadon";
      scene.onchange();
      jump(57);
    }
    if (location.hash === "#focus") {
      $("light").value = "focus";
      applyLook();
      jump(19);
    }
    if (examples.has(location.hash.slice(1))) openExample(location.hash.slice(1));
    draw();
    if (["#titles", "#motion", "#shutter", "#retime", "#events", "#pin", "#weave"].includes(location.hash)) await openStudy(location.hash.slice(1));
    loading.hidden = true;
    document.body.dataset.ready = "true";
  } catch (error) {
    console.error(error);
    loading.textContent = "Unable to start renderer. " + error;
  }
})();
