# Transparency in CPU previews

Use `AlphaMode` to control how a surface covers the parts behind it. Set `Material::transmission` separately for the appearance of glass on the covered portion. The rasterizer shades each visible layer at the pixel center. For refraction through a solid, use the path tracer.

| Mode | Surface coverage |
| --- | --- |
| `AlphaMode::Opaque` (default) | Always 1, including texels with zero alpha |
| `AlphaMode::Mask { cutoff }` | 1 if opacity × base-color alpha reaches the cutoff, otherwise 0 |
| `AlphaMode::Blend` | Opacity × base-color alpha, clamped to [0, 1] |

The default opacity is 1. A missing base-color texture contributes alpha 1. A texture's alpha channel is linear and shares the RGB map's UV transform, wrap and filtering. For example, a texel with alpha 128 and material opacity 0.5 has coverage 64/255 in blend mode. In mask mode it passes a cutoff of exactly 64/255.

## Rendering a transparent overlay

```rust
use ironshot::{
    AlphaMode, Camera, Frame, Instance, Material, Projection, Rasterizer, Scene,
    geometry::cuboid, glam::Vec3,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut scene = Scene::default();
    let housing = Material {
        alpha_mode: AlphaMode::Blend,
        opacity: 0.5,
        albedo: Vec3::new(0.05, 0.45, 0.8),
        ..Default::default()
    };
    let id = scene.push(Instance::new(cuboid(Vec3::ONE)?, housing));
    scene.validate()?;

    let camera = Camera {
        eye: Vec3::Z * 3.,
        projection: Projection::Orthographic { height: 3. },
        ..Default::default()
    };
    let mut frame = Frame::new(129, 129)?;
    frame.enable_linear();
    let mut raster = Rasterizer::default();
    raster.render_transparent(&scene, &camera, &mut frame);

    let center = frame.pick(64, 64).unwrap();
    assert_eq!(center.id, id);
    assert_eq!(center.rgba[3], 191);
    assert_eq!(&frame.rgba()[..4], &[0; 4]);
    Ok(())
}
```

The housing is a closed shell. Both its front and rear walls contribute, so two 50% layers cover 75% of a pixel. For 50% overall coverage through two walls use about 0.2929 per wall. An isolated sheet contributes only once.

## Color and picking

- `Rasterizer::render` composites over the scene background and writes alpha 255 everywhere.
- `Rasterizer::render_transparent` keeps the same lighting and reflections and clears the backdrop to transparent black. `Frame::rgba()` returns **straight sRGB** with unassociated RGB and an 8-bit linear alpha channel. `Frame::linear()` optionally stores straight scene-linear RGB before exposure and tone mapping. Empty pixels have zero RGB in both buffers.
- To composite in linear light, multiply straight linear RGB by coverage, add the background times the remaining fraction, then grade the result. When the destination is a solid color, assigning it to `scene.lighting.background` and calling `render` keeps full precision through the blend.
- Depth, instance ID and face label come from the nearest fragment whose coverage is positive. This also defines `Frame::world_at`. Completely cut-out areas expose the next part. Very small positive coverage can round to zero in the exported alpha byte and still produce a pick.
- The rasterizer clips triangles and interpolates UVs with perspective correction. It sorts visible fragments by depth **at each pixel**, so intersecting sheets can swap order within one triangle. Equal depths follow scene submission order, including ties between modes. Reordering coincident faces can therefore change the result.

## Cost and checks

Opaque and surviving masked surfaces populate the depth buffer first. Fully occluded blend fragments are discarded before shading. A worker stores surviving layers in horizontal strips and sorts each pixel independently. Strip height shrinks as projected overlap increases. The target is approximately 4 MiB of fragment records per active worker on 64-bit hosts. An unusually deep single row can exceed that target. There is no fixed layer cutoff.

Per-pixel sorting costs O(k log k) for k surviving blend layers, plus shading. Use mask mode for binary cutouts to avoid retaining and sorting translucent layers. The renderer samples one point per pixel, so small features and hard mask edges can alias.

Run the [analytic tests](../tests/raster_alpha.rs) with `cargo test --release --no-default-features --test raster_alpha`. They exercise intersecting sheets, perspective clipping, threshold equality, worker-count determinism, deep HDR stacks and frame reuse.
