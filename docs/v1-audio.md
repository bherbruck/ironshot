# Clip audio in Bloodshot v1 projects

Use a local recording and a project frame rate to automate volume independently of the source playback clock. Ironshot decodes through FFmpeg and mixes stereo at 48 kHz. Install `ffmpeg` and `ffprobe` on the executable search path.

Save this example as `mix.json` next to a recording named `voice.wav` with at least two seconds of audio. Render with `ironshot project render mix.json -o mix.wav`. To extract one second starting at frame 12, use `ironshot project render mix.json --at 12 --limit 24 -o excerpt.wav`.

```json
{
  "version": 1,
  "rate": "24",
  "size": [640, 360],
  "media": {
    "bg": {"type": "solid", "color": "#20252B"},
    "voice": "voice.wav"
  },
  "clips": [
    {"id": "background", "src": "bg", "track": 0, "at": 0, "in": 0, "duration": 48},
    {
      "id": "dialogue", "src": "voice", "track": 1,
      "at": 0, "in": 0, "duration": 48,
      "audio_offset_samples": -240,
      "fade_in": 2, "fade_out": 4,
      "gain_db": [
        {"at": 0, "value": -12, "ease": "smooth"},
        {"at": 12, "value": -3, "ease": "hold"},
        {"at": 24, "value": -6, "ease": "bezier", "bezier": [0.25, 0.1, 0.75, 1]},
        {"at": 44, "value": -12}
      ]
    }
  ]
}
```

## Timing and level

- `gain_db` accepts a scalar or 1 through 65,536 keys. Values range from −120 to +36 dB. The default is 0 dB.
- Key times are strictly increasing signed integer frames relative to the clip's start on the project timeline. Keys may precede or follow the visible clip. The first and last values hold outside the keyed range. Changes to the source in-point, playback rate or source remapping leave this project-time envelope in place.
- The outgoing `ease` is `linear` by default. Use `hold` for a step, `smooth` for a cubic ease or `bezier` with four unit-range controls `[x1,y1,x2,y2]`. The first key may carry `audio_range` metadata with `quiet` and `loud` levels. Playback uses the authored key values.
- Ironshot places each gain key at the nearest absolute PCM sample, rounding ties to even. It interpolates decibels at each sample and converts to amplitude using `10^(dB/20)`. A linear ramp from −20 dB to 0 dB therefore reaches about 31.6% amplitude halfway through. Seeking an excerpt preserves the envelope phase.
- `fade_in` and `fade_out` use quarter-sine curves over project frames. Their sum must fit the clip. For an equal-power crossfade, overlap clips on separate tracks and give each the same fade duration as the overlap.
- `audio_offset_samples` accepts integers from −480000 to 480000 on an audio source at speed 1 without a ramp. Positive offsets select later samples. Negative offsets select earlier ones. In the example, −240 introduces 5 ms of silence. Samples outside the decoded buffer are silent.

## Native mixer controls and limits

Bloodshot v1 has no audio pan field. In Ironshot's native sound strips, `pan` positions a point source with equal-power stereo gains. Omit it to retain the input stereo image. The optional `pan_keys` and `gain_keys` arrays contain local frame and value pairs. They control the stereo balance and gain fader after source processing. Native strips also accept keyed `gain_db` and can request `equal_power_fades`. Their original default fades remain linear.

The mixer evaluates gain on demand and stores the keys in memory. It has no envelope files or envelope-duration quota. Decoded stereo buffers share a 512 MiB project budget. Ironshot retains its timeline convention of starting frame ranges at the first sample on or after the boundary. Excerpt lengths can differ by one sample from renderers that round both range endpoints to nearest. FFmpeg channel conversion and resampling can also affect exact waveform comparisons.
