// Audio is sampled from absolute output times. The editor, Web Audio
// transport and Opus encoder all use this same 48 kHz stereo mixer.
const SOUND_RATE = 48000;

class WaveAsset {
  constructor(name, bytes) {
    if (
      typeof name !== "string" ||
      !/\.wav$/i.test(name) ||
      name.length > 240 ||
      /[\\/\x00-\x1f]/.test(name)
    )
      throw Error("Choose a local .wav file with a short filename.");
    if (!bytes?.length || bytes.length > 32 << 20) throw Error("Choose a WAV file up to 32 MiB.");
    const file = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const tag = (at) => file.getUint32(at);
    const u32 = (at) => file.getUint32(at, true);
    const u16 = (at) => file.getUint16(at, true);
    if (bytes.length < 44 || tag(0) !== 0x52494646 || tag(8) !== 0x57415645)
      throw Error("Expected a RIFF WAV file.");
    const end = u32(4) + 8;
    if (end > bytes.length) throw Error("Truncated WAV file.");
    let fmt, data, size;
    for (let p = 12; p + 8 <= end;) {
      const id = tag(p),
        len = u32(p + 4);
      p += 8;
      if (p + len > end) throw Error("Truncated WAV chunk.");
      if (id === 0x666d7420 && len >= 16) fmt = { at: p, len };
      if (id === 0x64617461 && data === undefined) {
        data = p;
        size = len;
      }
      p += len + (len % 2);
    }
    if (!fmt || !size) throw Error("WAV format or sample data is missing.");
    const f = fmt.at;
    let codec = u16(f);
    const channels = u16(f + 2),
      rate = u32(f + 4),
      stride = u16(f + 12),
      bits = u16(f + 14);
    if (
      codec === 65534 &&
      fmt.len >= 40 &&
      u16(f + 16) >= 22 &&
      tag(f + 28) === 0x00001000 &&
      tag(f + 32) === 0x800000aa &&
      tag(f + 36) === 0x00389b71
    )
      codec = u32(f + 24);
    if (
      ![1, 2].includes(channels) ||
      rate < 8000 ||
      rate > 192000 ||
      !((codec === 1 && [8, 16, 24, 32].includes(bits)) || (codec === 3 && bits === 32)) ||
      stride !== (channels * bits) / 8 ||
      size % stride
    )
      throw Error("Use mono or stereo PCM (8/16/24/32 bit) or float32 WAV, 8–192 kHz.");
    this.name = name;
    this.bytes = bytes;
    this.rate = rate;
    this.channels = channels;
    this.frames = size / stride;
    this.seconds = this.frames / rate;
    // Retain the input bytes and read only samples that are actually mixed.
    // This avoids a second, potentially very large decoded copy of each file.
    this.read =
      codec === 3
        ? (i) => file.getFloat32(data + i * 4, true)
        : bits === 8
          ? (i) => (file.getUint8(data + i) - 128) / 128
          : bits === 16
            ? (i) => file.getInt16(data + i * 2, true) / 32768
            : bits === 24
              ? (i) =>
                  (file.getInt16(data + i * 3 + 1, true) * 256 + file.getUint8(data + i * 3)) /
                  8388608
              : (i) => file.getInt32(data + i * 4, true) / 2147483648;
    if (codec === 3)
      for (let i = 0; i < size / 4; i++)
        if (!Number.isFinite(this.read(i))) throw Error("The WAV contains a non-finite sample.");
  }
}

// All automation is local to one sound strip. Hold endpoint values and
// interpolate in the units of the native film, including dB for gain.
function soundValue(keys, frame) {
  if (frame <= keys[0][0]) return keys[0][1];
  if (frame >= keys.at(-1)[0]) return keys.at(-1)[1];
  let lo = 0,
    hi = keys.length - 1;
  while (hi - lo > 1) {
    const mid = (hi + lo) >> 1;
    if (frame < keys[mid][0]) hi = mid;
    else lo = mid;
  }
  const [start, a] = keys[lo],
    [end, b] = keys[hi];
  return a + (b - a) * ((frame - start) / (end - start));
}

function soundCurve(keys, length, min, max, limit = 65536) {
  return (
    Array.isArray(keys) &&
    keys.length <= limit &&
    keys.every(
      (key, i) =>
        Array.isArray(key) &&
        key.length === 2 &&
        Number.isInteger(key[0]) &&
        key[0] >= 0 &&
        key[0] <= length &&
        (!i || key[0] > keys[i - 1][0]) &&
        Number.isFinite(key[1]) &&
        key[1] >= min &&
        key[1] <= max,
    )
  );
}

// Native V1 gain keys and equal-power fades use absolute sample boundaries
// with ties to even. Clip starts and the legacy fader still use the ceiling.
function soundBoundary(clock, start, local = 0) {
  const frames = BigInt(start) + BigInt(local);
  const n = BigInt(clock.n);
  const ticks = (frames < 0n ? -frames : frames) * BigInt(SOUND_RATE) * BigInt(clock.d);
  const whole = ticks / n;
  const twice = 2n * (ticks % n);
  const up = twice > n || (twice === n && whole % 2n !== 0n);
  return Number(whole + BigInt(up)) * (frames < 0n ? -1 : 1);
}

