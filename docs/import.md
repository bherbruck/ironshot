# Import local assets

Enable the `import` feature to load glTF 2.0, GLB, OBJ and STL. The CLI already includes it. Native builds can also open [STEP assemblies](step.md) with an optional Open CASCADE worker. See [native Blender input](blend.md) for rendering a Blender project directly with Cycles.

With a static input, `ironshot housing.obj --bake-motion --frames 96 --fps 24 -o orbit.glb` records the fitted camera orbit while preserving world-space part placement. Use three or more frames. Play the first camera with `--clip 0 --gltf-camera 0` or select **Ironshot orbit** in the viewer. BLEND output uses the same animated camera as the active lens and requires Blender. With `--clip`, baking records the imported animation instead.

```rust
use ironshot::import::{load, load_animated};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let still = load("housing.glb")?;
    still.validate()?;
    let (mut scene, motion) = load_animated("hinge.gltf", 0)?;
    motion.try_pose(&mut scene, 0.5)?;
    scene.validate()?;
    Ok(())
}
```

`load` selects the default scene or the first scene and evaluates rest weights and skinning. `load_animated` takes a zero-based clip index. Pose times are in seconds. Absolute seeks re-evaluate local transforms, joints and morph weights.

For memory-resident data use `gltf_scene` or `gltf_animated`. Both accept self-contained JSON and GLB. `gltf_scene_with_buffers` lets a host resolve external geometry while images remain embedded. Disk loaders resolve resources inside the model directory and never fetch network URLs.

## Scenes, cameras and lighting

`GltfOptions` selects a scene and exposes its placed cameras. Scene and clip indices refer to the original glTF arrays and start at zero. Omitting the scene selects the document default, falling back to the first scene. Omitting the clip keeps the rest pose. The same options work with `load`, `from_slice` and `from_slice_with_buffers`.

```rust
use ironshot::{Frame, Rasterizer, export, import::GltfOptions};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut model = GltfOptions { scene: Some(0), clip: Some(0) }.load("gimbal.glb")?;
    model.try_pose(0.67)?;
    let view = model.cameras.first().ok_or("no camera in scene")?;
    let width = (720.0 * view.aspect_ratio.unwrap_or(16.0 / 9.0)).round() as u32;
    let mut frame = Frame::new(width, 720)?;
    Rasterizer::default().render(&model.scene, &view.camera, &mut frame);
    let bytes = export::glb_with_cameras(&model.scene, &model.cameras)?;
    std::fs::write("posed.glb", bytes)?;
    Ok(())
}
```

The CLI accepts `--gltf-scene` and `--gltf-camera`. Camera indices refer to the selected scene’s camera nodes in breadth-first order. Repeated instances of a camera definition each have a pose. The node name takes precedence over the camera definition’s name. Match the output aspect ratio to the camera to preserve horizontal framing. A perspective camera with no aspect ratio follows the viewport. Orthographic height is twice `ymag`. Ironshot uses positive finite clipping distances. A zero orthographic near plane becomes at most 0.000001 scene units, and a missing perspective far plane becomes at least one billion units.

`GltfScene::try_pose` evaluates geometry, cameras and lights at the same absolute time. `Motion::camera_at` samples a camera independently. Camera and light nodes inherit parent translation and orientation. Scale affects placement, while field of view, spot angles and intensity remain constant. Keep camera and light order fixed during playback. To replace an imported rig temporarily, call `Motion::set_lights_enabled(false)` before editing the light vectors. Restore the original light vectors before enabling animation again. `Motion::unbind_lights` removes the bindings permanently.

