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

## Route a mix through buses

Add a top-level `mix` object to an edit or save that object as a standalone
JSON file for `--mix`. For example, save this as `buses.json` to group a
voice and a room recording. The voice drives a compressor on the room bus
and feeds a shared reverb. A small fade on the master follows picture time.

```json
{
  "routes": ["voice", "room"],
  "buses": [
    {
      "name": "voice",
      "effects": [{"type": "high_pass", "hz": 80}],
      "sends": [{"bus": "space", "gain_db": [[0, -22], [24, -16]]}]
    },
    {
      "name": "room",
      "gain_db": -6,
      "effects": [{
        "type": "compressor", "sidechain": "voice",
        "threshold_db": -28, "ratio": 4, "attack_ms": 8, "release_ms": 180
      }],
      "sends": [{"bus": "space", "gain_db": -15}]
    },
    {
      "name": "space",
      "effects": [{"type": "reverb", "decay_s": 1.1, "damping": 0.4}]
    },
    {
      "name": "master",
      "gain_db": {"curve": "smooth", "keys": [[0, -3], [40, -3], [48, -60]]}
    }
  ]
}
```

```sh
ironshot --audio voice.wav --audio room.wav --mix buses.json --fps 24 --frames 48 -o take.wav
```

With an edit, `routes` gives one bus per sound track. With repeated
`--audio` it follows command-line order. Omit `routes` to start all tracks on
`master`. A strip's `bus` overrides its track route. Each bus forwards to
`master` unless it sets an `output` bus or uses `"send_only": true` to
disable its direct path. A send-only bus can drive a detector without
appearing in the mix. Ironshot adds a unity-gain master if omitted.

Each bus sums its inputs, applies `effects` in array order, then applies
`gain_db` and stereo balance (`pan`). A send copies the result to an
additional destination. Set `pre_fader` on the send to tap the processed
signal before gain and balance. Send gain still applies. Routing follows
dependencies regardless of declaration order. Duplicate names, unknown
destinations and feedback loops through sends, outputs or sidechains
produce errors.

With a mix graph, inputs sum at their specified gains. Leave headroom
before export or apply `--lufs` to the final master. Repeated `--audio`
without a mix keeps FFmpeg's normalized mixing behavior.

### Automation

Bus `gain_db`, bus `pan` and send `gain_db` each accept a number, a linear
list of `[frame, value]` pairs or an object containing `keys` and a
`curve`. Choose `hold`, `linear` or `smooth` (cubic easing with zero slope
at the endpoints). Keys use absolute picture frames, including for a
partial export. Controls interpolate per sample in dB or balance units.
Values outside the keyed interval hold the nearest endpoint. Use strictly
increasing frames, with up to 65,536 keys per control.

On an individual sound strip, `gain_keys` and `pan_keys` accept **local**
linear key pairs. For example, add `"gain_keys": [[0,-12],[10,0]]` for
a ten-frame gain rise relative to the strip's static gain.
`"pan_keys": [[0,-1],[24,1]]` moves the stereo balance from left to
right over a second at 24 fps. These controls follow the existing
strip/trigger panner and precede the strip duck detector. Balance
attenuates only the opposing channel, so zero preserves both channels.
The range is −1 through +1. Gains accept −120 through +36 dB.

### Inserts

| Type | Parameters |
| --- | --- |
| `high_pass` | Required `hz` from 1 to 20000. One-pole filter for DC and rumble. |
| `compressor` | Stereo peak detector. Default `threshold_db` −18, `ratio` 4, `knee_db` 6, `attack_ms` 5, `release_ms` 120, `makeup_db` 0. Optional `sidechain` uses another bus's post-fader signal. Zero attack gives immediate reduction. |
| `delay` | Required `time_ms` from 0.1 to 5000. `feedback` defaults to 0.25, maximum 0.99. `ping_pong` swaps channels on feedback and defaults to false. |
| `reverb` | Eight damped feedback paths. `decay_s` sets time to −60 dB at low frequencies from 0.05 to 30 seconds, default 1.4. `damping` controls high-frequency loss from 0 to 0.99, default 0.35. |

Delay and reverb default to `"wet": 1` for a parallel return. Set `wet`
between 0 and 1 when blending on the same bus. For 24 ms of reverb
pre-delay, place `{"type":"delay","time_ms":24,"feedback":0}` immediately
before the reverb in the return's `effects` array. Leave time after the
last strip for tails. The picture end cuts off all sound. For partial
exports with inserts, Ironshot runs the preceding audio through the graph
from the first active strip to recover envelope and delay state. Graphs
with only automation and routing seek directly. A graph supports 64
buses including master, up to 64 sends and eight inserts per bus, and a
shared budget of five million
stereo delay frames.

For native use see [`ironshot::master::mix`](../src/master/mix.rs).
Compile a `Router` once, call `process` with one stereo input per bus for
each 48 kHz sample, and inspect `outputs()` for post-fader bus taps.
Native automation keys use PCM sample indices.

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
