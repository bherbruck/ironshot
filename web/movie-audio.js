// Decode once at import. The film pool owns the result alongside local WAVs,
// so editing, bundle reloads and rendering never need a live media element.
class MovieAudio {
  static #headerBytes = 58;
  static #frameBytes = 8; // two IEEE float32 samples
  static #checkSize(frames, name) {
    if (frames * this.#frameBytes + this.#headerBytes > 32 << 20)
      throw Error(
        "Audio from " +
          name +
          " exceeds the 32 MiB WAV budget at 48 kHz stereo. " +
          "Use a shorter source, a separate WAV, or audio:false.",
      );
  }

  static async decode(asset) {
    if (!asset?.video || asset.composition || asset.frames || !asset.bytes?.byteLength)
      throw Error("Choose a local movie to decode its soundtrack.");
    const { name, bytes, duration } = asset;
    // Only a positively identified silent movie is safe to skip. Unknown
    // containers may still decode, and a codec error must not mute a film.
    const known = typeof MovieClock !== "undefined" ? MovieClock.hasAudio(asset) : null;
    if (known === false) return null;
    if (!Number.isFinite(duration) || duration <= 0)
      throw Error("Use a seekable movie with a known duration.");
    this.#checkSize(Math.ceil(duration * SOUND_RATE), name);
    let audio;
    try {
      if (
        known &&
        MovieClock.opus &&
        typeof AudioDecoder === "function" &&
        typeof EncodedAudioChunk === "function"
      )
        audio = await this.#opus(asset);
      // decodeAudioData resamples to the context rate and detaches the
      // supplied buffer. Copy just this plate's range, preserving the video.
      if (!audio && typeof OfflineAudioContext === "function") {
        const context = new OfflineAudioContext(2, 1, SOUND_RATE);
        audio = await context.decodeAudioData(new Uint8Array(bytes).buffer);
      }
    } catch (cause) {
      throw Error(
        "Cannot decode audio from " +
          name +
          ". Check the track or codec. " +
          (cause?.message || "") +
          " Use a separate WAV or audio:false.",
        { cause },
      );
    }
    if (!audio && typeof OfflineAudioContext !== "function")
      throw Error("Web Audio is unavailable for " + name + ". Use a separate WAV or audio:false.");
    if (!Number.isSafeInteger(audio?.length) || audio.length < 1 || !audio.numberOfChannels)
      throw Error("No readable audio samples in " + name + ". Use a separate WAV or audio:false.");
    if (audio.sampleRate !== SOUND_RATE)
      throw Error("Could not resample audio from " + name + " to 48 kHz.");
    // Check the actual decoded length before allocating a downmix or WAV.
    this.#checkSize(audio.length, name);
    if (audio.numberOfChannels > 2) audio = await this.#downmix(audio, name);
    const stem = name.slice(0, 236).replace(/[\uD800-\uDBFF]$/, "");
    return new WaveAsset(stem + ".wav", this.#wave(audio));
  }

  // Opus TOC durations in 48 kHz samples (RFC 6716, section 3).
  static #frames(data) {
    const config = data[0] >> 3;
    const span =
      config < 12
        ? [480, 960, 1920, 2880][config & 3]
        : config < 16
          ? 480 << (config & 1)
          : 120 << (config & 3);
    const count = [1, 2, 2, data[1] & 63][data[0] & 3];
    if (!count || span * count > 5760) throw Error("Invalid Opus packet duration.");
    return span * count;
  }

  static async #opus(asset) {
    const track = MovieClock.opus(asset);
    if (!track) return null;
    const config = { codec: "opus", sampleRate: SOUND_RATE, numberOfChannels: track.channels };
    if (!(await AudioDecoder.isConfigSupported(config)).supported) return null;

