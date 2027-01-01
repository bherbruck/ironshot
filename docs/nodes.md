# Animated material graphs

The [woven textile example](../examples/animated_shader.rs) uses a signed displacement field for the cloth, a twill pattern for the surface and an animated mask for copper embroidery. It runs on the CPU with the default features.

```sh
cargo run --release --example animated_shader -- silk.png
cargo run --release --example animated_shader -- silk.gif
```

The GIF is a silent 48-frame loop at 20 fps. The still uses the same graph at one third of the loop.

## Build once, sample any frame

```rust
use ironshot::glam::{Vec2, Vec3};
use ironshot::nodes::{BakeOptions, Color, Inputs, MaterialGraph, Scalar, Uv};
use std::time::Duration;

let period = Duration::from_millis(2400);
let phase = Scalar::phase(period);
let moving = Uv::mesh() + Uv::combine(phase, 0.);
let mask = moving.noise([8, 5], 4, 73).smoothstep(0.31, 0.65);
let dye = Color::parameter("dye", Vec3::new(0.01, 0.3, 0.4));
let color = dye.lerp(Vec3::new(0.85, 0.4, 0.03), &mask);
let graph = MaterialGraph {
    base_color: Some(color.into()),
    roughness: Some(mask.remap([0., 1.], [0.67, 0.23]).into()),
    ..Default::default()
};
let compiled = graph.compile()?;
let mut inputs = Inputs::at(Duration::from_millis(800));
inputs.set_color("dye", Vec3::new(0.01, 0.06, 0.26));
let frame = compiled.bind(&inputs)?;
let maps = frame.bake(BakeOptions::default())?;
```

Use `Instance::new(mesh, graph.neutral_factors()).with_textures(maps)` with a UV-mapped mesh. On later frames replace only `instance.textures` with `Some(new_maps.into())` to preserve the instance's picking ID. The renderer receives ordinary texture maps. Baking is an explicit CPU step.

Compile once per graph topology. Each shared socket has one instruction. Binding a frame samples animation channels and computes expressions independent of UV once. Parallel rows reuse scratch storage for the remaining instructions. The compiled graph borrows the graph definition. A bound frame holds a snapshot of the input values, so later edits to `Inputs` do not affect it.

### Connections

| Socket | Sources and operations |
| --- | --- |
| `Scalar` | Constants, seconds, loop phase, keyframes, named inputs, ramps, masks, sine, cosine, power, safe division, clamps and remapping |
| `Uv` | Mesh UVs or two scalars, component scaling, rotation, polar angle, distance and spatial distortion |
| `Color` | Linear RGB, keyframes, named inputs, image textures, RGB assembly, channel extraction, luminance, screen and interpolation |

Add, subtract and multiply sockets of the same type. Use `.scale(scalar)` for uniform scaling and `.lerp(other, mask)` to blend. A mask is clamped to the unit interval. Convert a socket with `.into()` when connecting it to a material output. Existing `Signal` handles work through `.scalar()` and `.color()`. Scalar inputs read red.

Pattern nodes take explicit coordinates, enabling reusable subgraphs. Rotate about the tile center with `(Uv::mesh() - Vec2::splat(0.5)).rotate(angle) + Vec2::splat(0.5)`. Angles are radians. Wave and ring phases use turns. Noise and Voronoi wrap in both axes, including negative UVs. Use `.image(map)` for sRGB and `.data(map)` for unencoded channels.

### Animation and overrides

- `Scalar::seconds()` returns absolute seconds. `Scalar::phase(period)` reduces the timestamp modulo the period in integer nanoseconds before converting to a fraction. A zero period fails validation.
- `Scalar::driven(channel)` and `Color::driven(channel)` use the animation system's easing and clamp before the first and after the last key.
- `Scalar::parameter` and `Color::parameter` provide named fallback values. Overrides are supplied through `Inputs::set_scalar` and `Inputs::set_color`. A mismatched override type or nonfinite driver fails at binding.
- `compiled.at(time)` binds a time with default parameters. The original `graph.bake(width, height)` samples time zero.

### Woven surfaces

`Uv::mesh().weave([96, 60], Weave::Twill, 0.91)` returns a shared height field, warp exposure and cavity occlusion. Connect height to `Bump`, blend two yarn colors with `warp`, then multiply by `occlusion`. Warp yarns run along V. Width is the occupied fraction of a thread cell in `(0, 1]`. For seamless repetition use counts divisible by 2 for plain, 4 for basket and twill, or 5 for satin.

### Preserve floating-point values

```rust
use ironshot::nodes::{Output, Uv};

let field = frame.bake_linear(Output::BaseColor, BakeOptions::default())?;
let sample = field.sample(Vec2::splat(0.5));
let reused = Uv::mesh().float_image(field);
```

`Shader::sample_linear` inspects one unencoded output. `bake_linear` integrates a selected output into row-major RGB32F texels and preserves negative and HDR values. Scalar outputs are replicated across RGB. `Output::Height` reads the bump source before differentiation. Float textures support bilinear sampling and repeat, mirror or clamp boundaries. Use them for CPU displacement, intermediate caches or custom export.

`Shader::bake` clamps material outputs to the unit interval and packs RGBA8 textures for the renderer. Color and emission use sRGB encoding. Roughness and metallic occupy green and blue in a shared map. Set the material's emission factor for intensities above one. Sampling uses one to four subpixels on each axis, so a grid of two evaluates four samples per texel.
