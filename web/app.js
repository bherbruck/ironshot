// Canvas presentation stays separate from the model so switching adapters
// preserves the selected asset, pose and timeline.
(async () => {
  const $ = (id) => document.getElementById(id);
  const viewport = $("viewport"),
    cpu = $("cpu"),
    gpu = $("gpu");
  const scene = $("scene"),
    backend = $("backend"),
    seek = $("seek");
  const loading = $("loading");
  let engine,
    device,
    timeline,
    orbit,
    active,
    timer,
    current,
    raf = 0;
  let localModel = null;
  const pad = (n) => String(n).padStart(3, "0");
  function notify(message) {
    clearTimeout(timer);
    $("notice").textContent = String(message);
    $("notice").hidden = false;
    timer = setTimeout(() => ($("notice").hidden = true), 5400);
  }
  function queueDraw() {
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
    notify("Could not draw this view. " + error);
  }
  function useBackend(kind) {
    if (kind === "gpu" && !device) kind = "cpu";
    active = kind;
    gpu.hidden = kind !== "gpu";
    cpu.hidden = !gpu.hidden;
    document.body.dataset.backend = backend.value = kind;
  }
  function disableGpu() {
    backend.options[0].disabled = true;
    useBackend("cpu");
  }
  function draw(exporting = false) {
    const w = Math.max(1, viewport.clientWidth),
      h = Math.max(1, viewport.clientHeight);
    // Cap the bitmap, not the logical viewport. Keep orbit math independent of density.
    const cap = active === "gpu" ? 3200 : exporting ? 2048 : timeline.playing ? 850 : 1350;
    const density = Math.min(
      devicePixelRatio * (active === "gpu" ? 1.35 : 1),
      cap / Math.max(w, h),
    );
    const width = Math.max(1, Math.round(w * density)),
      height = Math.max(1, Math.round(h * density));
    engine.pose(
      timeline.frame / timeline.length,
      w / h,
      orbit.yaw,
      orbit.pitch,
      orbit.zoom,
      $("projection").selectedIndex === 1,
    );
    if (active === "gpu") {
      try {
        device.draw(engine, width, height);
      } catch (error) {
        console.warn("WebGPU unavailable", error);
        disableGpu();
        notify("WebGPU stopped. Switched to CPU rendering.");
        return draw(exporting);
      }
    } else {
      if (cpu.width !== width) cpu.width = width;
      if (cpu.height !== height) cpu.height = height;
      cpu.getContext("2d", { alpha: false }).putImageData(engine.pixels(width, height), 0, 0);
    }
    seek.value = timeline.frame;
    seek.parentElement.style.setProperty(
      "--played",
      (100 * timeline.frame) / (timeline.length - 1) + "%",
    );
    $("frame").value = pad(timeline.frame);
  }
  function toggle(play) {
    if (play) timeline.play(performance.now());
    else timeline.pause();
    $("play").setAttribute("aria-label", play ? "Pause" : "Play");
    $("play")
      .querySelector("use")
      .setAttribute("href", play ? "#pause" : "#start");
    cancelAnimationFrame(raf);
    raf = 0;
    queueDraw();
  }
  function jump(frame) {
    toggle(false);
    timeline.seek(frame);
  }
  function setup(name) {
    current = name;
    scene.value = name;
    timeline = new Timeline(name === "planetary" ? 288 : name === "bearing" ? 96 : 192, 24);
    timeline.setSpeed(Number($("speed").value), performance.now());
    seek.max = timeline.length - 1;
    $("total").textContent = " / " + pad(timeline.length - 1);
    $("marks").replaceChildren();
    for (let i = 0; i <= 4; i++) {
      const tick = document.createElement("span");
      tick.textContent = pad(Math.min(timeline.length - 1, (i * timeline.length) / 4));
      $("marks").append(tick);
    }
    $("parts").textContent =
      engine.parts().toLocaleString("en-US") + (engine.parts() === 1 ? " part" : " parts");
    $("tris").textContent = engine.triangles().toLocaleString("en-US") + " triangles";
    orbit.reset();
    if (name === "planetary") {
      orbit.pitch = 0.19;
      orbit.yaw = 0.12;
    }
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
  function save() {
    try {
      toggle(false);
      draw(true);
      const canvas = active === "gpu" ? gpu : cpu;
      const filename =
        (current === "local" ? localModel.name.split(".").slice(0, -1).join(".") : current) +
        "-" +
        pad(timeline.frame) +
        ".png";
      // Request the snapshot before WebGPU presents and releases the texture.
      canvas.toBlob((blob) => {
        if (!blob) {
          notify("This browser could not export the canvas.");
          return;
        }
        const a = document.createElement("a");
        a.download = filename;
        a.href = URL.createObjectURL(blob);
        a.click();
        setTimeout(() => URL.revokeObjectURL(a.href), 30000);
      }, "image/png");
    } catch (e) {
      failure(e);
    }
  }
  try {
    await wasm_bindgen({
      module_or_path: Uint8Array.from(atob("__WASM__"), (c) => c.charCodeAt(0)),
    });
    engine = new wasm_bindgen.Player("bearing");
    orbit = new OrbitControls(viewport, queueDraw);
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
    $("projection").onchange = queueDraw;
    backend.onchange = () => {
      useBackend(backend.value);
      queueDraw();
    };
    $("speed").onchange = (e) => {
      timeline.setSpeed(Number(e.target.value), performance.now());
      queueDraw();
    };
    seek.oninput = () => jump(Number(seek.value));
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
    new ResizeObserver(queueDraw).observe(viewport);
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
