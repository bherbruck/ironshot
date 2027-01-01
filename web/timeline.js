// Supply timestamps from the same clock, e.g. performance.now() and RAF.
class Timeline {
  #length;
  #fps;
  #speed = 1;
  #position = 0;
  #anchor = 0;
  #start = null;
  #last = 0;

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

  get length() {
    return this.#length;
  }
  get frame() {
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
    if (this.playing) return;
    this.#start = this.#last = nowMs;
    this.#anchor = this.#position;
  }

  // Freeze the last displayed sample, preserving any sub-frame progress.
  pause() {
    this.#start = null;
  }

  seek(frame) {
    if (!Number.isSafeInteger(frame)) throw new RangeError("Expected an integer frame");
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
    this.#position = this.#wrap(Math.abs(position - nearest) <= epsilon ? nearest : position);
    return this.frame !== previous;
  }

  #wrap(position) {
    const remainder = position % this.#length;
    if (remainder === 0) return 0;
    return remainder < 0 ? remainder + this.#length : remainder;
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
  const frames = timeline.length / step;
  if (!Number.isInteger(frames) || frames < 1 || !Number.isInteger(fps) || fps < 1 || fps > 50) {
    throw new RangeError("Unsupported animation frame step or speed");
  }
  return { fps, frames, step };
}
