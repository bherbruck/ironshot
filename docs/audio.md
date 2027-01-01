# Synchronize supplied sound with a render

Ironshot uses the picture timeline for duration, decodes local files with
FFmpeg, and mixes stereo PCM at 48 kHz in Rust. A movie can provide the first
audio stream. Point each strip at a file relative to the project JSON.

In this two-second example, a local recording ducks under a voice, and a
mechanical contact sound lands 0.75 seconds into the shot. Supply your own
files. No recordings or synthesized sounds are bundled.

```json
{
  "tracks": [[{"start": 0, "end": 48}]],
  "sound": [
    [{
      "input": "room.wav", "start": 0, "end": 48, "gain_db": -5,
      "duck": {"track": 1, "depth_db": -8, "lookahead_ms": 8}
    }],
    [{"input": "voice.wav", "start": 8, "end": 42, "fade_out": 2}],
    [{
      "input": "contact.wav", "start": 0, "end": 48,
      "bpm": 120, "align_onset": true,
      "triggers": [{"beat": 1.5, "pan": 0.4, "gain_db": -6}]
    }]
  ]
}
```

```sh
ironshot --project edit.json --fps 24 -o mix.wav --qa-report mix.json
ironshot --project edit.json --fps 24 -o assembly.mov
ironshot listen assembly.mov
```

## Timing and sample playback

- Strips include `start` and exclude `end`. Frame zero is the first frame.
  Overlaps within one track crossfade. Independent tracks sum. Strip gain and
  fades apply after sample playback. The default preserves the original stereo
  channels.
- Without `triggers`, a strip plays a continuous recording. `offset` skips
  source seconds. Optional `keys` map local frames to source seconds relative
  to the offset. See [timed sound tracks](film.md#place-audio-on-the-timeline).
- A `triggers` array instead launches a fresh copy of the recording for every
  event. Tails can overlap and stop at the strip end. Each event takes exactly
  one local position. `{"sample": 36000}`, `{"frame": 18}` at 24 fps, and
  `{"beat": 1.5}` at 120 BPM all select the same instant in a strip starting
  at frame zero. The strip's `bpm` must be positive for beat positions.
  Fractional beats round directly to a sample. Frame cues use the first sample
  at or after the absolute frame boundary. Use either triggers or remap keys.
- `align_onset` skips leading audio up to the first sample reaching 10% of
  the largest absolute amplitude after `offset`. It defaults to false.
  A trigger's `pitch` is a playback speed multiplier from 0.125 through 8,
  defaulting to 1. Doubling speed halves playback duration.
- Strip and trigger `gain_db` values add in decibels. Each accepts −120 to
  +36 dB. A trigger can override the strip's `pan`. Explicit pan routes the
  normalized mid channel through equal-power sine and cosine gains.
  −1 is left, 0 is center and 1 is right. Omit it to retain stereo separation.
- For a native animation cue use `ironshot::edit::BeatGrid::new(bpm)?`.
  The same grid provides `time(beat)?` for animation, `sample(beat, rate)?`
  for PCM and `phase(time)` for procedural motion. Set `origin` to shift beat zero.

## Sidechain ducking

`duck.track` is the zero-based index of another sound track. The detector
listens after that track's gain, pan, remapping and fades, before ducking.
This allows a later track to drive an earlier one without a feedback loop.

| Field | Default | Meaning |
| --- | ---: | --- |
| `depth_db` | −8 | Maximum reduction in dB, either sign accepted |
| `threshold_dbfs` | −34 | Power detector threshold with a 9 dB soft knee |
| `lookahead_ms` | 8 | How far to anticipate the key, from 0 to 5000 ms |
| `attack_ms` | 6 | Attenuation attack |
| `release_ms` | 130 | Return to the original level |

When seeking, the mixer reconstructs detector state from the start of
the strip and reads past the requested end for lookahead. This preserves
the timing of adjacent unmastered extracts. For a consistent loudness target,
apply `--lufs` to the full mix. The native [mastering API](../src/master.rs)
exposes both `duck` for whole buffers and `Ducker` for streaming use.

## Check the delivered audio

`ironshot listen FILE` prints JSON measured after decoding the first audio
stream. WAV export can also write the same measurements to a new file with
`--qa-report PATH`. It refuses to overwrite an existing file. For MP4 or MOV
run `listen` on the finished movie to include codec changes. PCM decoding
has a 512 MiB budget per QA run and per project's combined distinct sources.

- `frames` counts stereo frames at `sample_rate`. `first_signal_sample` is the
  first frame where either channel reaches −60 dBFS.
- `integrated_lufs`, `true_peak_dbtp`, `sample_peak_dbfs`, and `clipped_samples`
  come from the mastering meter. The clipping count covers individual samples
  strictly outside full scale. A previously clipped integer file may read zero.
- `rms_dbfs` and `dc_offset` hold left and right measurements.
  `stereo_correlation` is Pearson correlation, from −1 to 1.
- `largest_step` and `largest_step_sample` locate the largest adjacent-sample
  jump in either channel. `loop_seam_delta` measures the last-to-first jump.
  Steps use linear full-scale units. An intentional transient can be large.
- Undefined readings such as loudness below the gate, silent-channel dB levels
  and correlation with a constant channel are JSON `null`.
