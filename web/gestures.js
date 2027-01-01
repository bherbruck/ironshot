// Keep the camera centered on the model for both one- and two-pointer gestures.
window.OrbitControls = class OrbitControls {
  yaw = 0;
  pitch = 0;
  zoom = 1;

  #onChange;

  constructor(element, onChange) {
    this.#onChange = onChange;
    element.style.touchAction = "none";
    element.style.userSelect = "none";

    const pointers = new Map();
    element.addEventListener("pointerdown", (event) => {
      if (event.button !== 0 || pointers.size >= 2) return;
      element.setPointerCapture(event.pointerId);
      pointers.set(event.pointerId, event);
    });

    element.addEventListener("pointermove", (event) => {
      const previous = pointers.get(event.pointerId);
      if (!previous) return;
      pointers.set(event.pointerId, event);
      if (pointers.size === 2) {
        const [first, second] = pointers.values();
        const other = first === event ? second : first;
        const distance = (p) => Math.hypot(p.clientX - other.clientX, p.clientY - other.clientY);
        const before = distance(previous);
        const after = distance(event);
        // Avoid unstable ratios if two fingers cross.
        if (before > 2 && after > 2) this.zoomBy(after / before);
        return;
      }

      const size = Math.min(element.clientWidth, element.clientHeight);
      const sensitivity = Math.PI / Math.max(240, size);
      const dx = event.clientX - previous.clientX;
      const dy = event.clientY - previous.clientY;
      if (!dx && !dy) return;
      this.yaw -= dx * sensitivity;
      this.pitch = Math.max(-2, Math.min(1.1, this.pitch + dy * sensitivity));
      this.#onChange();
    });

    // The browser releases capture on pointerup and pointercancel. Losing
    // capture early must end that pointer's gesture as well.
    const end = (event) => pointers.delete(event.pointerId);
    for (const type of ["pointerup", "pointercancel", "lostpointercapture"]) {
      element.addEventListener(type, end);
    }

    element.addEventListener(
      "wheel",
      (event) => {
        event.preventDefault();
        const unit = [1, 16, element.clientHeight][event.deltaMode] ?? 1;
        const delta = Math.max(-1500, Math.min(1500, event.deltaY * unit));
        this.zoomBy(Math.exp(-delta * 0.002));
      },
      { passive: false },
    );

    element.addEventListener("dblclick", () => this.reset());
  }

  zoomBy(factor) {
    if (!Number.isFinite(factor) || factor <= 0) return;
    const zoom = Math.max(0.35, Math.min(4.5, this.zoom * factor));
    if (zoom === this.zoom) return;
    this.zoom = zoom;
    this.#onChange();
  }

  reset() {
    this.yaw = this.pitch = 0;
    this.zoom = 1;
    this.#onChange("reset");
  }
};
