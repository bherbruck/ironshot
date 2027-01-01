# OpenPBR on the GPU

Render [four linked swatches](../examples/openpbr.rs) with the GPU path
tracer. The numbers select samples per pixel and image width.

```sh
cargo run --release --features gpu --example openpbr -- links.png 32 800 gpu
```

Use `ray-query` as the last argument to request experimental hardware
triangle traversal, or `cpu` for the [CPU implementation](openpbr.md).
The GPU example reports whether it used hardware queries or compute
traversal. Both run the same WGSL material evaluator.

## Assign a finish

Supply the zero-based position of a mesh in `scene.instances`. The
picking ID returned by `Scene::push` is a separate identifier. This
native example adds an interference film to a coated base material.

```rust
use ironshot::{
    Camera, Frame, Renderer, Scene,
    gpu::trace::GpuPathTracer,
    trace::{OpenPbr, ThinFilm},
};

fn render(scene: &Scene, index: usize, camera: &Camera, frame: &mut Frame)
    -> Result<(), Box<dyn std::error::Error>>
{
    let finish = OpenPbr {
        base_diffuse_roughness: 0.45,
        coat_anisotropy: -0.3,
        thin_film: ThinFilm {
            weight: 0.8,
            thickness_nm: 520.,
            variation_nm: 5.,
            ior: 2.17,
        },
        ..Default::default()
    };
    let mut tracer = GpuPathTracer::headless(32, 2)?;
    tracer.set_openpbr(scene, index, finish)?;
    tracer.render_frame(scene, camera, frame)?;
    Ok(())
}
```

Set `Material::clearcoat` to a positive weight for a film. The opaque
model requires zero glass transmission and zero subsurface weight.
`set_openpbr` validates the material and finish before replacing a
binding. A [fibre binding](gpu-fiber.md) takes priority at the same
instance. Clearing fibres reveals the retained OpenPBR finish.

Keep the tracer across animation frames. Changing a finish restarts
progressive sampling. Reapplying an identical finish preserves it.
Call `clear_openpbr()` before switching to a different instance order.
A host supplying a WebGPU device and queue can bind the same finishes
before `encode`. Raster previews continue to use the base material.

## Lighting and material inputs

The evaluator uses energy-preserving Oren–Nayar diffuse, anisotropic
GGX, metallic F82 tint, dielectric coat absorption, thin-film interference
and LTC fuzz. The underlying material still controls base color, metalness,
roughness, tangent, coat coverage and refractive indices. Base color,
metallic-roughness, tangent-space normal and emission textures are sampled
at the hit. Cutout and blend coverage remain active. The extra finish
parameters are constant per instance.

The sampler selects a lobe from the estimated directional energies.
A complete mixture density weights the selected direction and competes
with HDR, rectangular and mesh light samples. The result already includes
the projected cosine. Every source contributes through the same estimator
in ordinary renders and [lighting capture](lighting-passes.md).

Fuzz contributes to diffuse passes. Specular base reflection, coating
and film contribute to glossy passes. A continuation carries the first
interaction's RGB split through later bounces. [Light groups](light-groups.md)
retain the original source. Material emission remains separate.

## Cost and numerical checks

The shader uses the existing texture atlas. Fixed roughness needs one
32-entry row per heading. A metallic-roughness texture retains 32 rows.
The shader interpolates view angle, roughness and up to five headings.
Anisotropic textured bases need 80 KiB per distinct stretch magnitude.
Shared tables are uploaded once per scene. Clear coat uses its projected
angular curve. Fuzz adds a shared 16 KiB [LTC fit](../src/trace/openpbr/LTC-LICENSE.txt).

The first layered render prepares CPU quadrature tables and a specialized
GPU pipeline. Unbound scenes skip both. The ordinary GPU glossy filter
does not broaden the OpenPBR lobes. Narrow highlights may require more
samples. CPU and GPU paths can draw different directions at finite sample
counts.

Run the [GPU comparisons](../tests/gpu_openpbr.rs) on a native adapter.

```sh
cargo test --release --features gpu --test gpu_openpbr -- --ignored --test-threads=1
```

The checks compare direct radiance against the CPU kernel, test the
F82 reference angle, integrate HDR and finite light responses numerically,
and reconstruct indirect lighting by interaction and source.

## Matched renders

Compare [GPU compute](https://bherbruck.github.io/ironshot/compare/#rings/gpu)
and [hardware ray queries](https://bherbruck.github.io/ironshot/compare/#rings/query)
against the Rust CPU path tracer. The three images use the same camera,
four materials, 960 × 540 resolution, 128 samples per pixel, two bounces
and the example’s denoising and bloom. The GPU ran on an RTX 4090 with Vulkan.

| Traversal | Mean absolute RGB error out of 255 | RMS error | Block SSIM |
| --- | ---: | ---: | ---: |
| Compute | 0.29723 | 0.93122 | 0.996874 |
| Hardware ray query | 0.29709 | 0.93107 | 0.996875 |

Both images have a peak channel difference of 161 at pixel (552, 256).
These measurements compare the finished PNGs for this scene. They do not
measure raw radiance or establish agreement with Cycles.

```sh
cargo run --release --features gpu --example openpbr -- cpu.png 128 960 cpu
cargo run --release --features gpu --example openpbr -- gpu.png 128 960 gpu
cargo run --release --features gpu --example openpbr -- query.png 128 960 ray-query
ironshot measure gpu.png cpu.png
ironshot measure query.png cpu.png
```
