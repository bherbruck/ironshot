# Layered OpenPBR finishes on CPU

Ironshot supports the opaque glossy-diffuse and metallic subset of [OpenPBR Surface](https://academysoftwarefoundation.github.io/OpenPBR/). Attach a finish to a prepared CPU instance for rough diffuse reflection, brushed metal, tinted clear coat, thin-film interference or a soft layer of surface fibres. The [link study](../examples/openpbr.rs) shares one mesh between four finishes, from red velvet through coated ceramic and brushed gold to green glaze.

```sh
cargo run --release --example openpbr -- links.png 64 960
```

The arguments select PNG output, samples per pixel and width. PNG export uses the default CLI feature. The library works without default features.

![Red velvet, coated ceramic, brushed gold and green glaze](../examples/bloodshot/openpbr.png)

## Bind a finish

```rust
use ironshot::{
    Camera, Frame, Instance, Material, PathTracer, Scene, geometry,
    trace::{OpenPbr, ThinFilm},
};

fn render(frame: &mut Frame) -> Result<(), Box<dyn std::error::Error>> {
    let mut scene = Scene::default();
    let ceramic = Material {
        clearcoat: 1.0,
        coat_ior: 1.45,
        coat_roughness: 0.19,
        ..Material::srgb([18, 24, 42])
    };
    let index = scene.instances.len();
    scene.push(Instance::new(geometry::sphere(1.0, 96, 48)?, ceramic));
    scene.validate()?;

    let finish = OpenPbr {
        thin_film: ThinFilm {
            weight: 1.0,
            thickness_nm: 520.0,
            ior: 2.17,
            variation_nm: 5.0,
        },
        ..Default::default()
    };
    let tracer = PathTracer { samples: 32, bounces: 2, seed: 19 };
    let shot = tracer.prepare(&scene).with_openpbr(index, finish)?;
    frame.enable_linear();
    shot.render(&Camera::default(), frame);
    Ok(())
}
```

Use the zero-based index into `scene.instances`. The picking ID returned by `Scene::push` uses a separate numbering scheme. Binding the same index again replaces its previous finish. Bind before training a guiding cache. Use `prepare_cached` when animating a finish while reusing the geometry index.

## Parameters

All colors use linear RGB. Weights, colors and perceptual roughness values range from zero to one. Refractive indices range from 1 to 3. Both anisotropies are signed in the range −1 to 1. Negative values swap the tangent and bitangent axes.

| OpenPBR control | Ironshot input | Behavior |
| --- | --- | --- |
| Base weight and color | `OpenPbr::base_weight`, `Material::albedo` | Modulates diffuse pigment and metallic normal reflectance |
| Diffuse roughness | `OpenPbr::base_diffuse_roughness` | Zero gives Lambert. Larger values use energy-preserving Oren–Nayar diffuse |
| Metalness | `Material::metallic` | Blends coated dielectric and conductor responses |
| Specular weight, color | `OpenPbr::specular_weight`, `specular_color` | Scales the base highlight. Color tints dielectric Fresnel and the metal's edge response near 82° |
| Specular roughness, IOR, anisotropy | `Material::roughness`, `base_ior`, `anisotropy`, `tangent` | Anisotropic GGX with the world tangent projected into the shading plane |
| Coat coverage, roughness, IOR | `Material::clearcoat`, `coat_roughness`, `coat_ior` | A second GGX interface. Increasing roughness also broadens the base highlight |
| Coat tint, darkening, anisotropy | `OpenPbr::coat_color`, `coat_darkening`, `coat_anisotropy` | Normal-incidence round-trip transmission, internal-reflection darkening and a separate highlight stretch |
| Thin film | `OpenPbr::thin_film` | Weight, IOR, mean thickness and thickness variation in nanometres |
| Fuzz | `OpenPbr::fuzz_weight`, `fuzz_color`, `fuzz_roughness` | A directional microfibre lobe above the entire assembly |

Textures on the instance still drive base color, emission, roughness, metallic fraction, alpha coverage and shading normals. The added finish controls are constant per binding. Alpha masking and blended surface coverage work independently of refraction.

## Sampling and passes

The CPU tracer uses the same kernel for direct lights, continuation, path guiding, the last studio bounce and refractive caustic receivers. The four proposal weights derive from directional reflected energy. Two visible-normal samplers handle the base and coat, a transformed cosine samples fuzz, and a cosine distribution samples diffuse reflection. A lazily populated table integrates the GGX directional response over roughness, viewing angle, anisotropy and tangent orientation. The film model evaluates the two polarization states at 610, 550 and 460 nm, with reduced interference for a rough or variable film.

For a custom integrator, call `finish.bsdf(&material, normal, view)?` with unit world-space vectors pointing away from the surface. `evaluate(light)` returns cosine-weighted diffuse and glossy contributions and a combined PDF per steradian. `sample(u)` takes three independent uniform values in [0, 1). Use its weight as supplied. A rejected below-horizon microfacet contributes zero. Retrying until acceptance biases the estimate.

As in [Bloodshot's CPU evaluator](https://github.com/anomalyco/bloodshot/blob/b3410cf13dd76f8be7ca1764714662fd9fe2e0d2/src/linux/trace/bsdf.c), fuzz contributes to the diffuse passes. Base specular, film and clear coat contribute to glossy passes. Direct and indirect passes add to beauty before grading. Source groups retain the lights that generated each term. The [numerical tests](../tests/openpbr.rs) check angular quadrature, white-furnace energy, thin-film limits, F82 tint, tinted coat absorption, direct and caustic passes and multiple importance sampling.

## Scope and fallback

- This is a Rust binding for selected OpenPBR controls. It does not parse MaterialX or provide full OpenPBR conformance. Specular and coat energy compensation use directional approximations. The thin-film model is an RGB approximation on a real-index dielectric coat and requires positive `clearcoat`. Varying `variation_nm` is an Ironshot extension.
- The binding rejects nonzero transmission or subsurface weight. Keep the ordinary material on glass, participating solids or subsurface objects. Explicit strand fibre bindings take priority over surface finishes.
- Unbound instances retain their existing material shader. Calling `with_openpbr` with default values deliberately enables the layered model. Bind the same parameters on the [GPU tracer](gpu-openpbr.md) with `set_openpbr`. Rasterization and browser scene imports still use the base material. No extra finish parameters are serialized by the scene importer or CLI.
- The [LTC microfibre fit](https://github.com/tizian/ltc-sheen) by Zeltner, Burley and Chiang is distributed under Apache 2.0. See [the data attribution and license](../src/trace/openpbr/LTC-LICENSE.txt).
