# Making a short film

Run the [three-shot demo](../examples/showreel.json) from the repository root. A directory output writes numbered PNGs. An MP4 or MOV requires FFmpeg on PATH. A PNG or EXR renders a single frame.

```sh
ironshot --project examples/showreel.json --at 34 -o dissolve.png
ironshot --project examples/showreel.json --width 640 --height 360 -o proof.gif
ironshot --project examples/showreel.json --gpu --trace 96 --bounces 6 --denoise --vignette 0.23 --width 1280 --height 720 -o film.mp4
```

Omit `--gpu` for CPU tracing. Add `--cycles` to use the [Blender bridge](cycles.md). The [browser viewer](browser.md) can open, edit and export up to 32 picture tracks, including [generated layers](browser-graphics.md). See [browser interchange](browser.md) for supported audio and tracking fields.

## Try the fan assembly

Generate the animated GLB next to [airflow.json](../examples/airflow.json). Open both files together in the browser or render the same five seconds locally. Use 3:2 for the authored framing.

```sh
cargo run --release --example cutouts -- examples/cutouts.glb
ironshot --project examples/airflow.json --width 960 --height 640 --scale 2 -o airflow.mp4
```

The camera moves across the layers while the rotor pauses. The incoming shot owns the `transition`. Overlap the clips for `wipe`, `black` or `dissolve`. Each of N overlap frames takes an interior step from 1/(N+1) through N/(N+1). An omitted transition keeps the original native dissolve timing. Use `cut` for adjacent clips.

