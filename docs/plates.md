# Composite footage with rendered shots

A plate is a local image, image sequence or video on the same timeline as a
3D shot. Paths are relative to the project JSON. This example puts the
built-in bearing over footage and adds a transparent lower third.

```json
{
  "tone_map": "clip",
  "tracks": [
    [
      {"plate": "media/table.mov", "start": 0, "end": 96, "offset": 1.5, "fit": "cover"}
    ],
    [
      {"start": 0, "end": 96, "transparent": true, "fade_in": 8, "orbit": [0, 35]}
    ],
    [
      {"plate": "labels/f######.png", "first": 0, "start": 24, "end": 72,
       "position": [0.25, 0.8], "scale": 0.4, "fade_out": 6}
    ]
  ]
}
```

Supply your own movie and 48 label frames named `f000000.png` through
`f000047.png`. Add `"input": "part.glb"` to the middle clip to use a local model.

```sh
ironshot --project edit.json --fps 24 --width 1280 --height 720 --at 36 -o check.png
ironshot --project edit.json --fps 24 --width 1280 --height 720 -o frames
```

## Timing and placement

- `start` is inclusive and `end` is exclusive, in project frames. Tracks run
  from back to front. Overlap two clips on the same track for a dissolve.
  Gaps and areas outside the plate stay transparent. Use `transparent: true`
  on the 3D shot to see lower layers through its background.
- `plate_fps` defaults to `--fps` and accepts integer rates from 1 to 240.
  It sets the playback rate of numbered images and the sampling cadence
  of decoded video. A single image is held for the whole clip.
- `offset` skips the given number of seconds at the source. For numbered
  sequences, `first` adds a file number offset. One consecutive group of
  `#` in the file name sets the minimum number of digits.
- `keys` contains pairs of local project frame and normalized source time
  across the clip duration. The first key must be at zero and the last at
  `end - start`. For a four-frame sequence at project rate, use
  `[[0,0.75],[3,0],[4,0]]` to play frames 3, 2, 1, 0. Equal values hold
  a frame. A value of 1 selects the final sample in the clip.
- `fit` defaults to `contain`, which preserves aspect ratio and leaves clear
  margins. `cover` fills the frame and crops overflow. `stretch` fills both
  axes independently. `scale` multiplies the fitted dimensions. `position`
  sets the plate center in normalized viewport coordinates from the top left,
  defaulting to `[0.5, 0.5]`.
- `opacity`, `fade_in` and `fade_out` apply to the original alpha. Fades use
  project frames. Use separate tracks for independent overlays.

## Media and color

PNG and JPEG decode as sRGB. Radiance HDR and OpenEXR are scene-linear.
EXR reads bare RGB or the first named Combined pass by default. Select an
RGB or XYZ group with `"exr_pass": "ViewLayer.DiffCol"`, or repeat a single
channel across RGB with `"exr_pass": "ViewLayer.Roughness.X"`. These fields
belong on the clip alongside `plate`. See [native passes](passes.md).
EXR expects premultiplied color
when alpha is present. PNG uses straight alpha. Filters and dissolves work
in premultiplied linear light to avoid colored fringes. The frame stores
8-bit alpha and floating-point RGB. EXR output retains HDR values.

Projects with plates default to `"tone_map": "clip"` for sRGB round trips.
Set `"tone_map": "agx"` for highlight compression on display outputs.
The selected grade applies to the entire edit.

MP4, MOV, M4V, MKV, WebM, AVI and GIF decoding requires `ffmpeg` and
`ffprobe` on PATH. Ironshot probes the first video stream when the clip
first becomes visible. Ordinary SDR footage follows the RGBA8/sRGB path.
Plate audio is excluded. Add sound with [timed sound tracks](film.md#place-audio-on-the-timeline) or `--audio`.
Sequential playback keeps a decoder open and repeated samples reuse the
last frame. Seeking or reversing can restart decoding. A missing image or
a requested sample past the movie ends the render with an error.

Decoded frames are limited to 8192 pixels per side and 33,554,432 pixels
total. Use local regular files. URLs and playlists are unsupported.

## Composite HDR footage

Use the same `plate` field for a tagged PQ or HLG movie. To check highlights,
render an EXR. For an SDR preview set the project's `tone_map` to `"agx"`.

```json
{
  "tone_map": "agx",
  "tracks": [[{"plate": "camera.mov", "start": 0, "end": 96}]]
}
```

```sh
ironshot --project hdr.json --fps 24 --at 36 -o linear.exr
ironshot --project hdr.json --fps 24 --at 36 -o preview.png
```

Tagged video uses these stream fields from `ffprobe`.

| Field | Accepted HDR values |
| --- | --- |
| `color_transfer` | `smpte2084` (PQ) or `arib-std-b67` (HLG) |
| `color_primaries` | `bt2020`, `smpte432` (Display P3) or `bt709` |
| `color_space` | `bt2020nc` or `bt709` for YUV, RGB identity for RGB formats |
| `color_range` | `tv` (limited) or `pc` (full) for YUV, full for RGB |

HDR YUV requires an FFmpeg build with `zscale`. It expands the specified
range and converts the source matrix to RGB. The decoder transports encoded
RGBA at 16 bits per channel. Rust applies the
[BT.2100 transfer functions](https://www.itu.int/rec/R-REC-BT.2100-3-202502-I/en)
and converts the linear source primaries to the renderer's linear BT.709
working space. Straight alpha from the decoder bypasses the transfer
function and is premultiplied before interpolation.

One linear working unit represents 100 cd/m² of reference display light.
PQ reaches 100 units. HLG uses a 1000 cd/m² reference display with system
gamma 1.2, giving 10 units at peak and about 2.03 at 75% signal. This
matches the [ITU HDR reference white guidance](https://www.itu.int/dms_pub/itu-r/opb/rep/R-REP-BT.2408-3-2019-PDF-E.pdf#page=7).
Values above one and negative out-of-gamut components survive compositing
and linear EXR export. Display outputs apply the project grade.

Keep color tags constant for each clip. Dolby Vision, unsupported HDR
matrices and incomplete HDR color tags are rejected. Dynamic metadata is
not applied. Untagged video is treated as SDR unless BT.2020 metadata
indicates an ambiguous transfer. For untagged HDR footage or a decoder
that cannot expose the source alpha, supply linear EXR frames.