Directional, point and spot emitters use [KHR_lights_punctual](https://github.com/KhronosGroup/glTF/tree/main/extensions/2.0/Khronos/KHR_lights_punctual). The CPU renderer uses the linear RGB color multiplied by the supplied intensity, in lux for directional lights and candela for point and spot lights. Point and spot emitters use inverse-square attenuation, optional range and, for spots, inner and outer half-angles. Adjust exposure for bright photometric values. A placed light replaces the default directional lights and ambient fill. A scene with no authored lighting retains the default setup. Check `GltfScene::has_lighting` before adding a host studio. The loader allows up to 4096 placed lights on native builds and 256 in WebAssembly.

## GLB round trips

`export::glb` keeps the geometry and materials of a still. `export::glb_with_cameras` also includes the supplied cameras and the scene’s directional, point and spot lights. An empty camera slice exports lights alongside any geometry. A standalone rig can be imported and exported without any meshes. Camera orientation and projection are standard glTF. Ironshot stores target distance, aperture radius, focus distance, ambient fill, background and exposure in `extras.ironshot`. Area lights, HDR backgrounds and procedural studio domes stay with the host.

For animation, start a `TransformClip` with `new_with_cameras`, add poses with `push_with_cameras`, then call `glb`. Keep the visible rigid meshes, camera order, lenses and light parameters fixed between poses. The exported clip samples world transforms at the supplied frame rate and flattens the hierarchy. Deformed meshes can be exported as individual stills.

The [gimbal example](../examples/gltf_scene.rs) generates an animated GLB with a moving perspective camera, a fixed plan view and a moving spotlight. It reloads the file and renders three views into a PNG on the CPU.

```sh
cargo run --release --no-default-features --features import --example gltf_scene -- gimbal.png
```

## glTF materials

| Input | Rendering behavior |
| --- | --- |
| Metallic-roughness PBR | Base color, roughness, metallic and emission factors. PNG and JPEG color textures are decoded from sRGB before filtering. Scalar and normal data stay linear. |
| Alpha and vertex color | `OPAQUE`, `MASK` and `BLEND` with linear coverage, textured cutouts and `COLOR_0` modulation. |
| Material variants | Select a `KHR_materials_variants` finish, or keep the full set for still and animated GLB export. |
| [Texture transform](https://github.com/KhronosGroup/glTF/tree/main/extensions/2.0/Khronos/KHR_texture_transform) | Scale, rotation, offset and UV set override on base color, metallic-roughness, emission, transmission, volume thickness, iridescence strength, film thickness and normal maps. Each map selects its own `TEXCOORD_n`. |
| [Clearcoat](https://github.com/KhronosGroup/glTF/tree/main/extensions/2.0/Khronos/KHR_materials_clearcoat) | The coat factor and roughness drive the second reflection lobe. The coat index defaults to 1.5. |
| [Anisotropy](https://github.com/KhronosGroup/glTF/tree/main/extensions/2.0/Khronos/KHR_materials_anisotropy) | Strength controls the GGX stretch. Rotation acts in the first usable triangle’s tangent frame. The loader accounts for tangent handedness, mirrored nodes and animation. Each primitive has one world-space axis, so curved UV islands are approximate. |
| [Specular](https://github.com/KhronosGroup/glTF/tree/main/extensions/2.0/Khronos/KHR_materials_specular) | On opaque materials, select a dielectric index that matches the normal-incidence reflection strength. Optional colored reflections use linear luminance. This approximation changes the angular response. Transmitting materials retain their physical index of refraction. |
| Transmission, IOR, volume | Transmission factor and red channel, refractive index, thickness factor and green channel, and Beer–Lambert absorption. |
| [Iridescence](https://github.com/KhronosGroup/glTF/tree/main/extensions/2.0/Khronos/KHR_materials_iridescence) | CPU and GPU reflection and transmission through a dielectric film. GLB export includes the strength, index, thickness range and both maps. |
| [Dispersion](https://github.com/KhronosGroup/glTF/tree/main/extensions/2.0/Khronos/KHR_materials_dispersion) | For transmitting glass with IOR above one, both path tracers use Abbe number `20 / dispersion`. Zero disables separation. Strengths beyond the tracer’s stable Cauchy range return an error. Rasterization uses the reference index. |
| Emissive strength | Multiplies linear emission before applying the emissive map. |

The GLB exporter writes clearcoat and dispersive glass using the standard extensions. Ironshot-specific `extras.ironshot` preserve the world-space tangent, signed anisotropy, coat index, subsurface fraction, scattering and phase asymmetry. Standard anisotropy takes precedence when present.

## Iridescent finishes

`KHR_materials_iridescence` adds a thin dielectric film to the base material,
beneath any separate clearcoat. The strength is `iridescenceFactor` times the
linear red channel. The linear green channel of the thickness map interpolates
between the two endpoints in nanometers. Reversed endpoints are valid. Each
missing map reads as one, so a uniform film uses the maximum endpoint.
The defaults are zero strength, a film index of 1.3 and endpoints of 100 and
400 nm. Zero thickness disables interference.

```rust
use ironshot::{Material, shading::Iridescence};

let finish = Material {
    iridescence: Some(Iridescence {
        factor: 0.9,
        ior: 1.8,
        maximum_nm: 320.,
        ..Default::default()
    }),
    ..Material::brushed_aluminum()
};
```

Attach maps with `TextureSet::with_iridescence_textures(strength, thickness)`.
Set any transmission map first. Film thickness is independent of volume
thickness. All four optical maps can share texels with independent UV
transforms and sampling modes. Replacing `TextureSet::transmission` resets
these bindings. Existing exhaustive `Material` literals need
`iridescence: None` to retain their previous appearance.

CPU and GPU renderers evaluate polarized interference at three representative
RGB wavelengths. They approximate a metal's optical index separately per channel
from its normal-incidence color. On glass the path tracers use complementary RGB
weights for reflection and transmission. At nested interfaces the model uses
the relative index with an air-side film approximation. OpenPBR and fibre
bindings replace the glTF material response with their own scattering models.

The CPU rasterizer and the native and browser WebGPU previews apply film
color to direct and studio reflections and approximate transmission against
the backdrop. The CPU rasterizer also applies it to HDR environment
reflections. WebGPU previews share the two map samplers between instances of
the same texture set. Editing the factor, film index or thickness endpoints
on one instance leaves the shared texture data intact.

## Textured glass

`KHR_materials_transmission` reads red and `KHR_materials_volume` reads green.
The two maps may share an image or use independent images, samplers, UV sets
and transforms. Both channels are linear. `TextureSet::sample_thickness(uv)`
returns the authored maximum thickness in mesh units times the sampled green
value. GLB export retains the textured volume's factor, attenuation color and
distance. Editing the absorption coefficient exports equivalent attenuation.

Both path tracers measure the actual distance `d` a ray travels in a closed
solid, including instance scale. For a positive thickness factor, Ironshot
uses the texture as a relative attenuation mask. With attenuation color `C`,
distance `D` and green value `g`, each channel transmits
`exp(ln(C) × g × d / D)`. The geometry already supplies the absolute path
length. Without a map, `g = 1`. A zero factor or infinite attenuation distance
disables absorption. Pure black is clamped to the smallest positive normal
`f32` before taking the logarithm.

This approximation samples once at entry and holds that value through
internal reflections. A camera inside fully transmitting glass uses its first
exit face. A nested dielectric restores the outer sample on exit. The map
doesn't change the surface, refraction or scattering. Raster previews skip
volume integration.

For procedural materials, set `TextureSet::transmission` first and then call
`with_thickness_texture(map, factor)`. Replacing the transmission field
replaces the combined binding. Use `transmission_texture()` and
`thickness_texture()` to inspect the two authored maps. A thickness-only
binding uses a neutral transmission placeholder internally, omitted on export.

## Cutouts and translucent layers

Coverage uses the product of the base color factor’s fourth component, the sampled base color texture alpha and vertex alpha. A missing factor or channel contributes one. RGB is straight, so the texture color is independent of alpha.

| Mode | Behavior |
| --- | --- |
| `OPAQUE` | Default. Coverage is one, even for a zero alpha factor or a fully transparent texel. GLB export keeps the original factor and texture. |
| `MASK` | Keep samples at or above `alphaCutoff`. The default cutoff is 0.5. A cutoff above one hides every sample. |
| `BLEND` | Mix the foreground and underlying surfaces according to coverage. Use transmission and IOR for refractive solids. |

Use `Instance::coverage(face, weights)` for the final scalar coverage at a triangle sample. `Rasterizer::render` composites against the scene background. `Rasterizer::render_transparent` returns straight RGBA for compositing over another image.

`COLOR_0` accepts linear RGB or RGBA as floats, normalized unsigned bytes or normalized unsigned shorts. Uniform colors multiply the material factors directly. Flat face colors without textures take one texel per triangle. Other varying colors are interpolated in linear light and combined with the base color texture in a padded RGBA8 atlas, even when the source has no UVs. This conversion can shift mask edges slightly. GLB export preserves the resulting appearance through material factors and textures. It does not retain the source color accessor.

The [cutouts example](../examples/cutouts.rs) generates an animated fan with a masked grille and two overlapping tinted sheets. It reloads the GLB, seeks the rotor and renders the orange and graphite default to `cutouts.png`. The `cutouts-variants.png` strip shows the Arctic, Ember and Orchid alternatives in index order. Each changes the housing, rotor, printed filters and cutout grille. Use camera 0 and clip 0 with a 3:2 frame to reproduce the view.

```sh
cargo run --release --no-default-features --features import --example cutouts -- cutouts.glb
```

## Product finishes

`GltfScene::variants` lists the names from `KHR_materials_variants` in source order. Load the default finish with `GltfOptions::load`. To switch finishes, use `load_variant(path, index)` or `from_slice_variant(bytes, index)` on the same options. Only mapped primitives change. The selected finish also applies throughout the chosen animation. The basic `glb`, `glb_with_cameras` and `TransformClip::glb` exporters write the active finish only.

```rust
use ironshot::import::GltfOptions;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let options = GltfOptions::default();
    let model = options.load("switch.glb")?;
    if let Some(i) = model.variants.iter().position(|name| name == "Copper") {
        let copper = options.load_variant("switch.glb", i)?;
        copper.scene.validate()?;
    }
    Ok(())
}
```

Use `load_variants` or `from_slice_variants` to decode all finishes in one pass. This returns the model in its default finish and a list of `MaterialVariant` values. Apply each to a fresh clone of the default scene to avoid carrying over changes on unmapped parts.

```rust
use ironshot::{
    Material,
    export::{self, MaterialVariant},
    import::GltfOptions,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (model, mut finishes) = GltfOptions::default().load_variants("switch.glb")?;
    let mut teal = MaterialVariant::new("Teal");
    for part in &model.scene.instances {
        if part.material.metallic > 0.5 {
            let material = Material {
                albedo: Material::srgb([12, 153, 162]).albedo,
                ..part.material
            };
            teal.insert(part.id, material, part.textures.clone());
        }
    }
    finishes.push(teal);
    let bytes = export::glb_with_variants(&model.scene, Some(&model.cameras), &finishes)?;
    std::fs::write("switch-finishes.glb", bytes)?;
    Ok(())
}
```

Each mapping replaces the complete material and map set for a part ID. Pass `None` to remove its maps or use `capture(&part)` to copy a complete finish. Unknown IDs and invalid surfaces fail validation. Only visible parts are written. The order of the slice defines the indices. Readers without the extension see the original default materials.

For motion, pass the same slice to `TransformClip::glb_with_variants` after recording the poses. A single set of tracks drives all choices. A still export of an imported model writes the current pose. To export a moving rigid assembly, seek and record its poses as described above. Meshes share vertex data even when they have different finish choices.

Finishes can use different UV sets, texture transforms and image resolutions. When loading all finishes, Ironshot chooses a common UV stream for each primitive. It can fold aligned channels into per-map transforms without changing the images. If any finish needs an atlas, the loader plans one layout across the default and all alternatives using their largest transformed texture footprint. Maps with the same image, UV set, transform, sampler and sampling semantics share their baked pixels.

The same mesh can then change finish without losing its pose. Skinning and morph animation reapply the shared layout after each seek. GLB export stores the resulting UVs, textures and variant mappings. Use `load_variant` or `from_slice_variant` to decode a single choice and reduce image memory for large collections.

## Multiple UV sets

The importer resolves each map’s `texCoord` after applying any override in `KHR_texture_transform`. A missing requested set or a UV count that disagrees with the position count is an import error.

Ironshot renders with one UV stream per mesh. When all maps select one set, the loader uses that set directly. Otherwise it selects the normal map’s set when available and checks whether each other set can be represented by a scale, rotation and translation. It folds a conversion into the texture transform only when the result agrees with every vertex to within 0.01 texel. Both paths keep the original pixels and samplers.

Independent UV layouts, overlapping islands that need different samples, and shear require resampling. In these cases the loader bakes each map into a padded texture atlas with a tile for each triangle. It applies the source transform, wrap mode and filtering, interpolates colors in linear light and keeps the source alpha channel. Each triangle gets its own vertices and retains its original tangent space for normal mapping. Morphs and skinning still use the original vertex order before applying the atlas layout at every pose. Repeated instances share baked textures.

This conversion is approximate. Sharp edges and fine detail may soften, especially on dense meshes. Without authored tangents, finishes with different normal map UVs use a per-triangle rotation or reflection into a common tangent frame at the rest pose. Strong deformations or nonuniform scaling can change that relationship. Each atlas edge is capped at 4096 pixels and tile resolution is reduced to fit the image budget. If a tile cannot fit even at five pixels per side, import fails. GLB export stores the resulting single UV stream and maps.

## Compatibility and limits

- Unknown optional extensions fall back to the core material. Unknown required extensions produce `ImportError::UnsupportedExtension`. Required clearcoat, anisotropy and specular textures are unsupported. Optional versions of these textures retain their scalar factors. Required colored specular reflection or an independent reflection adjustment on refractive glass also returns an error.
- Mesh primitives must be triangle lists. Occlusion maps and color sets beyond `COLOR_0` are ignored. RGBA8 textures support nearest or bilinear sampling at level zero, with repeat, mirror and clamp wrapping.
- The importer accepts dense accessors and sparse morph deltas. Each primitive can have up to 1024 morph targets and eight sets of joint influences. The combined geometry and decoded animation budget is 512 MiB on native platforms and 128 MiB in WebAssembly. The separate RGBA8 image budget is 512 MiB on native platforms and 64 MiB in WebAssembly.
- OBJ and STL supply geometry with a default material. External OBJ material libraries are ignored.

Run the focused integration tests with `cargo test --release --no-default-features --features import --test gltf_materials --test gltf_uv --test gltf_scene --test gltf_alpha`.
