# Area lights and beam spread

[Light the bearing in your browser](https://bherbruck.github.io/ironshot/#focus) · [Inspect the Cycles comparison](https://bherbruck.github.io/ironshot/compare/#focus/query)

For a polished part, start with **Studio → Lighting → Focus**. The broad elliptical key reflects as a warm band on the machined faces. A narrow blue rim picks out the shoulders. A front panel fills the bore. Rotate the studio to steer reflections. Select **Panel shape** to change all three apertures. Enter the full angle under **Beam spread** to narrow the beams, or clear the field to restore each light's original angle. These controls work with the Focus, Strip, Catalog and Film softbox presets.

## Fast preview and final image

The first two commands render unoccluded previews. Each surface samples four points on every panel. The path tracer also resolves shadows, secondary reflections and bounced light. To compare previews, use the same angle and panel shape in both modes.

```sh
ironshot --studio focus --at 19 -o preview.png
ironshot --gpu --studio focus --at 19 -o gpu-preview.png
ironshot --gpu --studio focus --at 19 --trace 256 --bounces 8 --denoise -o focus.png
ironshot --studio strip --light-shape ellipse --spread 80 --trace 64 --denoise -o ovals.png
```

The GPU examples require the `gpu` feature. On a compatible native backend, add `--ray-query` for hardware traversal during tracing. The GPU preview accepts area lights. Use tracing for an HDR panorama on the native GPU.

A native JSON shot can also set these controls. The browser preserves them in viewer projects and film exports. Each field is optional. When overriding the spread, supply a positive full angle of at most 180 degrees. When overriding the shape use `ellipse` or `rectangle`. Without overrides, Focus uses 62°, 82° and 180° for the key, rim and fill.

```json
{
  "fps": 24,
  "tracks": [[
    {"start": 0, "end": 96, "studio": "focus", "spread": 82.5, "light_shape": "ellipse"}
  ]]
}
```

## Build your own panel in Rust

```rust
use ironshot::{Scene, glam::Vec3, shading::AreaLight};

let mut scene = Scene::default();
scene.lighting.lights.clear();
scene.lighting.ambient = Vec3::ZERO;
let card = AreaLight::ellipse_from_flux(
    3.0 * Vec3::Y,
    Vec3::X * 2.0,
    Vec3::Z,
    Vec3::new(18.0, 14.0, 10.0),
).with_spread(65_f32.to_radians());
assert!(card.is_valid());
scene.lighting.areas.push(card);
```

The full diameter vectors here give an ellipse 2 units wide and 1 unit deep. Their cross product points toward the emitting side, here downward. Equal perpendicular diameters give a disk. Skewed vectors are supported. Set `two_sided` to emit the same flux from each side. `AreaLight::from_flux` makes a rectangle. The constructors `new` and `ellipse` take linear RGB radiance directly. Code using a struct literal must also set `shape` and `spread`. The defaults for a standard rectangle are `AreaShape::Rectangle` and `std::f32::consts::PI`.

## How sampling works

For spread half-angle *a* and outgoing angle *t*, radiance inside the cone scales by `(tan(a) − tan(t)) / (tan(a) − a)`. Outside it is zero. At 180° the multiplier is one on the emitting hemisphere. The integral against projected solid angle remains π. Changing the beam width preserves total flux. The panel shape override also compensates for the ellipse's smaller area.

For a narrow beam, only a disk on the card plane can contribute to the receiver. When that disk is smaller than the card, Ironshot draws from it with density proportional to the angular falloff. The cumulative distribution for normalized radius *s* is `3s² − 2s³`. Points outside the actual aperture contribute zero. Elsewhere the renderer samples the whole aperture uniformly. Direct and scattered rays use the same solid-angle density for multiple importance sampling. When embedding, pair `sample_towards` with `intersect_towards` for this proposal. The original `sample` and `intersect` pair still uses uniform area.

The Cycles bridge exports Blender area lamps with the appropriate principal axes and power per side. A sheared parallelogram uses emissive geometry with angular falloff. Cards stay invisible to the camera. Blender may require more samples for a sheared, tightly focused light. Very small angles can also reach floating-point limits. A 0° parallel beam is unsupported.

[Analytic tests](../tests/area_lights.rs) check a diffuse receiver and a mirror. [Blender checks](../tests/cycles.rs) compare the bridge to integration over the aperture. See the [measured differences](compare/focus.md) for a complete assembly.