function soundRoundEven(value) {
  const floor = Math.floor(value);
  return value - floor === 0.5 && floor % 2 === 0 ? floor : Math.round(value);
}

function soundBezier(x, [x1, y1, x2, y2]) {
  const cubic = (a, b, t) => {
    const s = 1 - t;
    return t * (3 * s * (s * a + t * b) + t * t);
  };
  // A monotone cubic can have a stationary tangent at its midpoint.
  let lo = 0,
    hi = 1;
  for (let i = 0; i < 52; i++) {
    const t = (lo + hi) * 0.5;
    const u = cubic(x1, x2, t);
    if (u === x) return cubic(y1, y2, t);
    if (u < x) lo = t;
    else hi = t;
  }
  return cubic(y1, y2, (lo + hi) * 0.5);
}

// Evaluate original frame keys for the editor or precompiled sample keys
// for playback. A trim may leave valid endpoints outside the clip.
function soundGain(curve, at) {
  if (typeof curve === "number") return curve;
  let lo = 0,
    hi = curve.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (curve[mid].at <= at) lo = mid + 1;
    else hi = mid;
  }
  if (!lo) return curve[0].value;
  const left = curve[lo - 1],
    right = curve[lo];
  if (!right || at === left.at || left.ease === "hold" || left.value === right.value)
    return left.value;
  let u = (at - left.at) / (right.at - left.at);
  if (left.ease === "smooth") u = u * u * (3 - 2 * u);
  if (left.ease === "bezier") u = soundBezier(u, left.bezier);
  return left.value + (right.value - left.value) * u;
}

function soundTiming(clip, clock, preview = false) {
  const { start, end, fade_in, fade_out, gain_db, audio_offset_samples } = clip;
  const begin = clock.ticks(start, SOUND_RATE, "ceil");
  const origin =
    audio_offset_samples === undefined
      ? null
      : soundRoundEven((clip.offset + (clip.keys[0]?.[1] ?? 0)) * SOUND_RATE) +
        audio_offset_samples -
        begin;
  const curve =
    !preview && Array.isArray(gain_db)
      ? gain_db.map(({ at, value, ease, bezier }) => ({
          at: soundBoundary(clock, start, at),
          value,
          ease,
          bezier: bezier?.map(Math.fround),
        }))
      : null;
  const fader = (keys) =>
    preview
      ? null
      : keys.map(([at, value]) => [clock.ticks(start + at, SOUND_RATE, "ceil"), value]);
  return {
    begin,
    origin,
    curve,
    gain: typeof gain_db === "number" ? Math.fround(10 ** (gain_db / 20)) : 1,
    level: fader(clip.gain_keys),
    balance: fader(clip.pan_keys),
    first: soundBoundary(clock, start),
    intro: soundBoundary(clock, start + fade_in) - 1,
    outro: soundBoundary(clock, end - fade_out),
    last: soundBoundary(clock, end) - 1,
  };
}

function soundFade(clip, timing, n, elapsed) {
  if (clip.equal_power_fades) {
    const { first, intro, outro, last } = timing;
    if (clip.fade_in && n < intro)
      return Math.sin((Math.PI / 2) * (Math.max(0, n - first) / (intro - first)));
    if (clip.fade_out && n > outro)
      return Math.sin((Math.PI / 2) * (Math.max(0, last - n) / (last - outro)));
    return 1;
  }
  const remaining = clip.end - clip.start - elapsed;
  return (
    (clip.fade_in > elapsed ? elapsed / clip.fade_in : 1) *
    (clip.fade_out > remaining ? remaining / clip.fade_out : 1)
  );
}

function soundPosition(clip, timing, n, elapsed, fps) {
  // An explicit sample offset, including zero, locks the source at the
  // 48 kHz in-point. A negative head is silence, never a wrapped read.
  if (timing.origin !== null) return ((timing.origin + n) * clip.asset.rate) / SOUND_RATE;
  const source = clip.keys.length ? soundValue(clip.keys, elapsed) : elapsed / fps;
  return (clip.offset + source) * clip.asset.rate;
}

class Soundtrack {
  #timing = new Map();
  #clock;
  rows = Array.from({ length: 8 }, () => []);

  static validateGain(gain) {
    const inRange = (v) => Number.isFinite(v) && v >= -120 && v <= 36;
    if (inRange(gain)) return gain;
    if (!Array.isArray(gain) || !gain.length || gain.length > 65536)
      throw Error("Choose gain between −120 and +36 dB or a curve of 1 to 65,536 keys.");
    let previous = -Infinity;
    for (const key of gain) {
      if (
        !key ||
        typeof key !== "object" ||
        Array.isArray(key) ||
        Object.keys(key).some(
          (field) => !["at", "value", "ease", "bezier", "audio_range"].includes(field),
        ) ||
        !Number.isSafeInteger(key.at) ||
        key.at <= previous ||
        !inRange(key.value)
      )
        throw Error("Invalid gain key. Use increasing integer frames and −120 to +36 dB.");
      const { ease = "linear", bezier, audio_range } = key;
      if (
        !["linear", "hold", "smooth", "bezier"].includes(ease) ||
        (ease === "bezier"
          ? !Array.isArray(bezier) ||
            bezier.length !== 4 ||
            !bezier.every((v) => Number.isFinite(v) && v >= 0 && v <= 1)
          : bezier !== undefined)
      )
        throw Error("Invalid gain easing. Bezier keys need four controls between 0 and 1.");
      if (
        audio_range !== undefined &&
        (previous !== -Infinity ||
          !audio_range ||
          Object.keys(audio_range).length !== 2 ||
          !inRange(audio_range.quiet) ||
          !inRange(audio_range.loud))
      )
        throw Error("Only the first gain key may specify an audio_range with quiet and loud dB.");
      previous = key.at;
    }
    return gain;
  }