- Set top-level `fps` from 1 to 240. An explicit `--fps` overrides the file. See [browser export limits](browser.md#exchange-films-with-the-native-cli) for movie formats.
- Select `demo` as `bearing` or `planetary`, or supply an `input`. Use `ground` for the floor and `turntable` to orbit a static model. Native glTF shots accept a zero-based `gltf_variant` for a named material set.
- A nonempty `camera_keys` replaces the orbit, pitch and zoom pairs. Give each key an increasing local output `frame`, starting at zero or later. The camera holds outside the keyed interval. Motion keys still control the source. For a keyed world-axis orbit use `camera_space` set to `world`. The default is `image`, relative to the shot.
- Every camera key describes a complete view. Angles (`orbit`, `pitch`, `roll`) are degrees. Pan (`pan_x`, `pan_y`) uses fractions of frame width and height, positive right and up. `zoom` defaults to 1. `aperture` is lens diameter divided by target distance and `focus` multiplies that distance. Trace for depth of field. Numeric values interpolate linearly. `ortho` steps on the key.

To compare three finishes on the same assembly, open [finishes.json](../examples/finishes.json) with the latest generated fan GLB at 16:9. The first track moves the Arctic assembly left. A second transparent track fades in an Ember assembly alongside it. A wipe then reveals Orchid. Retain the selectable finishes and the animated camera rig during a rigid rebake with `ironshot cutouts.glb --clip 0 --bake-motion --keep-variants --frames 48 --fps 24 -o baked.glb`. See [variant import limits](import.md).

## Replace the shots

Save the following as `edit.json` next to your models. The second shot starts eight frames before the first ends. The upper track introduces a transparent overlay for one second at 24 fps.

```json
{
  "tracks": [
    [
      {"start": 0, "end": 48, "input": "assembly.glb", "clip": 0, "zoom": [1, 1.4]},
      {"start": 40, "end": 96, "input": "housing.stl", "z_up": true,
       "orbit": [-15, 90], "material": "aluminum", "keys": [[0, 0], [28, 0.7], [56, 1]]}
    ],
    [
      {"start": 64, "end": 88, "input": "insert.obj", "transparent": true,
       "opacity": 0.6, "fade_in": 6, "fade_out": 6}
    ]
  ]
}
```

- Frames run from `start` inclusive to `end` exclusive. The last end determines the runtime. Use `--fps` for the frame rate and `--at` to start partway through. Use `--limit 12` to render only the next 12 frames with original numbering, motion timing, grain and audio alignment. Omit `--frames`. Within a track, use adjacent clips for cuts or overlap two clips for a linear dissolve. Nested and triple overlaps require another track.
- Paths resolve relative to the JSON. Omit `input` to use the bearing. `clip` selects a zero-based glTF animation on a Y-up source. Other imported geometry stays fixed while the camera moves.
- `orbit` and `pitch` are pairs of angles in degrees. `zoom` is a pair of positive multipliers. Each interpolates from the first value toward the second over the shot. Optional `keys` remap both the camera and the source animation. Give pairs of local frame and normalized phase from 0 to 1. Cover the full clip length in increasing frame order. Repeat a phase to freeze or decrease it to reverse.
- Studio options are `strip`, `softbox` and `catalog`. GPU studio lighting requires tracing. Finishes are `steel`, `aluminum`, `copper`, `anodized`, `glass`, `rubber` and `plastic`. Overrides replace imported maps.
- Tracks composite from back to front in linear light. Set `transparent` to remove a layer's background. The first shot supplies the final display transform. Spatial denoising runs per source. Temporal accumulation and shadow catching are single-shot options. All sources load at startup.

## Relight an EXR

[Open the light mixer](https://bherbruck.github.io/ironshot/compare/relight/) or package any Ironshot EXR containing [light groups](light-groups.md). The HTML contains the light planes and runs offline. Change the intensities and swatches, solo or mute groups and export a PNG. **Save film JSON** captures the visible mix, including solo, mute and the selected grade. Save it beside the original EXR and render with the original dimensions.

```sh
ironshot --studio strip --at 19 --width 960 --height 540 --trace 192 --bounces 6 --multilayer --lighting-passes --light-group Key=area:0 --light-group Rim=area:1 --light-group Top=area:2 --light-group World=environment -o bearing.exr
ironshot relight bearing.exr -o relight.html
ironshot --project bearing-mix.json --width 960 --height 540 -o final.png
```

To [pick a finish on a GPU render](https://bherbruck.github.io/ironshot/compare/assembly/), choose **Material** and click the image. For your own render use the [light group commands](light-groups.md#gpu-capture-and-offline-viewer) and include `--mattes` when packaging it. The [selection](passes.md#select-a-part-or-finish) travels with the exported film JSON. The matte applies after lamp mixing and before plate transforms.

For motion, animate the `relight` gains on a still or numbered EXR sequence. Each group takes a nonnegative scalar, an RGB multiplier or a list of increasing local output frames with RGB multipliers. Values interpolate linearly and hold outside the keyed interval. This animation keeps moving when the plate freezes or reverses.

```json
{"fps":24,"tone_map":"agx","tracks":[[{
  "plate":"bearing.exr","start":0,"end":72,
  "relight":{"Top":0.6,"World":[0.8,0.9,1],"Key":[[0,[1,1,1]],[36,[3,0.6,0.2]],[71,[1,1,1]]]}
}]]}
```

Omitted groups keep their original gains. The CLI adds each difference to the premultiplied Combined pass and preserves its coverage. Use a complete EXR, omit `exr_pass`, and keep gains in 0–1024. The cache allows up to 1 GiB of decoded planes per plate. The HTML uses half-float group colors and 8-bit coverage. It accepts up to 24 million pixels across the beauty and group planes together and needs a browser with DecompressionStream. It previews intensity and tint changes. Moving or resizing a lamp requires another render.

## Track a subject

For unknown landmarks, use the Rust [multi-view reconstruction workflow](reconstruction.md) first.

Add a `pins` field to a clip. The following single pin pans the camera to move the model origin from left to right while the shot plays.

```json
{"tracks":[[{"start":0,"end":48,"zoom":[0.7,0.7],
  "pins":[{"point":[0,0,0],"uv":[[0.35,0.5],[0.65,0.5]]}]}]]}
```

For a perspective pose solve, supply at least four well-spaced, non-collinear landmarks in world coordinates. Each pair of UVs gives the start and end film positions, measured from the top left. The clip's time remapping applies to the observations. The solver starts at the animated camera pose, keeps the lens fixed and needs at least four points to agree within three pixels. Interpolating widely separated measurements can be inconsistent. Prefer short shots and nearby starting poses.

In Rust, `tracking::track` follows a small textured patch between two frames using normalized correlation and a reverse check. Pass successful matches with known world positions to `tracking::solve` and inspect the inlier count and RMS residual. Marker tracking assumes mostly translational motion within the search window. The JSON renderer expects measured coordinates.

## Add a title and supplied audio

```sh
ironshot --project edit.json --title "Drive assembly" --font ./regular.ttf --audio ./voice.wav --audio ./room.wav --lufs -16 -o film.mov
```

The title spans the edit. The [titles example](../examples/titles.rs) demonstrates timed vector layers, masks and type with your own local font. The graphics feature uses OpenType shaping with script detection, bidirectional runs, ligatures and kerning. Use `Text::layout` for explicit language, fallback fonts, tracking and alignment. Supply fonts that cover the scripts in the caption. Layout is horizontal with explicit line breaks.

Each local audio file starts at frame zero. FFmpeg mixes the first audio streams with normalized weights, resamples to 48 kHz stereo and pads or trims to the picture. Seeking also skips the corresponding audio. This uses a temporary PCM file. With `--lufs`, the [mastering module](../src/master.rs) reads the mix into memory, measures gated loudness and limits peaks to −1 dBTP before encoding. Very short or fully gated material gets only peak protection. MP4 uses AAC, which can introduce new peaks. MOV uses 24-bit PCM. Omit audio options for silent output.

## Refractive caustics

```sh
ironshot examples/lens.glb --clip 0 --gltf-camera 0 --frames 144 --at 0 --gpu --trace 32 --bounces 8 --caustics 65536 --denoise -o lens.png
```

The CPU and GPU tracers launch photons from directional, point, spot, [panel](area-lights.md) and mesh lights and gather refracted light on opaque surfaces with a diffuse component. Use `--caustic-radius` in model units to override automatic sizing. A small radius sharpens the pattern and needs more photons. See [caustics](caustics.md) for per-shot overrides, light groups and browser settings.

## Simulation and graphics examples

```sh
cargo run --release --example hair -- brush.gif
cargo run --release --example subsurface -- resin.ppm 64
cargo run --release --example plume -- plume.png 1.65
cargo run --release --example fracture -- fracture.ppm
cargo run --release --example titles -- ./bold.ttf title.png 35
```

The [smoke solver](../src/smoke.rs) advects smoke and heat on a pressure-projected grid and composites against scene depth. Static signed distance fields block flow and cast shadows. The example puts a metal probe in a rising flame. The one-step fuel and oxidizer model is for visual effects. Thin obstacles may fall between cells. [Moving solid boundaries](smoke.md) support rigid motion and attached flame sources. Mesh collisions remain unsupported. [Voronoi fracture](../src/fracture.rs) cuts convex solids, caps the new faces and retains exterior face labels. It produces flat shading without UVs. The example registers each shard’s actual convex hull and inertia tensor. Use [continuous detection](rigid.md) for fast pieces and thin surfaces. The [brush example](../examples/hair.rs) simulates flexible fibres with moving roots and friction. It omits twist and contact between fibres. The [resin example](../examples/subsurface.rs) compares multi-scatter CPU subsurface renders. These Rust APIs are separate from the JSON shot format.

## Place audio on the timeline

A top-level `sound` array holds tracks of local audio clips. Video files can supply their first audio stream. Paths resolve relative to the JSON. The picture timeline sets the duration. Frames are zero-based and the end is exclusive.

```json
{
  "tracks": [[{"start": 0, "end": 96}]],
  "sound": [
    [
      {"input": "room.wav", "start": 0, "end": 60, "gain_db": -8, "fade_in": 6},
      {"input": "detail.wav", "start": 48, "end": 96, "fade_out": 8}
    ],
    [
      {"input": "voice.wav", "start": 12, "end": 84, "offset": 0.5}
    ]
  ]
}
```

```sh
ironshot --project edit.json --fps 24 -o premix.wav
ironshot --project edit.json --fps 24 --lufs -16 -o final.mov
ironshot --project edit.json --at 24 --limit 12 -o excerpt.wav
```

Clips on one track crossfade during overlap. Separate tracks sum at their authored gains. The optional `keys` array contains pairs of local output frame and source seconds relative to the offset. Cover both ends of the clip, for example `[[0, 1], [24, 0]]` to reverse one second over 24 frames. The mixer uses linear sampling, so changing speed changes pitch. Supply the soundtrack through either `sound` or `--audio`. No automatic plate audio is added.

FFmpeg decodes each distinct local sound source once per render at 48 kHz stereo. The decoded source budget is 512 MiB. Split long source recordings before using them. WAV and MOV output use 24-bit PCM. Unmastered sections use absolute sample boundaries so adjacent extracts join without repeating a sample. Loudness normalization measures the selected range. Apply it once to the full mix to preserve gain across cuts.

## Plates and tracked overlays

Use [image sequences and video plates](plates.md) alongside 3D. For example, write `ironshot --transparent --exr-sequence --frames 48 -o layers` and use `"plate": "layers/f######.exr"` on another track. The [corner pin example](../examples/corner_pin.rs) follows a textured plane and maps an overlay onto it. It estimates a projective transform from local correspondences, rejects outliers and reports the reprojection residual. Plain backgrounds, repeated patterns, large rotations and large changes in scale can lose the track. Occlusion masks are manual.
