# Iridescence in the GPU path tracer

The GPU path tracer reads glTF `KHR_materials_iridescence` automatically.
The same material works with the compute BVH on WebGPU, native ray queries,
and CPU tracing. To add a film directly to a material in Rust, use
`Material::iridescence`.

```rust
use ironshot::{Material, shading::Iridescence};

let coated_glass = Material {
    roughness: 0.08,
    iridescence: Some(Iridescence {
        factor: 0.9,
        ior: 1.8,
        minimum_nm: 100.,
        maximum_nm: 320.,
    }),
    ..Material::glass()
};
```

A uniform film uses `maximum_nm`. To vary it across a part, add
`TextureSet::with_iridescence_textures(Some(strength), Some(thickness))`.
The first map multiplies the factor by linear red. The second interpolates
from `minimum_nm` to `maximum_nm` using linear green. Either map can be
omitted. They can share an image with independent UV transforms, filters
and wrap modes. Reversed endpoints are valid.

Film thickness controls interference at the surface. Volume thickness
controls absorption along the path through glass. Both maps can be present.
Set the transmission map before attaching either kind of thickness map.

## Transport and passes

At each surface hit the shader samples the film once and uses that result for
both direct lighting and continuation. The CPU and GPU evaluate the two Airy
polarizations at 610, 550 and 460 nm with a finite bandwidth approximation.
Metal substrates use an effective index per channel inferred from base color.
The film changes the base reflection and the light available for diffuse
scattering underneath. Clearcoat remains a separate outer lobe.

For glass, the mean RGB reflectance sets the probability of reflection.
Each sampled path carries the corresponding RGB energy divided by its
probability. An unobstructed primary reflection can be evaluated alongside
transmission. The reverse interface uses the reciprocal angle and total
internal reflection keeps full energy. The resulting colors flow into
the same diffuse, glossy and transmission passes and source groups as the
rest of the scene.

This is an RGB approximation. The separate Abbe setting controls wavelength
dependent refraction. A fibre or [OpenPBR](gpu-openpbr.md) override replaces
the ordinary material scattering on that instance. OpenPBR has its own
coat film. Scenes without active films omit film evaluation from the
integrator and require no additional GPU bindings.

## Coated coupling

Open the [six-second assembly](https://bherbruck.github.io/ironshot/#coated) in the browser or use the [GLB](../examples/coated.glb) locally. Its hubs have 320 and 435 nm films and the washers have a 215 nm film. The film index is 2.25. The material values demonstrate an optical effect and do not specify a manufactured coating.

Render frame 26 of 144 on the CPU. Repeat with `--gpu` for the compute shader or `--gpu --ray-query` on supported native hardware. The [comparison](https://bherbruck.github.io/ironshot/compare/#coated) uses 96 samples per pixel and five bounces. These frames compare Ironshot backends using the same approximation. They cannot establish spectral accuracy.

```sh
ironshot examples/coated.glb --clip 0 --gltf-camera 0 --frames 144 --at 26 --width 960 --height 540 --trace 96 --denoise --studio strip --bounces 5 -o frame.png
```

The movie uses a lower sample budget and temporal filtering. To rebuild the movie and the [graphic layers](bloodshot.md), copy `coating.json` to the output directory or change its hub source. FFmpeg and ffprobe must be on PATH.

```sh
ironshot examples/coated.glb --clip 0 --gltf-camera 0 --frames 144 --fps 24 --width 960 --height 540 --gpu --trace 12 --bounces 4 --studio strip --ray-query --temporal -o coated.mp4
ironshot project render coating.json -o coating.mp4
```

To recreate the model from the original [STEP assembly](compare/coupling.md), install the [STEP worker](step.md) and run `cargo run --release --all-features --example coupling -- coupling.step coated.glb --iridescent`.

## Verification

The native test suite compares directional lighting against the CPU BRDF,
checks independent texture transforms and volume attenuation, verifies
reflection and transmission pass colors, and measures the two-interface
slab response and total internal reflection.

```sh
cargo test --release --features gpu --test gpu_iridescence -- --ignored --test-threads=1
```