  constructor(clips = []) {
    if (!Array.isArray(clips) || clips.length > 32) throw Error("Use up to 32 sound clips.");
    const assets = new Set();
    this.clips = clips.map((clip) => {
      const {
        asset,
        track = 0,
        start,
        end,
        offset = 0,
        audio_offset_samples,
        gain_db = 0,
        equal_power_fades,
        fade_in = 0,
        fade_out = 0,
        pan = null,
        keys = [],
        gain_keys = [],
        pan_keys = [],
      } = clip;
      if (!(asset instanceof WaveAsset)) throw Error("Missing WAV asset.");
      assets.add(asset);
      if (!Number.isInteger(track) || track < 0 || track > 7)
        throw Error("Choose audio track A1 to A8.");
      if (
        ![start, end, fade_in, fade_out].every(
          (v) => Number.isInteger(v) && v >= 0 && v <= 72000,
        ) ||
        end <= start
      )
        throw Error("Enter whole sound frames from 0 to 72,000 with End after Start.");
      if (!Number.isFinite(offset) || offset < 0 || offset > 86400)
        throw Error("Audio offset must be 0 to 86,400 seconds.");
      if (
        audio_offset_samples !== undefined &&
        (!Number.isInteger(audio_offset_samples) || Math.abs(audio_offset_samples) > 480000)
      )
        throw Error("audio_offset_samples must be an integer from −480,000 to +480,000.");
      Soundtrack.validateGain(gain_db);
      if (equal_power_fades !== undefined && typeof equal_power_fades !== "boolean")
        throw Error("equal_power_fades must be true or false.");
      if (equal_power_fades && fade_in + fade_out > end - start)
        throw Error("Equal-power fades exceed the sound clip duration.");
      if (pan !== null && (!Number.isFinite(pan) || Math.abs(pan) > 1))
        throw Error("Choose pan between −1 and 1.");
      if (
        !soundCurve(keys, end - start, 0, 86400, 72001) ||
        (keys.length && (keys[0][0] !== 0 || keys.at(-1)[0] !== end - start))
      )
        throw Error(
          "Audio remap keys must span the clip. Keep its duration or clear the remap first.",
        );
      if (
        !soundCurve(gain_keys, end - start, -120, 36) ||
        !soundCurve(pan_keys, end - start, -1, 1)
      )
        throw Error("Gain and balance keys need increasing local frames inside the audio clip.");
      const item = {
        asset,
        track,
        start,
        end,
        offset,
        audio_offset_samples,
        gain_db,
        equal_power_fades,
        fade_in,
        fade_out,
        pan,
        keys,
        gain_keys,
        pan_keys,
      };
      this.rows[track].push(item);
      return item;
    });
    if (Array.from(assets).reduce((n, a) => n + a.bytes.length, 0) > 64 << 20)
      throw Error("WAV files exceed 64 MiB in total.");
    for (const row of this.rows) {
      row.sort((a, b) => a.start - b.start);
      for (let i = 1; i < row.length; i++) {
        const now = row[i],
          previous = row[i - 1];
        if (
          now.start <= previous.start ||
          now.end <= previous.end ||
          (i >= 2 && now.start < row[i - 2].end)
        )
          throw Error("For nested clips or a three-way overlap choose another audio track.");
      }
    }
  }

  static async fromFilm(rows, resolve) {
    if (
      !Array.isArray(rows) ||
      rows.length > 8 ||
      !rows.every(Array.isArray) ||
      rows.reduce((n, row) => n + row.length, 0) > 32
    )
      throw Error("Use up to eight audio tracks and 32 clips.");
    const inputs = new Map(),
      cache = new Map(),
      clips = [];
    for (const [track, row] of rows.entries())
      for (const strip of row) {
        if (!strip || typeof strip.input !== "string")
          throw Error("Audio clips need a local WAV input.");
        const extra = Object.keys(strip).find(
          (key) =>
            ![
              "input",
              "start",
              "end",
              "offset",
              "audio_offset_samples",
              "gain_db",
              "equal_power_fades",
              "fade_in",
              "fade_out",
              "pan",
              "keys",
              "gain_keys",
              "pan_keys",
            ].includes(key),
        );
        if (extra) throw Error("Audio field " + extra + " requires the native renderer.");
        if (!inputs.has(strip.input)) {
          const source = await resolve(strip.input);
          const { name, bytes } = source;
          if (!cache.has(bytes))
            cache.set(bytes, source instanceof WaveAsset ? source : new WaveAsset(name, bytes));
          inputs.set(strip.input, cache.get(bytes));
        }
        clips.push({ ...strip, asset: inputs.get(strip.input), track });
      }
    return new Soundtrack(clips);
  }

