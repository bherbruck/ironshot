# Import local assets

Enable the `import` feature to load glTF 2.0, GLB, OBJ and STL. The CLI already includes it. See [native Blender input](blend.md) for rendering a Blender project directly with Cycles.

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
| [Texture transform](https://github.com/KhronosGroup/glTF/tree/main/extensions/2.0/Khronos/KHR_texture_transform) | Scale, rotation, offset and UV set override on base color, metallic-roughness, emission, transmission and normal maps. Each map selects its own `TEXCOORD_n`. |
| [Clearcoat](https://github.com/KhronosGroup/glTF/tree/main/extensions/2.0/Khronos/KHR_materials_clearcoat) | The coat factor and roughness drive the second reflection lobe. The coat index defaults to 1.5. |
| [Anisotropy](https://github.com/KhronosGroup/glTF/tree/main/extensions/2.0/Khronos/KHR_materials_anisotropy) | Strength controls the GGX stretch. Rotation acts in the first usable triangle’s tangent frame. The loader accounts for tangent handedness, mirrored nodes and animation. Each primitive has one world-space axis, so curved UV islands are approximate. |
| [Specular](https://github.com/KhronosGroup/glTF/tree/main/extensions/2.0/Khronos/KHR_materials_specular) | On opaque materials, select a dielectric index that matches the normal-incidence reflection strength. Optional colored reflections use linear luminance. This approximation changes the angular response. Transmitting materials retain their physical index of refraction. |
| Transmission, IOR, volume | Transmission factor and red channel, refractive index, and Beer–Lambert absorption. Positive thickness enables attenuation along the traced path inside a closed object. |
| [Dispersion](https://github.com/KhronosGroup/glTF/tree/main/extensions/2.0/Khronos/KHR_materials_dispersion) | For transmitting glass with IOR above one, both path tracers use Abbe number `20 / dispersion`. Zero disables separation. Strengths beyond the tracer’s stable Cauchy range return an error. Rasterization uses the reference index. |
| Emissive strength | Multiplies linear emission before applying the emissive map. |

The GLB exporter writes clearcoat and dispersive glass using the standard extensions. Ironshot-specific `extras.ironshot` preserve the world-space tangent, signed anisotropy, coat index, subsurface fraction, scattering and phase asymmetry. Standard anisotropy takes precedence when present.

## Multiple UV sets

The importer resolves each map’s `texCoord` after applying any override in `KHR_texture_transform`. A missing requested set or a UV count that disagrees with the position count is an import error.

Ironshot renders with one UV stream per mesh. When all maps select one set, the loader uses that set directly. Otherwise it selects the normal map’s set when available and checks whether each other set can be represented by a scale, rotation and translation. It folds a conversion into the texture transform only when the result agrees with every vertex to within 0.01 texel. Both paths keep the original pixels and samplers.

Independent UV layouts, overlapping islands that need different samples, and shear require resampling. In these cases the loader bakes each map into a padded texture atlas with a tile for each triangle. It applies the source transform, wrap mode and filtering, interpolates colors in linear light and keeps the source alpha channel. Each triangle gets its own vertices and retains its original tangent space for normal mapping. Morphs and skinning still use the original vertex order before applying the atlas layout at every pose. Repeated instances share baked textures.

This conversion is approximate. Sharp edges and fine detail may soften, especially on dense meshes. Each atlas edge is capped at 4096 pixels and tile resolution is reduced to fit the image budget. If a tile cannot fit even at five pixels per side, import fails. GLB export stores the resulting single UV stream and maps.

## Compatibility and limits

- Unknown optional extensions fall back to the core material. Unknown required extensions produce `ImportError::UnsupportedExtension`. Required clearcoat, anisotropy, specular and thickness textures are unsupported. Optional versions of these textures retain their scalar factors. Required colored specular reflection or an independent reflection adjustment on refractive glass also returns an error.
- Mesh primitives must be triangle lists. Vertex colors, occlusion maps, alpha masking and alpha blending are ignored. RGBA8 textures support nearest or bilinear sampling at level zero, with repeat, mirror and clamp wrapping.
- The importer accepts dense accessors and sparse morph deltas. Each primitive can have up to 1024 morph targets and eight sets of joint influences. The combined geometry and decoded animation budget is 512 MiB on native platforms and 128 MiB in WebAssembly. The separate RGBA8 image budget is 512 MiB on native platforms and 64 MiB in WebAssembly.
- OBJ and STL supply geometry with a default material. External OBJ material libraries are ignored.

Run the focused integration tests with `cargo test --release --no-default-features --features import --test gltf_materials --test gltf_uv --test gltf_scene`.
