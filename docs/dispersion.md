# Glass dispersion

Use either path tracer with a closed, consistently wound mesh. Give
the material its refractive index at 587.6 nm and an Abbe number.
Lower positive Abbe numbers produce stronger separation. Zero keeps
the original single-index behavior. The rasterizer always uses the
reference index.

```rust
use ironshot::{Material, PathTracer};

let flint = Material {
    base_ior: 1.62,
    abbe: 36.0,
    roughness: 0.0,
    ..Material::glass()
};
assert!(flint.ior_at(486.1) > flint.ior_at(656.3));

let tracer = PathTracer {
    samples: 64,
    bounces: 6,
    ..Default::default()
};
```

Allow at least one bounce for each glass interface before the light.
A solid prism needs two to see an emitter through it. A thin parallel
plate mostly shifts the image laterally because the second face cancels
the angular deflection. A wedge makes the separation easier to see.

## Reproduce the slit experiment

```sh
cargo run --release --no-default-features --example dispersion -- prism.ppm 128
```

The example views a single white slit through three identical glass
wedges. The top wedge has dispersion disabled. The middle and lower
wedges use Abbe numbers 60 and 20. The geometry, emitter color and
index at the reference wavelength stay fixed.

## GPU verification

The native and WebGPU path tracers use the same shader. Set `abbe` on
the glass material before rendering with `GpuPathTracer`. The first
scene with dispersive glass compiles a second compute pipeline, which
the tracer caches. Scenes without dispersive glass keep the RGB
pipeline and draw no wavelengths. Editing `abbe` resets accumulation.

Run the native GPU test with a supported adapter.

```sh
cargo test --release --locked --no-default-features --features gpu --lib gpu::trace::tests::dispersion -- --ignored --nocapture --test-threads 1
```

The test compares the center of each color band against a numerical
integration of Snell's law through a 30° prism. At 256 samples per
pixel on an RTX 4090 with Vulkan, the largest error was under 0.04 pixels
across three cases. The prism was surrounded by air, a different glass,
or an identical glass. In the last case the color bands coincided.

## Model and cost

The two-term Cauchy model uses wavelengths in micrometres. For the
reference index `nd` and Abbe number `Vd`, the coefficient is
`B = (nd - 1) / (Vd * (1 / 0.4861² - 1 / 0.6563²))`. The index at a
wavelength `λ` is `nd + B * (1 / λ² - 1 / 0.5876²)`. Validation limits
`B` to 0.1 square micrometres for transmitting materials.

Both path tracers sample three broad triangular sensor responses centered
at 625, 545 and 465 nm. A path that encounters dispersive glass is
traced once per band with shared random choices. A wavelength stays
fixed through all nested media. RGB source colors and attenuation remain
three-channel approximations, so this model is intended for visualization
and cannot substitute for calibrated spectral measurements.

For a projected spectrum on another object, enable
`PreparedScene::with_caustics` or `GpuPathTracer::caustics`. Each launched photon samples one
wavelength and distributes flux across overlapping bands. The photon
count stays fixed. Increase it to reduce colored noise, then reduce
the gathering radius to resolve narrower spectral features.
