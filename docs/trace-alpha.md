# Alpha coverage in the CPU path tracer

Use `AlphaMode::Mask` for cutouts such as perforated sheet and foliage. Use
`AlphaMode::Blend` for partial coverage such as a fading component. Both use
the material opacity multiplied by the base color texture's **linear alpha**.
Missing textures or UVs contribute a factor of one. The sampler applies the
same UV transform, wrapping and filtering used for the base color.

| Material mode | Coverage at the hit |
| --- | --- |
| `Opaque` (default) | Always 1, even when opacity or texture alpha is zero |
| `Mask { cutoff }` | 1 when the product reaches the cutoff, otherwise 0 |
| `Blend` | The product clamped to 0 through 1 |

Coverage describes how much of a surface is present. For a glass solid,
keep opaque coverage and set `Material::transmission` and the refractive
index. A blended closed mesh applies coverage separately at each crossing.
For example, two layers with opacity 0.5 cover 75% of the background.

## Transparent output

```rust
use ironshot::{AlphaMode, Camera, Frame, Instance, Material, Mesh, PathTracer, Scene};

fn render(mesh: Mesh, camera: &Camera, frame: &mut Frame) {
    let mut scene = Scene::default();
    scene.push(Instance::new(mesh, Material {
        alpha_mode: AlphaMode::Blend,
        opacity: 0.35,
        ..Default::default()
    }));
    let prepared = PathTracer::default()
        .prepare(&scene)
        .with_transparent_background();
    frame.enable_linear();
    prepared.render(camera, frame);
}
```

The default film composites against `scene.lighting.background` in linear
light. Use `with_transparent_background()` or the CLI's `--transparent`
with CPU tracing to omit that backdrop. Reflections, transmission and
environment illumination are unchanged. The tracer accumulates light
weighted by coverage over all samples, divides once per pixel, then tone
maps. The frame contains straight RGB and an 8-bit alpha channel. The
optional linear RGB plane and `render_lighting` layers are also straight.
Multiply by alpha once when compositing in linear light. A pixel whose
center misses the object can still have partial coverage at an edge.

## Sampling and passes

- A camera ray accumulates foreground coverage analytically. Each layer
  contributes its coverage times the uncovered fraction left by nearer
  layers. One foreground hit is chosen in proportion to its contribution
  for shading. More samples reduce color noise between overlapping layers.
- Reflected, refracted, volume and caustic rays sample a layer or a miss.
  Skipping a hole preserves the ray's distance, medium and bounce budget.
  Shadow rays multiply the transmittances of all intervening layers.
  Explicit mesh light and photon samples include emitter coverage once.
- Depth, part and face IDs and geometry passes use the nearest positive
  coverage on the pinhole center ray. Equal-distance instances follow
  scene order. Coincident faces within one instance count once, so a
  triangle seam cannot double the opacity.
- Cryptomatte accumulates each part's visible fraction over spatial, lens
  and shutter samples, retaining the six largest totals per pixel.
  Background coverage stays unassigned. For a 25% card in front of a 50%
  card the two weights are 0.25 and 0.375, even with one spatial sample.
- Opaque scenes keep their existing traversal and sample dimensions.
  Partially covered rays can require extra BVH traversals for deeper layers.
  There is no fixed limit on the number of transparent intersections.

Run `cargo test --no-default-features --test alpha_trace` for the CPU
coverage and compositing regression suite.
