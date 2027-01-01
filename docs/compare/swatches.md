# Measuring reflection with 144 swatches

[Download the linear RGB measurements](swatches.csv) · [Generate the chart](swatches.py) · [See the projection lens](lens.md)

The chart isolates direct illumination on flat surfaces. Twelve columns span perceptual roughness from 0 to 1. Four indices of refraction (1, 1.3, 1.5 and 2) repeat at each metallic fraction (0, 0.5 and 1). Every tile has the same linear base color (0.625, 0.25, 0.0625). A white sun at 45° supplies irradiance π. A perfectly diffuse surface with no interface reflection should reproduce its base color. The sky and background are black.

The camera faces each tile at normal incidence. Each measurement averages 100 pixels at the center of a tile. We compared these averages against Blender 4.2 Cycles on CPU using scene-linear RGB before applying any view transform. Every tile and color channel has equal weight. The last column covers just the 48 metal tiles.

| Renderer | Mean absolute error | Largest absolute error | Metal mean absolute error |
| --- | ---: | ---: | ---: |
| [Earlier CPU build](https://github.com/bherbruck/ironshot/releases/tag/lens-preview) | 0.00742454 | 0.17537391 | 0.01298709 |
| Rust CPU | 0.00095233 | 0.05005068 | 0.00001216 |
| Vulkan GPU compute | 0.00100787 | 0.05007917 | 0.00003175 |

The largest remaining error is red on the fully rough dielectric with IOR 2. Material mixing, rough dielectric layers and grazing views need further study. The chart measures a single incident direction. Its errors cannot predict the quality of a whole animation.

## What changed

- Opaque dielectrics use unpolarized Fresnel reflectance at the microfacet interface. This matters especially for the [lens study](lens.md), where the table's IOR of 1.085 produced excessive grazing reflections with Schlick's approximation.
- The base and coat GGX lobes use height-correlated Smith masking and shadowing. Visible-normal sampling still uses one-sided masking.
- Rough conductors recover energy lost between facets. The CPU, native GPU and WebGPU use the same [directional energy table](../../src/shading/energy.rs). Run `python tools/ggx_energy.py --check` to regenerate and verify its bytes and check interpolation against higher-order integration.
- This compensation is a view-dependent approximation. It does not preserve strict reciprocity. The energy estimate for anisotropic metal uses an isotropic surface of equal slope product. The model for thin films and the separate OpenPBR evaluator have their own limitations.

## Repeat the measurement

Run from the repository root with the GPU-enabled CLI and Blender installed. Use a fresh directory for the EXRs. Generating the model requires only Python. Measuring it uses NumPy and the OpenEXR Python bindings with the `File` API.

```sh
mkdir chart
python docs/compare/swatches.py --output chart/grid.glb
swatch() {
    ironshot chart/grid.glb --gltf-camera 0 --width 240 --height 240 \
        --trace 4 --bounces 1 "$@"
}
swatch --cycles -o chart/cycles.exr
swatch -o chart/native.exr
swatch --gpu -o chart/compute.exr
python docs/compare/swatches.py --measure chart
```

The last command writes `chart/swatches.csv`. To compare an earlier build too, render the same CPU command with that executable to `chart/old.exr` before measuring.
