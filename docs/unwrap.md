# UV unwrapping and material baking

Use `geometry::unwrap_uv` to prepare a single texture atlas for an indexed mesh or a collection of imported triangles. The output keeps triangle order, winding, supplied shading normals and CAD face IDs. UV seams can split a shared vertex. The original mesh stays available for sampling its previous UVs and material maps.

Run the [turned dial example](../examples/unwrap.rs) to generate the mesh, bake graduation marks in object coordinates and render a CPU preview. Supply fresh file paths to save the preview and the flat color map as binary PPM images.

```sh
cargo run --release --no-default-features --example unwrap -- dial.ppm atlas.ppm
```

## Bake a surface function

```rust
use ironshot::{
    geometry::{UnwrapOptions, cylinder, unwrap_uv},
    texture::{TextureMap, TextureSet, Wrap},
    Instance, Material,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let source = cylinder(1., 2., 48)?;
    let atlas = unwrap_uv(&source, UnwrapOptions {
        width: 512,
        height: 320,
        padding: 3,
        ..Default::default()
    })?;
    assert_eq!(atlas.islands.len(), 3);

    let texture = atlas.bake_rgba8(|face, w| {
        let [a, b, c] = source.indices()[face].map(|i| source.positions()[i as usize]);
        let p = a * w.x + b * w.y + c * w.z;
        if p.y > 0.7 { [239, 155, 39, 255] } else { [21, 56, 79, 255] }
    })?;
    let mut map = TextureMap::new(texture);
    map.wrap_u = Wrap::Clamp;
    map.wrap_v = Wrap::Clamp;
    let maps = TextureSet {
        base_color: Some(map),
        ..Default::default()
    };
    let part = Instance::new(atlas.mesh, Material::default()).with_textures(maps);
    assert!(part.mesh.uvs().is_some());
    Ok(())
}
```

The callback receives the original triangle index and three barycentric weights in its original vertex order. Use the same weights to interpolate a source UV, sample an existing map or evaluate a procedural function in object space. The baker copies your four bytes directly. Supply sRGB for color textures and linear values for data textures such as roughness. A tangent-space normal map needs conversion to the new tangent frame when repacking an old texture.

The baker samples each covered texel center once. Within the padding distance it copies the value evaluated at the closest triangle edge. Unused space stays transparent black. Very small features can miss all texel centers. Use more texture resolution for thin markings. For a repeated animation, call `atlas.apply_to(&deformed_mesh)` to keep seams and coordinates fixed. The source vertex IDs and triangle order must match. The returned mesh uses the new positions, normals and labels, while the original atlas statistics describe the rest pose.

## Controls and checks

| Option | Default | Effect |
| --- | --- | --- |
| `width`, `height` | 1024 each | Texture dimensions from 1 through 8192 texels. Rectangular maps are supported. |
| `padding` | 4 | Margin on every island side. Adjacent boxes are at least eight texels apart with the default. |
| `crease_degrees` | 45 | Cut edges at or above the specified dihedral angle. |
| `max_stretch` | 1.35 | Bound on the ratio of principal stretches in texture pixels. Lower limits can create more charts. |
| `respect_face_labels` | true | Cut transitions between explicitly supplied face IDs. Implicit triangle IDs are ignored. |
| `respect_uv_seams` | true | Keep existing coordinate discontinuities as seams. Disable to replace authored charts. |

Adjacency uses exact 3D endpoint matches so separate attribute vertices in imported triangle soups can still form one island. Hard shading normals and unpaired edges create seams. Position gaps remain disconnected. The output replaces old UV coordinates and drops stored tangents so the renderer can derive a basis from the current UVs.

Planar patches use orthographic projection. Developable surfaces unfold along actual triangle edges. A strip with two rim loops gets a connecting seam when needed. If the triangles cannot close consistently in the plane, the algorithm grows smaller connected charts with bounded normal variation. Each chart is scaled to preserve its total area, oriented using its convex hull and packed into a common atlas with 90° rotations. The deterministic skyline packer searches for a shared texel density. It can leave unused space near long strips and inside cutouts.

`atlas.triangle_islands` maps input triangles to islands and `atlas.source_vertices` maps output vertices back to their original indices. Island bounds exclude padding. Coverage is the fraction of texture area occupied by triangles. The density range is measured in texels per model unit. Each stored triangle is checked for positive area and stretch using its surface-to-texel Jacobian, allowing 0.01% relative tolerance for UV rounding. The final coordinates also undergo a triangle intersection check. Degenerate faces, exhausted padding space, coordinate collapse and excessive distortion return errors.

## Reference checks

At 1024 × 1024 with default settings, a 6 × 3 × 1 block occupied 80.5% of the texture with six islands. A 48-sided cylinder produced two caps and one side strip. Its measured maximum stretch was 1.000003. A 48 × 24 sphere used 19 charts with a maximum stretch of 1.340. The [integration tests](../tests/unwrap.rs) independently check for overlapping texel centers, rectangular-map density, gutter spacing, chart seams, holes, baking and stable UVs across animation. Run them with `cargo test --release --no-default-features --test unwrap`.
