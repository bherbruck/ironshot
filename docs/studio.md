# Product rendering and animation

Open the [browser studio](https://bherbruck.github.io/ironshot/) for interactive work. For repeatable exports, build with `cargo build --release --locked --features gpu` and use the executable in `target/release`. The examples below assume that executable is on PATH. The [container](../README.md#run-with-docker) also includes FFmpeg.

## Render the bearing

[![Steel and bronze thrust bearing in strip lighting](studio.png)](bearing.mp4)

```sh
ironshot --gpu --trace 128 --bounces 6 --denoise --studio strip --vignette .45 --bloom .05 --width 1920 --height 1080 --at 19 -o studio.png
ironshot --gpu --trace 32 --bounces 5 --temporal --studio strip --vignette .45 --bloom .05 --shutter 2 --width 1280 --height 720 --frames 96 --fps 24 -o bearing.mp4
```

The first command produced the still above. The linked movie used the same animation settings with a PNG sequence encoded separately as H.264. On one RTX 4090 via Vulkan, rendering the still took 1.27 seconds excluding encoding. This measures one scene and device. Compare other scenes with `--bench`, which renders an entire loop.

## Light a part

```sh
ironshot bracket.stl --z-up --ortho --material aluminum --studio softbox --trace 128 --adaptive --bevel .2 --denoise --shadow-catcher --scale 2 -o bracket.png
ironshot lens.glb --gpu --trace 256 --bounces 12 --material glass --studio strip --ground --denoise -o glass.png
ironshot housing.glb --trace 256 --adaptive --hdri workshop.hdr --rotation 45 --strength .8 --transparent -o plate.exr
```

- **Lighting.** Try `softbox` for broad highlights, `strip` for long reflections or `catalog` for a light background. Supply a Radiance HDR panorama for reflected light. The backdrop can be independent of the lighting. Both native tracers use multiple importance sampling for rectangular emitters and the panorama. The CPU can also directly sample two-sided emissive triangles with textured emission. The GPU uses an RGBE panorama and a cached importance table. GPU paths must hit emissive geometry to gather its light.
- **Materials.** Keep the source materials or override the assembly with steel, aluminum, copper, anodized aluminum, glass, rubber or plastic. Use closed, consistently wound solids for refraction. Allow enough bounces to cross both sides of each nested shell. In Rust, set `Material::absorption` and `scattering` in inverse scene units, and `phase_g` for scattering direction.
- **Optics.** Use `--zoom` to adjust the framing and `--pitch` to change elevation in degrees. Set `--aperture` to the lens radius and `--focus` to the distance along the optical axis in scene units. Use `--shutter N` for N exposures across a 180° shutter. Spatial supersampling with `--scale N` multiplies the number of pixels by N². Each exposure receives the full path budget.
- **Edges.** CPU tracing supports a shading bevel in object units. It softens highlights without changing silhouettes or CAD face IDs. Use real geometry for rounded silhouettes.
- **Compositing.** Use `--transparent` for a cutout or `--shadow-catcher` to compare against a clean floor and retain a neutral shadow. The latter costs a second render. Camera coverage uses center hits, so supersample for cleaner alpha edges. Use PNG for display color or EXR for premultiplied linear RGBA plus `Depth.NDC`, `Part.ID` and `Face.ID`. Depth is projected, not distance in scene units. The two IDs are uint channels. Alpha comes from the 8-bit coverage plane.
- **Finishing.** Use `--exposure` in stops, `--bloom`, `--vignette`, `--grain` and a display-referred 1D or 3D `.cube` file with `--lut`. Display effects and outlines are excluded from EXR.

## Animate an assembly

```sh
ironshot assembly.glb --clip 0 --gpu --trace 16 --temporal --shutter 3 --frames 144 --fps 24 -o assembly.mov
ironshot assembly.glb --clip 0 --gpu --frames 144 --fps 24 --hevc -o preview.mp4
```

The CLI fits the camera to the rest bounds and 33 sampled poses, then maps the selected clip to the requested loop length. Fast excursions between samples can leave the frame. Use `--at` to seek. Without a clip the camera orbits the imported model. MP4 defaults to H.264. HEVC requires libx265 and MOV uses ProRes 422 HQ. Use even dimensions. The CLI exports silent video.

For isolated frames use `--denoise`. For sequential frames use `--temporal` to reuse history through rigid motion reprojection and spatial filtering. Temporal results depend on preceding frames. For independent distributed rendering, keep temporal filtering off.

The [Rust API](backends.md) also provides joint animation and skinning, seekable particle and cloth simulation, a multi-track [timeline](../src/edit.rs) with time remapping, linear compositing and mixing of supplied stereo PCM. These are library tools. The viewer and CLI do not expose a timeline editor or audio mixer.

## Scope

Ironshot focuses on CAD previews and product shots. It implements a subset of Bloodshot in Rust with its own scene and renderer APIs. The [Cycles bridge](cycles.md) can render and write packed Blender scenes. Use [direct Blender input](blend.md) for trusted local projects, including their original shaders. Blood programs cannot run directly.

- The GPU preview samples material textures and approximates transmission against the backdrop. Trace for refraction and indirect lighting. GLB and glTF support multiple UV sets, normal maps, metallic/roughness, base color, emission and transmission. Joint skinning and morph animation support up to 32 influences per vertex and dense or sparse morph deltas. Other accessors must be dense. See [cutouts and blends](transparency.md), [CPU tracing](trace-alpha.md) and [GPU coverage](gpu-alpha.md). Both path tracers support [textured volume attenuation](import.md#textured-glass).
- Both Rust tracers use software BVH traversal. CPU tracing adds adaptive sampling and a two-level cache for moving instances. GPU tracing uses portable WGSL compute. The browser falls back to CPU rasterization without WebGPU.
- The material model includes anisotropic GGX, clearcoat, nested dielectrics and homogeneous volume scattering. For closed opaque solids with positive `subsurface` and `scattering`, CPU paths walk through the volume to a diffuse exit. Each walk is capped at 128 collisions. Other subsurface shading uses a local approximation. The CPU tracer supports [refractive photon maps](film.md#refractive-caustics). The native Rust tracers do not fully support overlapping media, OpenPBR or Cycles shader graphs. Direct Blender input delegates scene evaluation to Cycles.
- Procedural tools include meshed SDF booleans, Loop subdivision, displacement and strand geometry. The simulation tools cover particles, cloth, rigid bodies and liquid pours. Rigid contacts support boxes, spheres, registered convex hulls and a floor. The liquid solver uses particle contacts, cohesion and viscosity with surface extraction. It is intended for preview work. See [film tools](film.md) for convex fracture, smoke and heat emission, vector titles and audio mastering. The [hair solver](../src/hair.rs) supports moving roots and contact with planes, spheres and [other strands](hair.md). The [tracking module](../src/tracking.rs) fits calibrated perspective poses from known landmarks and estimates planar warps between frames. Use [multi-view reconstruction](reconstruction.md) to estimate unknown points from matched tracks. General sound synthesis and calibrated combustion chemistry remain outside this release.