    // Supply elementary Opus (no description). Decode the encoder delay
    // and trim it once, in samples, independent of demuxer timestamp rounding.
    const skip = track.preSkip || Math.round((track.delayNs * SOUND_RATE) / 1e9);
    if (skip > 65535) throw Error("Invalid Opus codec delay.");
    let frames = 0,
      length = 0;
    const packets = [];
    for (const packet of track.packets) {
      if (!packet) return null;
      const { data, paddingNs } = packet;
      const count = this.#frames(data);
      const padding = Math.round((Math.abs(paddingNs) * SOUND_RATE) / 1e9);
      if (padding > count) throw Error("Invalid Opus discard padding.");
      const start = Math.max(skip, frames + (paddingNs < 0 ? padding : 0));
      const end = frames + count - (paddingNs > 0 ? padding : 0);
      packets.push({ data, timestamp: Math.round((frames * 1e6) / SOUND_RATE), start, end });
      frames += count;
      length += Math.max(0, end - start);
      // Include at most one full packet of encoder tail padding.
      this.#checkSize(frames - skip - 5760, asset.name);
    }
    this.#checkSize(length, asset.name);
    if (!length) throw Error("Empty Opus audio track.");
    const planes = Array.from({ length: track.channels }, () => new Float32Array(frames));
    let offset = 0,
      failure,
      resume;
    const decoder = new AudioDecoder({
      output(buffer) {
        try {
          if (
            buffer.sampleRate !== SOUND_RATE ||
            buffer.numberOfChannels !== planes.length ||
            offset + buffer.numberOfFrames > frames
          )
            throw Error("Unexpected Opus output format.");
          for (const [planeIndex, plane] of planes.entries())
            buffer.copyTo(plane.subarray(offset), { format: "f32-planar", planeIndex });
          offset += buffer.numberOfFrames;
        } catch (error) {
          failure = error;
        } finally {
          buffer.close();
        }
      },
      error(error) {
        failure = error;
        resume?.();
      },
    });
    try {
      decoder.configure(config);
      for (const { data, timestamp } of packets) {
        // Intermediate flushes reset Opus prediction state in Chromium.
        if (decoder.decodeQueueSize >= 32)
          await new Promise((resolve) => {
            resume = resolve;
            decoder.addEventListener("dequeue", resolve, { once: true });
          });
        if (failure) throw failure;
        decoder.decode(new EncodedAudioChunk({ type: "key", timestamp, data }));
      }
      await decoder.flush();
      if (failure) throw failure;
      if (offset !== frames) throw Error("Incomplete Opus output.");
    } finally {
      if (decoder.state !== "closed") decoder.close();
    }
    for (const plane of planes) {
      let at = 0;
      for (const { start, end } of packets) {
        if (start >= end) continue;
        plane.copyWithin(at, start, end);
        at += end - start;
      }
    }
    return {
      numberOfChannels: track.channels,
      sampleRate: SOUND_RATE,
      length,
      getChannelData: (i) => planes[i],
      gain: 10 ** (track.gainDb / 20),
    };
  }

  static async #downmix(audio, name) {
    // Web Audio defines speaker downmix coefficients for quad and 5.1.
    // Other layouts would silently drop every channel after front L/R.
    if (![4, 6].includes(audio.numberOfChannels))
      throw Error("Unsupported channel layout in " + name + ". Use a separate stereo WAV.");
    try {
      const context = new OfflineAudioContext(2, audio.length, SOUND_RATE);
      const source = context.createBufferSource();
      source.buffer = audio;
      source.connect(context.destination);
      source.start();
      return await context.startRendering();
    } catch (cause) {
      throw Error("Could not downmix " + name + ". Use a separate stereo WAV.", { cause });
    }
  }

  static #wave(audio) {
    const size = audio.length * this.#frameBytes;
    const bytes = new Uint8Array(this.#headerBytes + size);
    const file = new DataView(bytes.buffer);
    file.setUint32(0, 0x52494646); // RIFF
    file.setUint32(4, bytes.length - 8, true);
    file.setUint32(8, 0x57415645); // WAVE
    file.setUint32(12, 0x666d7420); // fmt
    file.setUint32(16, 18, true);
    file.setUint16(20, 3, true); // WAVE_FORMAT_IEEE_FLOAT
    file.setUint16(22, 2, true);
    file.setUint32(24, SOUND_RATE, true);
    file.setUint32(28, SOUND_RATE * this.#frameBytes, true);
    file.setUint16(32, this.#frameBytes, true);
    file.setUint16(34, 32, true);
    file.setUint16(36, 0, true); // no extra format bytes
    file.setUint32(38, 0x66616374); // fact
    file.setUint32(42, 4, true);
    file.setUint32(46, audio.length, true);
    file.setUint32(50, 0x64617461); // data
    file.setUint32(54, size, true);

    // Match Soundtrack's equal-power mono pan. Preserve stereo headroom,
    // including out-of-range samples, until the final mix.
    const mono = audio.numberOfChannels === 1;
    const left = audio.getChannelData(0);
    const right = mono ? left : audio.getChannelData(1);
    const gain = (audio.gain ?? 1) * (mono ? Math.SQRT1_2 : 1);
    for (let i = 0, p = this.#headerBytes; i < audio.length; i++, p += this.#frameBytes) {
      file.setFloat32(p, left[i] * gain, true);
      file.setFloat32(p + 4, right[i] * gain, true);
    }
    return bytes;
  }
}
