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
  let localModel = null;
  const cameras = new Map();
  let track,
    undoTrack,
    cameraDraft = false;
  let activeMarker;
  const pad = (n) => String(n).padStart(3, "0");
  function notify(message) {
    clearTimeout(timer);
    $("notice").textContent = String(message);
    $("notice").hidden = false;
    timer = setTimeout(() => ($("notice").hidden = true), 5400);
  }
  function queueDraw() {
    trace.cancel();
    if (animation) {
      cancelAnimationFrame(animation.raf);
      animation.encoder?.free();
      animation = null;
    }
    if (busy) exportState(false);
    progress.hidden = true;
    $("selected").hidden = true;
    if (!raf) raf = requestAnimationFrame(render);
  }
  function render(now) {
    raf = 0;
    if (timeline.playing) timeline.tick(now);
    try {
      draw();
    } catch (error) {
      failure(error);
      return;
    }
    if (timeline.playing) raf = requestAnimationFrame(advance);
    else syncPlay();
  }
  function advance(now) {
    raf = 0;
    if (!timeline.playing) return;
    if (timeline.tick(now)) render(now);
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
  function syncTracingControls() {
    const enabled = !quality.disabled && Number(quality.value) > 0;
    $("animationSamples").disabled = !enabled;
    if (!enabled) $("animationSamples").value = "0";
    $("bounces").disabled = !enabled;
    const lensEnabled = enabled && $("projection").selectedIndex === 0;
    for (const id of ["aperture", "focus", "pickFocus"]) $(id).disabled = !lensEnabled;
    $("lensHelp").textContent = !enabled
      ? "Enable WebGPU path tracing for lens and bounce controls."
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
  function applyLook() {
    $("degrees").value = $("angle").value + "°";
    $("gain").value = Number($("strength").value).toFixed(2) + "×";
    $("stops").value = Number($("ev").value).toFixed(1) + " EV";
    try {
      engine.look(
        baseFinish,
        $("light").value,
        Number($("ev").value),
        Number($("angle").value),
        $("floor").checked,
        Number($("strength").value),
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
    $("turntableRow").hidden = current !== "local" || timeline.duration !== null;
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
    if (!$("bounces").disabled) device.bounces(Number($("bounces").value));
  }
  function paintCpu(width, height) {
    if (cpu.width !== width) cpu.width = width;
    if (cpu.height !== height) cpu.height = height;
    const image = engine.pixels(width, height);
    cpu.getContext("2d", { alpha: false }).putImageData(image, 0, 0);
    return image.data;
  }
  function draw(exporting = false) {
    const w = Math.max(1, viewport.clientWidth),
      h = Math.max(1, viewport.clientHeight);
    // Cap the bitmap, not the logical viewport. Keep orbit math independent of density.
    const limit = quality.disabled ? 0 : Number(quality.value);
    // GPU tracing also needs linear color, ray accumulation and picking buffers.
    const cap =
      active === "gpu" ? (limit ? 1800 : 3200) : exporting ? 2048 : timeline.playing ? 850 : 1350;
    const density = Math.min(
      devicePixelRatio * (active === "gpu" ? 1.35 : 1),
      cap / Math.max(w, h),
    );
    const width = Math.max(1, Math.round(w * density)),
      height = Math.max(1, Math.round(h * density));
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
    if (frame === undefined) syncKeyActions(index);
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
      cameraDraft = false;
      timeline.play(performance.now());
    } else {
      if (timeline.playing) timeline.seek(timeline.frame);
      timeline.pause();
    }
    syncPlay();
    cancelAnimationFrame(raf);
    raf = 0;
    queueDraw();
  }
  function jump(frame) {
    cameraDraft = false;
    toggle(false);
    timeline.seek(frame);
  }
  function setup(name) {
    current = name;
    scene.value = name;
    $("appearance").reset();
    baseFinish = "original";
    clearParts();
    $("optics").reset();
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
    const clips = document.createDocumentFragment();
    const count = engine.clip_count();
    for (let i = 0; i < count; i++) {
      clips.append(new Option(engine.clip_name(i), String(i)));
    }
    clip.replaceChildren(clips);
    $("clipControls").hidden = !count;
    $("loop").checked = true;
    setupTimeline();
    $("parts").textContent =
      engine.parts().toLocaleString("en-US") + (engine.parts() === 1 ? " part" : " parts");
    const triangles = engine.triangles();
    $("tris").textContent =
      triangles.toLocaleString("en-US") + (triangles === 1 ? " triangle" : " triangles");
  }
  function setupTimeline() {
    const duration = engine.clip_duration();
    if (duration !== undefined) {
      timeline = Timeline.clip(duration);
      timeline.loop = $("loop").checked;
      clip.value = String(engine.clip_index());
      clip.title = clip.selectedOptions[0].textContent;
      elapsed.max = duration;
      $("duration").value = duration.toFixed(3) + " s";
    } else {
      timeline = new Timeline(current === "planetary" ? 288 : current === "bearing" ? 96 : 192, 24);
    }
    timeline.setSpeed(Number($("speed").value), performance.now());
    cameraDraft = false;
    undoTrack = null;
    track = cameras.get(trackId()) ?? new CameraTrack(timeline.maxFrame);
    rebuildKeys();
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
    if (file.size > 32 * 1024 * 1024) {
      notify("Choose a model no larger than 32 MiB.");
      return;
    }
    try {
      const bytes = new Uint8Array(await file.arrayBuffer());
      engine.open(file.name, bytes);
      for (const key of cameras.keys()) if (key.startsWith("local-")) cameras.delete(key);
      localModel = { name: file.name, bytes };
      if (scene.options.length > 2) scene.remove(2);
      scene.add(new Option(file.name, "local"));
      setup("local");
      $("notice").hidden = true;
    } catch (e) {
      notify(e);
    } finally {
      $("file").value = "";
    }
  }
  function stillSize() {
    const edge = Number($("resolution").value);
    const size = outputSize(
      Math.max(1, viewport.clientWidth),
      Math.max(1, viewport.clientHeight),
      edge,
    );
    $("imageSize").hidden = !edge;
    $("imageSize").textContent = size.join(" × ") + " px";
    return size;
  }
  function animationSize(movie) {
    const dimensions = outputSize(
      Math.max(1, viewport.clientWidth),
      Math.max(1, viewport.clientHeight),
      Number($(movie ? "movieSize" : "gifSize").value),
    );
    // The chroma planes in the VP8 stream are subsampled in both axes.
    return movie ? dimensions.map((x) => x + (x % 2)) : dimensions;
  }
  function exportOptions() {
    const format = $("format").value;
    const movie = format === "webm";
    $("pngOptions").hidden = format !== "png";
    $("animationOptions").hidden = format === "png";
    $("gifSize").parentElement.hidden = movie;
    $("movieSize").parentElement.hidden = !movie;
    if (format !== "png") {
      const { frames, fps } = animationPlan(timeline, Number($("frameStep").value));
      $("imageSize").hidden = false;
      $("imageSize").textContent =
        `${animationSize(movie).join(" × ")} px · ${frames} frames · ${fps} fps`;
    } else stillSize();
    if (!busy) exportState(false);
  }
  function exportState(running) {
    busy = running;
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
    return current === "local" ? localModel.name.split(".").slice(0, -1).join(".") : current;
  }
  function renderAnimation() {
    if (cameraDraft) return notify("Press K to record this camera change or seek to discard it.");
    $("notice").hidden = true;
    toggle(false);
    cancelAnimationFrame(raf);
    raf = 0;
    const movie = $("format").value === "webm";
    const format = movie ? "WebM" : "GIF";
    const [width, height] = animationSize(movie);
    const { fps, frames, step } = animationPlan(timeline, Number($("frameStep").value));
    const limit = Number($("animationSamples").value);
    // Copy the GPU canvas while its current texture is still presented.
    // CPU frames already have directly accessible RGBA bytes.
    let reader;
    if (active === "gpu") {
      const canvas = document.createElement("canvas");
      canvas.width = width;
      canvas.height = height;
      reader = canvas.getContext("2d", { willReadFrequently: !movie });
      if (!reader) throw Error("Could not read rendered frames.");
    }
    const encoder = movie
      ? new WebMovie(width, height, fps)
      : new wasm_bindgen.GifEncoder(width, height, fps);
    const job = { encoder, raf: 0 };
    animation = job;
    exportState(true);
    let index = 0;
    let posed = false;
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
          pose(width / height, index * step);
          showFrame(index * step);
          posed = true;
        }
        let pixels;
        if (reader) {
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
        } else pixels = paintCpu(width, height);
        if (movie) encoder.push(reader?.canvas ?? cpu, index);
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
  function renderStill() {
    $("notice").hidden = true;
    toggle(false);
    cancelAnimationFrame(raf);
    raf = 0;
    const [width, height] = stillSize();
    pose(width / height);
    if (active === "gpu" && Number(quality.value)) {
      // Reuse the viewport surface at output resolution. A control change
      // cancels the job before any partial file can be downloaded.
      exportState(true);
      const report = (count, limit) => {
        progress.hidden = false;
        progress.value = `PNG · ${width} × ${height} · ${count} / ${limit} spp`;
        progress.style.setProperty("--ratio", count / limit);
        if (count === limit) {
          download();
          queueDraw();
        }
      };
      const limit = Number(quality.value);
      report(0, limit);
      trace.start(
        limit,
        () => device.refine(engine, width, height),
        report,
        (error) => {
          notify("Could not render this PNG. " + error);
          queueDraw();
        },
        0,
      );
      return;
    }
    if (active === "gpu") device.capture(engine, width, height);
    else paintCpu(width, height);
    download();
    queueDraw();
  }
  function save() {
    try {
      if (busy) return queueDraw();
      if ($("format").value !== "png") return renderAnimation();
      if (Number($("resolution").value)) return renderStill();
      if (active === "gpu" && trace.samples > 0) {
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
  function download() {
    const canvas = active === "gpu" ? gpu : cpu;
    const filename = basename() + "-" + pad(timeline.frame) + ".png";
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
    setup("bearing");
    backend.disabled = true;
    $("open").onclick = () => $("file").click();
    $("file").onchange = (event) => openModel(event.target.files[0]);
    $("export").onclick = save;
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
    for (const id of [
      "resolution",
      "format",
      "frameStep",
      "animationSamples",
      "gifSize",
      "movieSize",
    ]) {
      $(id).onchange = () => {
        if (busy) queueDraw();
        exportOptions();
      };
    }
    for (const id of ["tune", "motion"]) {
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
    $("optics").oninput = (event) => {
      optics();
      if (event.target.id === "bounces") queueDraw();
      else cameraChanged();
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
      timeline.setSpeed(Number(e.target.value), performance.now());
      exportOptions();
      queueDraw();
    };
    seek.oninput = () => jump(Number(seek.value));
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
      try {
        if (scene.value === "local") engine.open(localModel.name, localModel.bytes);
        else engine.example(scene.value);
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
      if (e.code === "KeyK" && !e.ctrlKey && !e.metaKey && !e.altKey && e.target !== elapsed) {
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
          orbit.reset();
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
      openModel(e.dataTransfer.files[0]);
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
    draw();
    loading.hidden = true;
    document.body.dataset.ready = "true";
  } catch (error) {
    console.error(error);
    loading.textContent = "Unable to start renderer. " + error;
  }
})();
