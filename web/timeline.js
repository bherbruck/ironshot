// Supply timestamps from the same clock, e.g. performance.now() and RAF.
class Timeline {
  #length;
  #fps;
  #speed = 1;
  #position = 0;
  #anchor = 0;
  #start = null;
  #last = 0;
  #duration = null;
  loop = true;

  constructor(length, fps) {
    if (!Number.isSafeInteger(length) || length < 1) {
      throw new RangeError("Expected a positive integer frame count");
    }
    if (!Number.isFinite(fps) || fps <= 0) {
      throw new RangeError("Expected a positive frame rate");
    }
    this.#length = length;
    this.#fps = fps;
  }

  // Authored time is continuous. Keep the terminal pose available for
  // scrubbing, separate from the half-open interval used for loop exports.
  static clip(seconds) {
    if (!Number.isFinite(seconds) || seconds < 0) throw RangeError("Invalid animation duration");
    const frames = Math.max(1, Math.ceil(seconds * 24 - 1e-5));
    const timeline = new Timeline(frames, 24);
    timeline.#duration = seconds;
    return timeline;
  }

  get duration() {
    return this.#duration;
  }
  get maxFrame() {
    if (this.#duration === null) return this.#length - 1;
    return this.#duration === 0 ? 0 : this.#length;
  }
  seconds(frame) {
    const value = (frame ?? this.#position) / this.#fps;
    return this.#duration === null ? value : Math.min(value, this.#duration);
  }
  phase(frame) {
    if (this.#duration === null) return (frame ?? this.frame) / this.#length;
    return this.#duration === 0 ? 0 : this.seconds(frame) / this.#duration;
  }
  seekSeconds(seconds) {
    if (this.#duration === null || !Number.isFinite(seconds)) throw RangeError("Invalid clip time");
    this.#position = this.#anchor = Math.max(0, Math.min(seconds, this.#duration)) * this.#fps;
    if (this.playing) this.#start = this.#last;
  }

  get length() {
    return this.#length;
  }
  get frame() {
    if (this.#duration !== null && this.#position >= this.#duration * this.#fps)
      return this.maxFrame;
    return Math.floor(this.#position);
  }
  get playing() {
    return this.#start !== null;
  }
  get speed() {
    return this.#speed;
  }
  get fps() {
    return this.#fps;
  }

  play(nowMs) {
    if (this.playing || !this.maxFrame) return;
    if (this.#duration !== null && this.frame === this.maxFrame) this.seek(0);
    this.#start = this.#last = nowMs;
    this.#anchor = this.#position;
  }

  // Freeze the last displayed sample, preserving any sub-frame progress.
  pause() {
    this.#start = null;
  }

  seek(frame) {
    if (!Number.isSafeInteger(frame)) throw new RangeError("Expected an integer frame");
    if (this.#duration !== null) {
      if (frame < 0 || frame === this.maxFrame) return this.seekSeconds(this.#duration);
      if (frame > this.maxFrame) frame = 0;
    }
    this.#position = this.#anchor = this.#wrap(frame);
    if (this.playing) this.#start = this.#last;
  }

  setSpeed(speed, nowMs) {
    if (!Number.isFinite(speed)) throw new RangeError("Expected a finite speed");
    if (this.playing) {
      this.tick(nowMs);
      this.#anchor = this.#position;
      this.#start = this.#last;
    }
    this.#speed = speed;
  }

  tick(nowMs) {
    if (!this.playing || nowMs <= this.#last) return false;
    const previous = this.frame;
    this.#last = nowMs;
    // Compute from a fixed anchor so skipped draws and timer jitter never
    // accumulate into playback drift. Snap floating-point noise at boundaries.
    const rate = (this.#fps * this.#speed) / 1000;
    const position = this.#anchor + (nowMs - this.#start) * rate;
    const nearest = Math.round(position);
    const epsilon = 4 * Number.EPSILON * Math.max(1, Math.abs(nowMs * rate), Math.abs(position));
    if (!this.loop && this.#duration !== null && position >= this.#duration * this.#fps) {
      this.pause();
      this.seekSeconds(this.#duration);
      return true;
    }
    this.#position = this.#wrap(Math.abs(position - nearest) <= epsilon ? nearest : position);
    return this.frame !== previous;
  }

  #wrap(position) {
    const period = this.#duration === null ? this.#length : this.#duration * this.#fps;
    if (!period) return 0;
    const remainder = position % period;
    if (remainder === 0) return 0;
    return remainder < 0 ? remainder + period : remainder;
  }
}

// The same immutable key data drives timeline scrubbing and offline renders.
// Angles are unwrapped so a deliberate multi-turn orbit remains a full spin.
class CameraTrack {
  #keys = [];
  #lastFrame;
  turntable = true;
  static #channels = {
    yaw: [-1e6, 1e6],
    pitch: [-2, 1.1],
    zoom: [0.35, 4.5],
    panX: [-75, 75],
    panY: [-75, 75],
    roll: [-180, 180],
    aperture: [0, 12],
    focus: [10, 200],
  };

  constructor(lastFrame) {
    this.#lastFrame = lastFrame;
  }

  get keys() {
    return this.#keys;
  }

  at(frame) {
    return this.#keys.find((key) => key.frame === frame);
  }

  set(frame, camera, ease = "smooth") {
    if (!Number.isSafeInteger(frame) || frame < 0 || frame > this.#lastFrame)
      throw RangeError("Keyframe is outside this timeline.");
    if (!["smooth", "linear", "hold"].includes(ease) || typeof camera?.ortho !== "boolean")
      throw TypeError("Invalid camera or easing mode.");
    const key = { frame, ease, ortho: camera.ortho };
    for (const [field, [min, max]] of Object.entries(CameraTrack.#channels)) {
      const value = camera[field];
      if (!Number.isFinite(value) || value < min || value > max)
        throw RangeError(`Invalid camera value for ${field}.`);
      key[field] = value;
    }
    const index = this.#keys.findIndex((other) => other.frame >= frame);
    const replace = this.#keys[index]?.frame === frame;
    if (!replace && this.#keys.length >= 2048) throw RangeError("Use at most 2048 camera keys.");
    this.#keys.splice(index < 0 ? this.#keys.length : index, replace ? 1 : 0, Object.freeze(key));
  }

  remove(frame) {
    this.#keys = this.#keys.filter((key) => key.frame !== frame);
  }

  move(from, to) {
    const key = this.at(from);
    if (!key) throw RangeError("Choose a camera key to move.");
    if (from === to) return;
    if (!Number.isSafeInteger(to) || to < 0 || to > this.#lastFrame)
      throw RangeError("Keyframe is outside this timeline.");
    if (this.at(to)) throw RangeError("There is already a key at that frame.");
    this.remove(from);
    this.set(to, key, key.ease);
  }

  sample(frame) {
    const next = this.#keys.findIndex((key) => key.frame > frame);
    if (next === -1) return this.#keys.at(-1);
    if (!next) return this.#keys[0];
    const a = this.#keys[next - 1],
      b = this.#keys[next];
    if (a.frame === frame || a.ease === "hold") return a;
    const t = (frame - a.frame) / (b.frame - a.frame);
    const s = a.ease === "smooth" ? t * t * (3 - 2 * t) : t;
    const camera = { ortho: a.ortho };
    for (const name of Object.keys(CameraTrack.#channels)) {
      // Constant relative magnification produces a steady zoom.
      camera[name] =
        name === "zoom" ? a.zoom * (b.zoom / a.zoom) ** s : a[name] + (b[name] - a[name]) * s;
    }
    return camera;
  }

  toJSON() {
    return {
      format: "ironshot.camera",
      version: 1,
      lastFrame: this.#lastFrame,
      turntable: this.turntable,
      keys: this.#keys,
    };
  }

  static read(text, lastFrame) {
    const file = JSON.parse(text);
    if (
      file?.format !== "ironshot.camera" ||
      file.version !== 1 ||
      typeof file.turntable !== "boolean" ||
      !Array.isArray(file.keys) ||
      file.keys.length > 2048
    )
      throw TypeError("Choose an Ironshot camera JSON file.");
    if (file.lastFrame !== lastFrame)
      throw RangeError("Camera file requires a matching timeline length.");
    const track = new CameraTrack(lastFrame);
    track.turntable = file.turntable;
    for (const key of file.keys) {
      if (!key || !key.ease || track.at(key.frame))
        throw TypeError("Invalid or duplicate camera key.");
      track.set(key.frame, key, key.ease);
    }
    return track;
  }
}

// Submit at most one new sample per display refresh, after controls settle.
// Rendering owns GPU backpressure and returns the actual accumulated count.
class IdleTrace {
  samples = 0;
  #timer = 0;
  #raf = 0;

  cancel() {
    clearTimeout(this.#timer);
    cancelAnimationFrame(this.#raf);
    this.samples = 0;
  }

  start(limit, refine, report, failed, delay = 280) {
    this.cancel();
    if (!limit) return;
    const tick = () => {
      try {
        const samples = refine();
        if (samples !== this.samples) {
          this.samples = samples;
          report(samples, limit);
        }
        if (samples < limit) this.#raf = requestAnimationFrame(tick);
      } catch (error) {
        this.cancel();
        failed(error);
      }
    };
    this.#timer = setTimeout(() => {
      this.#raf = requestAnimationFrame(tick);
    }, delay);
  }
}

// Match viewport framing and respect the WebGPU accumulation buffer budget.
function outputSize(width, height, edge) {
  const scale = Math.min(edge / Math.max(width, height), Math.sqrt(8388608 / (width * height)));
  const w = Math.max(1, Math.round(width * scale));
  const h = Math.max(1, Math.round(height * scale));
  return [w, Math.min(h, Math.floor(8388608 / w))];
}

// Offline output samples fixed timeline indices, independent of RAF cadence.
// A step of two halves the output frame rate while preserving the loop period.
function animationPlan(timeline, step) {
  const fps = (timeline.fps * timeline.speed) / step;
  const frames = Math.ceil(timeline.length / step);
  if (!Number.isInteger(frames) || frames < 1 || !Number.isInteger(fps) || fps < 1 || fps > 50) {
    throw new RangeError("Unsupported animation frame step or speed");
  }
  return { fps, frames, step };
}
