# Emissive meshes on the GPU

An instance with positive `Material::emission` lights other surfaces in the native and browser GPU path tracers. Emission is linear RGB and visible from both sides. The triangles also appear in reflections and block other lights. Hide the instance to remove it from the shot and from the light distribution.

```rust
use ironshot::{Instance, Material, Mesh, Scene, glam::vec3};

fn add_panel(scene: &mut Scene) -> Result<(), Box<dyn std::error::Error>> {
    let panel = Mesh::new(
        vec![vec3(-1., 2., 0.), vec3(1., 2., 0.), vec3(0., 2., 1.)],
        vec![[0, 1, 2]],
    )?;
    scene.push(Instance::new(panel, Material {
        emission: vec3(12., 7., 3.),
        ..Material::default()
    }));
    Ok(())
}
```

For a patterned source, assign UV coordinates and an emission map. The shader decodes sRGB texels and multiplies the result by the material's emission. A black multiplier turns off the source.

## Sampling

Each shaded surface samples one point from the combined mesh lights. The probability favors world-space area and luminance. For mapped triangles, the renderer estimates brightness on up to 32 × 32 equal-area cells per triangle. A dark cell center retains a small chance of being sampled. The shader always evaluates the texture at the actual sample position.

The same table gives the probability of hitting a lamp by following a scattered ray. Multiple importance sampling balances those two estimates. It weights only the emitted term, so a glowing object can still reflect light from another source. Camera hits and rays without a competing direct sample retain the full emission. A zero-bounce frame still includes direct visibility and shadows.

The distribution is rebuilt with the world-space acceleration structure. Moving the camera alone reuses it. Each cell uses eight bytes in an integer texture so the compute stage stays within WebGPU's eight portable storage buffer bindings. Large meshes automatically use fewer cells per triangle. The table supports up to 8,388,608 cells, subject to device limits.

Inside homogeneous scattering glass, each volume event also samples the mesh distribution. The shader combines phase-function and lamp samples with multiple importance sampling and attenuates the shadow ray through the medium. A test places a small off-axis lamp inside a slab. At 128 samples per pixel, the mean linear signal must agree with the single-scattering integral within 2% for both isotropic and forward scattering.

## Check convergence

The [GPU image test](../src/gpu/trace/tests/emitters.rs) uses a steel sphere, a matte ground plane and two colored triangular sources. It compares an eight-sample render with mesh sampling against an eight-sample render that follows scattered rays alone. Both are compared with the same 256-sample reference, without denoising.

On an RTX 4090 running Vulkan, the mean absolute error over all 320 × 180 RGB pixels fell from 17.97 to 5.55 on an 8-bit scale. This measures convergence for one scene. A separate test compares the brightness of a diffuse receiver under a large square lamp with its analytic value.

Run the GPU checks with the following command.

```sh
cargo test --release --locked --lib --no-default-features --features gpu gpu::trace::tests::emitters -- --ignored --nocapture --test-threads 1
```