  film(reference) {
    const rows = this.rows.map((row) =>
      row.map(
        ({
          asset,
          start,
          end,
          offset,
          audio_offset_samples,
          gain_db,
          equal_power_fades,
          fade_in,
          fade_out,
          pan,
          keys,
          gain_keys,
          pan_keys,
        }) => {
          const clip = {
            input: reference(asset.name, asset.bytes, asset.movie, asset.generated),
            start,
            end,
          };
          if (offset) clip.offset = offset;
          if (audio_offset_samples !== undefined) clip.audio_offset_samples = audio_offset_samples;
          if (gain_db) clip.gain_db = gain_db;
          if (equal_power_fades !== undefined) clip.equal_power_fades = equal_power_fades;
          if (fade_in) clip.fade_in = fade_in;
          if (fade_out) clip.fade_out = fade_out;
          if (pan !== null) clip.pan = pan;
          if (keys.length) clip.keys = keys;
          if (gain_keys.length) clip.gain_keys = gain_keys;
          if (pan_keys.length) clip.pan_keys = pan_keys;
          return clip;
        },
      ),
    );
    while (rows.length && !rows.at(-1).length) rows.pop();
    return rows;
  }

  pack(buffers, movieId = () => null) {
    const assets = [];
    const clips = this.clips.map(({ asset, ...clip }) => {
      let id = buffers.indexOf(asset.bytes);
      if (id < 0) {
        id = buffers.push(asset.bytes) - 1;
        const record = { name: asset.name, size: asset.bytes.length };
        const movie = asset.movie && movieId(asset.movie);
        if (movie != null) record.movie = movie;
        if (asset.generated || asset.movie) record.generated = true;
        assets.push(record);
      }
      return { ...clip, asset: id };
    });
    return { assets, clips };
  }

  static unpack(manifest, bytes, movieAt = () => undefined) {
    const { assets, clips } = manifest ?? {};
    if (
      !Array.isArray(assets) ||
      !assets.length ||
      assets.length > 32 ||
      !Array.isArray(clips) ||
      !clips.length ||
      clips.length > 32
    )
      throw Error("Invalid sound asset list.");
    let cursor = 0;
    const pool = assets.map(({ name, size, movie, generated }) => {
      if (!Number.isInteger(size) || size <= 0 || cursor + size > bytes.length)
        throw Error("Invalid sound asset size.");
      const data = bytes.subarray(cursor, cursor + size);
      cursor += size;
      const asset = new WaveAsset(name, data);
      if (movie !== undefined) {
        if (!Number.isSafeInteger(movie) || movie < 0)
          throw Error("Invalid sound movie reference.");
        asset.movie = movieAt(movie);
        if (!asset.movie) throw Error("Invalid sound movie reference.");
      }
      if (generated === true || asset.movie) asset.generated = true;
      return asset;
    });
    if (cursor !== bytes.length) throw Error("Incomplete sound asset table.");
    return new Soundtrack(
      clips.map((clip) => {
        if (!Number.isInteger(clip.asset)) throw Error("Invalid WAV reference.");
        return { ...clip, asset: pool[clip.asset] };
      }),
    );
  }

