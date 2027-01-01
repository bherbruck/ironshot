# Making a short film

Run the [three-shot demo](../examples/showreel.json) from the repository root. A directory output writes numbered PNGs. An MP4 or MOV requires FFmpeg on PATH. A PNG or EXR renders a single frame.

```sh
ironshot --project examples/showreel.json --at 34 -o dissolve.png
ironshot --project examples/showreel.json --width 640 --height 360 -o proof.gif
ironshot --project examples/showreel.json --gpu --trace 96 --bounces 6 --denoise --vignette 0.23 --width 1280 --height 720 -o film.mp4
```

Omit `--gpu` for CPU tracing. Add `--cycles` to use the [Blender bridge](cycles.md). The CLI runs this timeline locally. The [browser viewer](browser.md) plays a single model or demo and exports PNGs and GIFs.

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

- Frames run from `start` inclusive to `end` exclusive. The last end determines the runtime. Use `--fps` for the frame rate and `--at` to start partway through. Omit `--frames`. Within a track, use adjacent clips for cuts or overlap two clips for a linear dissolve. Nested and triple overlaps require another track.
- Paths resolve relative to the JSON. Omit `input` to use the bearing. `clip` selects a zero-based glTF animation on a Y-up source. Other imported geometry stays fixed while the camera moves.
- `orbit` and `pitch` are pairs of angles in degrees. `zoom` is a pair of positive multipliers. Each interpolates from the first value toward the second over the shot. Optional `keys` remap both the camera and the source animation. Give pairs of local frame and normalized phase from 0 to 1. Cover the full clip length in increasing frame order. Repeat a phase to freeze or decrease it to reverse.
- Studio options are `strip`, `softbox` and `catalog`. GPU studio lighting requires tracing. Finishes are `steel`, `aluminum`, `copper`, `anodized`, `glass`, `rubber` and `plastic`. Overrides replace imported maps.
- Tracks composite from back to front in linear light. Set `transparent` to remove a layer's background. The first shot supplies the final display transform. Spatial denoising runs per source. Temporal accumulation and shadow catching are single-shot options. All sources load at startup.

## Add a title and supplied audio

```sh
ironshot --project edit.json --title "Drive assembly" --font ./regular.ttf --audio ./voice.wav --audio ./room.wav --lufs -16 -o film.mov
```

The title spans the edit. The [titles example](../examples/titles.rs) demonstrates timed vector layers, masks and type with your own local font. Text layout supports kerning and line breaks. Complex scripts need pre-shaped outlines.

Each local audio file starts at frame zero. FFmpeg mixes the first audio streams with normalized weights, resamples to 48 kHz stereo and pads or trims to the picture. Seeking also skips the corresponding audio. This uses a temporary PCM file. With `--lufs`, the [mastering module](../src/master.rs) reads the mix into memory, measures gated loudness and limits peaks to −1 dBTP before encoding. Very short or fully gated material gets only peak protection. MP4 uses AAC, which can introduce new peaks. MOV uses 24-bit PCM. Omit audio options for silent output.

## Refractive caustics

```sh
ironshot lens.glb --material glass --ground --studio softbox --trace 128 --bounces 8 --caustics 500000 --denoise -o lens.png
```

The CPU tracer launches photons from directional lights and rectangular cards and gathers refracted light on opaque nonmetal surfaces. It chooses a search radius automatically. Use `--caustic-radius` in model units for finer control. A small radius sharpens the pattern and needs more photons. Large radii soften it.

## Simulation and graphics examples

```sh
cargo run --release --example plume -- plume.png 1.65
cargo run --release --example fracture -- fracture.ppm
cargo run --release --example titles -- ./bold.ttf title.png 35
```

The [smoke solver](../src/smoke.rs) advects smoke and heat on a pressure-projected grid and composites against scene depth. It omits chemical reactions and obstacle collisions. [Voronoi fracture](../src/fracture.rs) cuts convex solids, caps the new faces and retains exterior face labels. It produces flat shading without UVs. The example uses sphere proxies for rigid contacts, so corners can intersect. These Rust APIs are separate from the JSON shot format.