  // A track dissolves across its overlap. Separate tracks are additive.
  // Use half-open intervals for sample-accurate starts at any frame rate.
  render(first, count, frameRate, length) {
    const clock = FrameRate.from(frameRate);
    const fps = clock.fps;
    const out = new Float32Array(count * 2);
    const step = fps / SOUND_RATE;
    // A seek or an encoder block must not rebuild thousands of keyframes.
    if (this.#clock?.n !== clock.n || this.#clock.d !== clock.d) {
      this.#timing.clear();
      this.#clock = clock;
    }
    for (const row of this.rows)
      for (const [i, clip] of row.entries()) {
        const { asset, start, end, pan } = clip;
        if (!this.#timing.has(clip)) this.#timing.set(clip, soundTiming(clip, clock));
        const timing = this.#timing.get(clip);
        const begin = Math.max(first, timing.begin);
        const stop = Math.min(
          first + count,
          clock.ticks(Math.min(end, length), SOUND_RATE, "ceil"),
        );
        if (stop <= begin) continue;
        const overlapIn = (row[i - 1]?.end ?? 0) - start;
        const overlapOut = end - (row[i + 1]?.start ?? end);
        const left = Math.cos(((1 + pan) * Math.PI) / 4) * Math.SQRT1_2;
        const right = Math.sin(((1 + pan) * Math.PI) / 4) * Math.SQRT1_2;
        const { frames, channels, read } = asset;
        for (let n = begin; n < stop; n++) {
          const elapsed = Math.max(0, n * step - start),
            remaining = end - start - elapsed;
          const pos = soundPosition(clip, timing, n, elapsed, fps);
          if (pos < 0 || pos >= frames) continue;
          const base = Math.floor(pos),
            fraction = pos - base;
          const index = base * channels,
            next = base + 1 < frames ? index + channels : index;
          let l = read(index) * (1 - fraction) + read(next) * fraction;
          let r = channels === 1 ? l : read(index + 1) * (1 - fraction) + read(next + 1) * fraction;
          const gain = timing.curve
            ? Math.fround(10 ** (soundGain(timing.curve, n) / 20))
            : timing.gain;
          let weight = channels === 1 ? gain * Math.SQRT1_2 : gain;
          if (overlapIn > elapsed) weight *= elapsed / overlapIn;
          if (overlapOut > remaining) weight *= remaining / overlapOut;
          weight *= soundFade(clip, timing, n, elapsed);
          if (pan !== null) {
            const sum = l + r;
            l = sum * left;
            r = sum * right;
          }
          if (timing.level.length) weight *= 10 ** (soundValue(timing.level, n) / 20);
          if (timing.balance.length) {
            const balance = soundValue(timing.balance, n);
            l *= 1 - Math.max(0, balance);
            r *= 1 + Math.min(0, balance);
          }
          const p = (n - first) * 2;
          out[p] += l * weight;
          out[p + 1] += r * weight;
        }
      }
    for (let i = 0; i < out.length; i++) out[i] = Math.max(-1, Math.min(1, out[i]));
    return out;
  }
}

// Schedule short buffers against the hardware clock. Recycling scheduled
// sources on pause/seek prevents stale audio during edits or export.
class SoundPreview {
  #context;
  #timer;
  #nodes = new Set();
  #anchor;
  #start;
  stop() {
    clearInterval(this.#timer);
    this.#timer = undefined;
    for (const node of this.#nodes) {
      node.stop();
      node.disconnect();
    }
    this.#nodes.clear();
  }
  time(now) {
    return this.#timer === undefined
      ? now
      : this.#anchor + (this.#context.currentTime - this.#start) * 1000;
  }
  play(track, timeline, notify, anchor = performance.now()) {
    this.stop();
    if (!track?.clips.length || !timeline.playing) return;
    const failed = (error) => {
      this.stop();
      notify("Audio preview unavailable. " + (error.message ?? error));
    };
    try {
      const ctx = (this.#context ??= new AudioContext());
      ctx.resume().catch(failed);
      // Give the first buffer a brief scheduling lead even when this is
      // the first click that unlocked the device's audio output.
      this.#start = ctx.currentTime + 0.025;
      this.#anchor = anchor;
      const clock = timeline.clock.scaled(timeline.speed);
      const period = BigInt(timeline.length) * BigInt(SOUND_RATE) * BigInt(clock.d);
      const first =
        timeline.seconds() === timeline.seconds(timeline.frame)
          ? clock.ticks(timeline.frame, SOUND_RATE, "ceil")
          : Math.ceil((timeline.seconds() * SOUND_RATE) / timeline.speed);
      let written = 0;
      const schedule = () => {
        try {
          const now = Math.max(0, Math.floor((ctx.currentTime - this.#start) * SOUND_RATE));
          written = Math.max(written, now);
          while (written < now + SOUND_RATE) {
            const count = SOUND_RATE / 4;
            const buffer = ctx.createBuffer(2, count, SOUND_RATE);
            const left = buffer.getChannelData(0),
              right = buffer.getChannelData(1);
            let cursor = 0;
            while (cursor < count) {
              // Rounding one loop's duration and repeating it would drift.
              const sample = first + written + cursor;
              const loop = Number((BigInt(sample) * BigInt(clock.n)) / period);
              const at = sample - clock.ticks(loop * timeline.length, SOUND_RATE, "ceil");
              const end = clock.ticks((loop + 1) * timeline.length, SOUND_RATE, "ceil");
              const size = Math.min(end - sample, count - cursor);
              const pcm = track.render(at, size, clock, timeline.length);
              for (let i = 0; i < size; i++) {
                left[cursor + i] = pcm[2 * i];
                right[cursor + i] = pcm[2 * i + 1];
              }
              cursor += size;
            }
            const source = ctx.createBufferSource();
            source.buffer = buffer;
            source.connect(ctx.destination);
            this.#nodes.add(source);
            source.onended = () => {
              this.#nodes.delete(source);
              source.disconnect();
            };
            const start = this.#start + written / SOUND_RATE;
            const late = Math.max(0, ctx.currentTime - start);
            source.start(start, Math.min(late, buffer.duration));
            written += count;
          }
        } catch (error) {
          failed(error);
        }
      };
      this.#timer = setInterval(schedule, 160);
      schedule();
    } catch (error) {
      failed(error);
    }
  }
}

class SoundEditor {
  track = new Soundtrack();
  #open = false;
  #selected = 0;
  #previous;
  #shownFrame;
  #version = 0;
  #fields = {
    soundStart: "start",
    soundEnd: "end",
    soundOffset: "offset",
    soundSampleOffset: "audio_offset_samples",
    soundGain: "gain_db",
    soundEqualPower: "equal_power_fades",
    soundPan: "pan",
    soundFadeIn: "fade_in",
    soundFadeOut: "fade_out",
    soundRow: "track",
  };

  constructor($, editor) {
    this.$ = $;
    this.editor = editor;
    $("audioToggle").onclick = () => {
      this.#open = !this.#open;
      this.refresh();
    };
    $("addWav").onclick = () => $("wavFile").click();
    $("wavFile").onchange = (event) => {
      const file = event.target.files[0];
      event.target.value = "";
      if (file) this.add(file);
    };
    $("soundClip").onchange = () => this.#select(Number($("soundClip").value));
    $("soundRemove").onclick = () => {
      const clips = this.track.clips.filter((_, i) => i !== this.#selected);
      this.#commit(clips, Math.max(0, Math.min(this.#selected, clips.length - 1)), editor.frame);
    };
    $("soundCopy").onclick = () => {
      const clip = this.track.clips[this.#selected];
      this.#insert(clip.asset, clip);
    };
    $("soundUndo").onclick = () => {
      const { track, selected, frame } = this.#previous;
      this.#previous = null;
      this.track = track;
      this.#selected = selected;
      this.editor.jumpTo(frame);
    };
    $("soundReset").onclick = () => this.#change("keys", []);
    $("soundAutomate").onclick = () => {
      $("soundKeys").hidden = !$("soundKeys").hidden;
      this.refresh();
    };
    $("gainKeyAdd").onclick = () => this.#key(false);
    $("gainKeyRemove").onclick = () => this.#key(true);
    $("gainKeyClear").onclick = () => this.#automate([], []);
    for (const [id, key] of Object.entries(this.#fields)) {
      const field = $(id);
      if (!field) continue;
      field.onchange = () => {
        if (key === "equal_power_fades") return this.#change(key, field.checked);
        if (key === "audio_offset_samples" && field.value === "")
          return this.#change(key, undefined);
        const val = id === "soundRow" ? Number(field.value) : field.valueAsNumber;
        this.#change(key, key === "pan" && field.value === "" ? null : val);
      };
      field.onkeydown = (e) => {
        if (e.key === "Enter") field.blur();
      };
    }
    this.#gestures($("soundWave"));
  }

  #gestures(canvas) {
    // Keep the immutable clip list until release so cancellation and undo
    // apply to a whole drag, regardless of pointer event frequency.
    let drag;
    const position = (e) => {
      const rect = canvas.getBoundingClientRect();
      const { length } = this.editor.sequence;
      return {
        frame: Math.min(
          length - 1,
          Math.max(0, Math.floor(((e.clientX - rect.left) * length) / rect.width)),
        ),
        row: Math.min(
          this.#rows() - 1,
          Math.max(0, Math.floor(((e.clientY - rect.top) * this.#rows()) / rect.height)),
        ),
      };
    };
    canvas.onpointerdown = (e) => {
      if (e.button !== 0 || drag) return;
      const { frame, row } = position(e);
      const index = this.track.clips.findLastIndex(
        (c) => c.track === row && frame >= c.start && frame < c.end,
      );
      canvas.setPointerCapture(e.pointerId);
      drag = { pointer: e.pointerId, frame, index, source: this.track };
    };
    canvas.onpointermove = (e) => {
      if (drag?.pointer !== e.pointerId || drag.index < 0 || drag.source !== this.track) return;
      const { frame, row } = position(e);
      const clip = this.track.clips[drag.index];
      const duration = clip.end - clip.start;
      const start = Math.max(
        0,
        Math.min(this.editor.sequence.length - duration, clip.start + frame - drag.frame),
      );
      drag.pending = { ...clip, start, end: start + duration, track: row };
      this.#paint(drag.index, drag.pending);
    };
    canvas.onpointerup = (e) => {
      if (drag?.pointer !== e.pointerId) return;
      const { index, pending, source } = drag;
      drag = undefined;
      if (source !== this.track) return;
      const clip = this.track.clips[index];
      if (pending && (clip.start !== pending.start || clip.track !== pending.track)) {
        const clips = this.track.clips.slice();
        clips[index] = pending;
        return this.#commit(clips, index, pending.start);
      }
      if (index >= 0) this.#selected = index;
      this.editor.jumpTo(position(e).frame);
    };
    canvas.onlostpointercapture = canvas.onpointercancel = (e) => {
      if (drag?.pointer !== e.pointerId) return;
      drag = undefined;
      this.refresh();
    };
  }

  restore(track, state) {
    this.#version++;
    this.track = track ?? new Soundtrack();
    this.#selected =
      Number.isInteger(state?.selected) && this.track.clips[state.selected] ? state.selected : 0;
    this.#open = Boolean(this.track.clips.length && state?.open !== false);
    this.#previous = null;
  }

  // Paired sound/picture edits are undone by the sequence editor. An old
  // sound-only snapshot must not silently roll back a linked retime.
  replaceTrack(next) {
    this.track = next;
    this.#selected = Math.min(this.#selected, Math.max(0, next.clips.length - 1));
    this.#previous = null;
    this.#shownFrame = undefined;
  }

  state() {
    return { selected: this.#selected, open: this.#open };
  }

  async add(file) {
    const version = ++this.#version;
    try {
      if (this.editor.editingChild) throw Error("Return to the parent film to add audio.");
      if (!this.editor.sequence.length) throw Error("Add a picture shot before attaching sound.");
      if (file.size > 32 << 20) throw Error("Choose a WAV file up to 32 MiB.");
      const bytes = new Uint8Array(await file.arrayBuffer());
      if (version !== this.#version) return;
      this.#open = true;
      this.#insert(new WaveAsset(file.name, bytes));
    } catch (error) {
      this.editor.notify(error);
    }
  }

  #insert(asset, copy) {
    const { frame, sequence, speed } = this.editor;
    const duration = copy
      ? copy.end - copy.start
      : sequence.clock.scaled(Number(speed)).framesForSamples(asset.frames, asset.rate);
    const end = Math.min(sequence.length, frame + duration);
    const track = this.track.rows.findIndex(
      (row) => !row.some((c) => c.start < end && c.end > frame),
    );
    if (track < 0) return this.editor.notify("All eight audio tracks are in use here.");
    const item = { asset, ...copy, start: frame, end, track };
    this.#commit([...this.track.clips, item], this.track.clips.length, frame);
  }

  #select(index) {
    this.#selected = index;
    this.editor.jumpTo(this.track.clips[index].start);
  }

  #change(key, value) {
    const clips = this.track.clips.slice();
    const clip = clips[this.#selected];
    if (key === "gain_db" && Array.isArray(clip.gain_db)) {
      const at = this.editor.frame - clip.start;
      if (at < 0 || at >= clip.end - clip.start) {
        this.refresh();
        return this.editor.notify("Seek inside the selected sound clip to change its gain curve.");
      }
      const curve = clip.gain_db.slice();
      const index = curve.findIndex((k) => k.at >= at);
      if (index < 0) curve.push({ at, value });
      else if (curve[index].at === at) curve[index] = { ...curve[index], value };
      else if (index === 0 && curve[0].audio_range) {
        const { audio_range, ...first } = curve[0];
        curve[0] = first;
        curve.unshift({ at, value, audio_range });
      } else curve.splice(index, 0, { at, value });
      value = curve;
    }
    clips[this.#selected] = { ...clip, [key]: value };
    this.#commit(clips, this.#selected, key === "start" ? value : this.editor.frame);
  }

  #key(remove) {
    const clip = this.track.clips[this.#selected];
    const at = this.editor.frame - clip.start;
    if (at < 0 || at >= clip.end - clip.start)
      return this.editor.notify("Seek inside the selected sound clip first.");
    const update = (points, value) => {
      const keys = points.filter(([frame]) => frame !== at);
      if (!remove) keys.push([at, value]);
      return keys.sort((a, b) => a[0] - b[0]);
    };
    this.#automate(
      update(clip.gain_keys, this.$("keyGain").valueAsNumber),
      update(clip.pan_keys, this.$("keyBalance").valueAsNumber),
    );
  }

  #automate(gain_keys, pan_keys) {
    const clips = this.track.clips.slice();
    clips[this.#selected] = { ...clips[this.#selected], gain_keys, pan_keys };
    this.#commit(clips, this.#selected, this.editor.frame);
  }

  #commit(clips, index, frame) {
    try {
      const next = new Soundtrack(clips);
      this.#previous = { track: this.track, selected: this.#selected, frame: this.editor.frame };
      this.track = next;
      this.#selected = index;
      this.editor.jumpTo(frame);
    } catch (error) {
      this.editor.notify(error);
      this.refresh();
    }
  }

  #rows() {
    return 1 + this.track.rows.findLastIndex((row) => row.length);
  }

  refresh() {
    const $ = this.$,
      hasShots = Boolean(this.editor.sequence.length) && !this.editor.editingChild;
    $("audioToggle").hidden = !hasShots;
    $("audioToggle").textContent = this.track.clips.length
      ? "Audio · " + this.track.clips.length
      : "Audio";
    $("audioToggle").setAttribute("aria-expanded", String(this.#open));
    $("audioPanel").hidden = !hasShots || !this.#open;
    if ($("audioPanel").hidden) return;
    const clip = this.track.clips[this.#selected];
    $("soundUndo").disabled = !this.#previous;
    $("soundHelp").hidden = Boolean(clip);
    $("soundOptions").hidden = $("soundLane").hidden = !clip;
    if (!clip) {
      $("soundKeys").hidden = true;
      return;
    }
    const select = $("soundClip");
    select.replaceChildren();
    for (const [i, c] of this.track.clips.entries())
      select.add(new Option("A" + (c.track + 1) + " · " + c.asset.name, String(i)));
    select.value = String(this.#selected);
    select.title = clip.asset.name + " · " + clip.asset.seconds.toFixed(3) + " s";
    $("soundReset").hidden = !clip.keys.length;
    const keys = [...new Set([...clip.gain_keys, ...clip.pan_keys].map(([frame]) => frame))].sort(
      (a, b) => a - b,
    );
    $("soundAutomate").textContent = keys.length ? "Keys · " + keys.length : "Keys";
    $("soundAutomate").setAttribute("aria-expanded", String(!$("soundKeys").hidden));
    $("gainKeyClear").disabled = !keys.length;
    const goto = $("soundJump");
    goto.replaceChildren(new Option("Jump to", ""));
    for (const at of keys)
      goto.add(new Option("Frame " + (at + clip.start), String(at + clip.start)));
    goto.disabled = !keys.length;
    goto.onchange = () => {
      if (goto.value) this.editor.jumpTo(Number(goto.value));
    };
    for (const [id, key] of Object.entries(this.#fields)) {
      const field = $(id);
      if (!field) continue;
      if (key === "equal_power_fades") field.checked = Boolean(clip[key]);
      else if (!Array.isArray(clip[key])) field.value = clip[key] ?? "";
    }
    $("soundGain").title = Array.isArray(clip.gain_db)
      ? "Editing this value sets a gain curve key at the playhead."
      : "Base gain in decibels";
    this.#paint();
    this.#shownFrame = undefined;
    this.show(this.editor.frame);
  }

  show(frame) {
    if (!this.#open || !this.track.clips.length || !this.editor.sequence.length) return;
    const clip = this.track.clips[this.#selected];
    const local = frame - clip.start;
    const gain = this.$("soundGain");
    if (Array.isArray(clip.gain_db) && document.activeElement !== gain)
      gain.value = Number(soundGain(clip.gain_db, local).toFixed(5));
    this.$("soundLane").style.setProperty(
      "--head",
      (100 * (frame + 0.5)) / this.editor.sequence.length + "%",
    );
    // Redrawing a still (for example after a viewport resize) must not
    // overwrite gain or balance values waiting for Set key.
    if (!this.$("soundKeys").hidden && this.#shownFrame !== frame) {
      this.#shownFrame = frame;
      const update = (id, keys) => {
        const control = this.$(id);
        if (document.activeElement !== control)
          control.value = keys.length ? Number(soundValue(keys, local).toFixed(5)) : 0;
      };
      update("keyGain", clip.gain_keys);
      update("keyBalance", clip.pan_keys);
      this.$("gainKeyAdd").disabled = local < 0 || frame >= clip.end;
      this.$("gainKeyRemove").disabled =
        !clip.gain_keys.some(([at]) => at === local) && !clip.pan_keys.some(([at]) => at === local);
    }
  }

  #paint(dragged = -1, pending) {
    const canvas = this.$("soundWave");
    const rows = this.#rows();
    const { sequence, speed } = this.editor;
    const clock = sequence.clock.scaled(Number(speed));
    const width = (canvas.width = Math.max(512, Math.min(3000, canvas.clientWidth * 2)));
    const h = 42;
    canvas.height = rows * h;
    canvas.style.height = (rows * h) / 2 + "px";
    const ctx = canvas.getContext("2d");
    const scale = width / sequence.length;
    for (const [index, original] of this.track.clips.entries()) {
      const clip = index === dragged ? pending : original;
      const { asset, start, end, track } = clip;
      const timing = soundTiming(clip, clock, true);
      const y = track * h,
        selected = index === (dragged >= 0 ? dragged : this.#selected);
      ctx.fillStyle = selected ? "#275556" : "#203c45";
      ctx.fillRect(start * scale, y, (end - start) * scale, h - 2);
      ctx.fillStyle = selected ? "#73e0c4" : "#6399ac";
      for (let x = Math.floor(start * scale); x < Math.min(width, end * scale); x += 2) {
        const elapsed = Math.max(0, x / scale - start);
        const n = Math.max(timing.begin, Math.round(clock.seconds(start + elapsed) * SOUND_RATE));
        const base = Math.floor(soundPosition(clip, timing, n, elapsed, clock.fps));
        if (base < 0 || base >= asset.frames) continue;
        let peak = 0;
        for (let n = base; n < Math.min(base + 32, asset.frames); n++) {
          for (let ch = 0; ch < asset.channels; ch++)
            peak = Math.max(peak, Math.abs(asset.read(n * asset.channels + ch)));
        }
        const gain =
          soundGain(clip.gain_db, elapsed) +
          (clip.gain_keys.length ? soundValue(clip.gain_keys, elapsed) : 0);
        const fade = soundFade(clip, timing, n, elapsed);
        const amplitude = Math.min(
          h / 2 - 3,
          Math.sqrt(peak * fade * 10 ** (gain / 20)) * (h / 2 - 3),
        );
        ctx.fillRect(x, y + h / 2 - amplitude, 2, Math.max(1, 2 * amplitude));
      }
      if (selected) {
        ctx.strokeStyle = "#88ebd3";
        ctx.strokeRect(start * scale + 1, y + 1, (end - start) * scale - 2, h - 4);
        ctx.fillStyle = "#ffb188";
        for (const [at] of [...clip.gain_keys, ...clip.pan_keys])
          ctx.fillRect((start + at) * scale - 2, y + 1, 4, 8);
        if (Array.isArray(clip.gain_db)) {
          ctx.fillStyle = "#9fcaff";
          for (const { at } of clip.gain_db)
            if (at >= 0 && at < end - start)
              ctx.fillRect((start + at) * scale - 1, y + h - 8, 2, 5);
        }
      }
    }
  }
}
