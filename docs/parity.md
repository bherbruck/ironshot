# Parity checklist

Ironshot aims to cover the film workflows in [Bloodshot b3410cf](https://github.com/anomalyco/bloodshot/tree/b3410cf13dd76f8be7ca1764714662fd9fe2e0d2) and the rendering workflows of Blender Cycles. This is an open engineering goal. A successful example establishes support for that example. It cannot establish equivalence across a renderer, a file format or a library.

## How to read these checks

- **Rust** means application code can use the feature directly without Blender. Some APIs require Cargo features.
- **Browser** means the standalone WebAssembly viewer exposes the feature. Authoring a scene in Rust does not automatically add an editor for it to the viewer.
- **Host** means Ironshot invokes separately installed software. The Blender checks use Blender 4.2. The FFmpeg tests use a local executable.
- **Open** lists missing capabilities or missing verification. Keep a row open until the documented cases work, including failure handling and repeatable output.

## Rendering and assets

| Area | Working path and evidence | Open |
| --- | --- | --- |
| Fast previews | Rust rasterization, native GPU and browser WebGPU, CPU fallback. [Viewport tests](../tests/viewport.rs) and [GPU tests](../tests/gpu.rs) | Cross-vendor performance and pixel checks on Apple Silicon, AMD and integrated devices |
| Path tracing | [Focused area lights](area-lights.md) in CPU and GPU previews and tracing with a [matched Cycles study](compare/focus.md). Rust CPU BVH and native/browser GPU compute, indirect lighting, rough reflection and transmission, volumes, [CPU and GPU path guiding](guiding.md), native [ray queries on Vulkan and DirectX 12](ray-query.md). [Matched renders](cycles.md) and [animated coupling frame](compare/coupling.md) | Metal device validation, device-side guide training, full material and light sampling parity, reference scenes for motion, hair, participating media and complex indirect light |
| Mesh emitters | CPU triangle area sampling, texture-aware emission, scattering and caustics. [GPU MIS](gpu-lights.md) on desktop and WebGPU including homogeneous scattering glass with analytical test cases | GPU caustic maps and matched references for emissive meshes in heterogeneous media |
| Materials | Procedural maps, tangent-space normals, anisotropy, clearcoat, nested glass, CPU subsurface walks, [CPU](hair.md) and [GPU fibre scattering](gpu-fiber.md), overlapping [CPU](volumes.md) and [GPU grids](gpu-volumes.md), opaque OpenPBR surfaces on [CPU](openpbr.md) and [GPU](gpu-openpbr.md), [glTF iridescence](import.md) on [CPU and GPU](gpu-iridescence.md), CPU and GPU [glass dispersion](dispersion.md), [animated procedural inputs](nodes.md), [Blender Principled inputs](blender-shaders.md) and photon maps | Full OpenPBR layer model, general wet surfaces, spectral transport and general shader networks in Rust |
| Cycles project input | [Animated Blender node inputs, subframe export, Rust sampling and browser key editing](blender-shaders.md#animate-material-inputs). Host renders [trusted Blender projects](blend.md) with original cameras, animation, materials and enabled multilayer passes. [Integration checks](../tests/blend.rs) | Animated per-face atlases, arbitrary shader closures and coordinates, direct .blend scene input in the browser, broader version coverage. Script drivers and file-writing compositor nodes are disabled |
| Mesh modeling | Rust sweeps and lofts with concave caps, [nested profiles, islands, bevels and surface checks](profiles.md), subdivision, [automatic UV unwrapping and baking](unwrap.md), [adaptive solid and open-sheet remeshing](remeshing.md), displacement and [sparse sculpting](sparse.md) at 1024³ | Certified surface error bounds and manufacturing validation |
| Imported assets | [Textured volume attenuation](import.md#textured-glass) on CPU and GPU, Rust and browser glTF skins, morphs, multiple UV sets, vertex colors and [alpha coverage](transparency.md). [Multi-variant export including independent UV layouts via atlases](import.md) and per-shot material selection in native and browser films. [Camera animation, scene selection and punctual lights](import.md). Browser selects named clips and animates cameras. OBJ and STL previews. [Native STEP](step.md) via Open CASCADE, with shared assemblies, face IDs and product pivots. [Browser checks](../web/tests/browser.mjs) | General glTF feature coverage and lossless variant interchange for independent UV layouts. Exhaustive interchange and deformation round trips |
| Render passes | [WebGPU lighting export](browser-passes.md), Rust [multilayer EXR](passes.md) with linear beauty, integer picks, [GPU center rays and motion vectors](gpu-alpha.md), [CPU and native GPU object and material mattes](passes.md), [CPU and native GPU direct and indirect contributions](lighting-passes.md), [light groups](light-groups.md), [interactive relighting](film.md#relight-an-exr) and custom surface channels. Blender can produce its [authored view-layer passes](https://docs.blender.org/manual/en/latest/render/layers/passes.html) | Deep EXR and arbitrary shader outputs |
| Determinism | Independent frame times, [frozen scene and frame-range checks](backends.md#measuring-frame-differences), repeatable physics seeks, [sharded rendering and verified resume](batch.md), [matching 96-frame CPU edits on Windows and Linux](replay.md) | Cross-machine output guarantees, extensive temporal and discontinuity benchmarks, automatic distributed scheduling |

## Film production

| Area | Working path and evidence | Open |
| --- | --- | --- |
| Editing and plates | Rust timeline, dissolves, holds, reversals, layered [plates](plates.md). Rust [scene-linear compositor](compositing.md) and [browser HDR, OpenEXR and video plates](browser.md), sequence editing with [native multi-track JSON interchange](film.md), fractional playback and export, camera keys, wipes and dips to black. Native and [browser](browser-graphics.md) [transform curves](plate-transform.md), [blend modes](blend-modes.md), [clip effects](bloodshot-effects.md), [text](bloodshot-text.md), [graphics](bloodshot-generators.md), [groups and track mattes](groups.md). Host video decoding including tagged PQ and HLG. Named EXR pass input. [Editable linked browser compositions](browser-compositions.md) at independent rates, [multi-sample browser shutter](browser-shutter.md) with linear compositing. [Plate tests](../tests/plates.rs) | Wider compositing node and transition coverage, child 3D tracks and deeper nesting and full audio bus interchange |
| Tracking and graphics | Rust camera fit, [multi-view reconstruction with radial and tangential lens estimates](reconstruction.md), calibrated rolling shutter correction, forward/reverse patch checks, [planar tracking and corner pin](../examples/corner_pin.rs), [deforming patch grids with occlusion recovery](surface-tracks.md), [v1 track playback on native and Wasm](project-pins.md), vector layers, type shaping and masks | Cloth print finish comparisons, severe folds and robust matching on low-texture footage and changing intrinsics, automatic shutter readout estimation, arbitrary shader effects and advanced text layout |
| Characters | Rust skeletons, weighted skinning, analytic two-joint IK, [constrained chains and joint limits](rigging.md), facial joint bindings and [speech-aligned mouth shapes](dialogue.md) | Full facial animation rig coverage, multilingual forced alignment and automatic transcription |
| Simulation | [Continuous mesh contacts for cloth and particles](mesh-contact.md), [moving concave mesh solids and continuous rigid contacts](rigid.md), [rotating sweeps](../examples/impeller.rs), Voronoi fracture, [dynamic guides with swept strand contacts and clump constraints](hair.md), [smoke with two-way pressure coupling](smoke.md) and a simplified fuel model, [pressure-projected liquid](liquid.md), [shallow water, sprays and wet films](water.md), [foliage and arcs](nature.md) | Breaking waves, exact asymmetric rotation with persistent contacts and compressible gas dynamics |
| Audio | Rust frame-timed sound strips, offsets, crossfades, gain and retiming, [beat grid, triggers, pan, bus automation, effects, ducking and decoded levels](audio.md). Host decode and WAV/MP4/MOV encoding. [Browser WAV editing and WebM Opus](browser.md#edit-sequence-audio). [Browser speed ramps, embedded audio and measured varispeed comparisons](browser-retiming.md). [Sample alignment test](../tests/sound.rs) | General sound design and synthesis, multi-speaker dialogue alignment and comparative audio quality checks |
| Inspection | [Reference comparison, frame statistics, bounds, hash, pop, loop and geometry checks](verification.md) and [mesh inspection including sampled wall thickness](mesh-inspection.md) | Continuous thickness guarantees and process-specific manufacturing checks, perceptual temporal analysis and broad upstream fixture coverage |
| Authoring and hosts | [Bloodshot v1 projects and child compositions](bloodshot.md), [browser v1 import](browser.md), [SVG](project-svg.md), [captions](project-captions.md), [media ingestion](project-init.md), [edit lists and undo](project-ops.md), [source pictures, event timing and browser cues](project-events.md), Rust crate, CLI, JSON projects with [typed overrides](batch.md), [searchable offline catalog](catalog.md), [portable multishot browser projects](browser.md) and offline exports, [optional CAD adapter](../integration/solidcraft.rs) | Full Bloodshot project semantics, complete upstream recipe and project command compatibility, distributed builds and a complete in-app SolidCraft workflow |

## Repeat the checks

Run the portable tests first. The second command exercises build configurations without the CLI.

```sh
cargo test --locked --release
cargo test --locked --release --no-default-features
cargo clippy --locked --release --all-features --all-targets -- -D warnings
node --test web/tests/timeline.test.mjs web/tests/movie.test.mjs web/tests/film.test.mjs web/tests/audio.test.mjs web/tests/plate.test.mjs web/tests/bloodshot.test.mjs
```

For the integration suite install Blender, FFmpeg and the optional [STEP worker](step.md), provide local fonts in `IRONSHOT_LATIN_FONT` and `IRONSHOT_RTL_FONT`, and use a supported GPU. Run GPU workloads sequentially. See [browser checks](browser.md) for the Playwright test and [matched shots](cycles.md) for the exact sample settings.

```sh
cargo test --locked --release --all-features -- --include-ignored --test-threads=1
```

The comparison includes three original Cycles references, two emissive triangles, a [fan assembly with transparent filters](compare/airflow.md) and a [frame of an animated STEP model](compare/coupling.md). Inspect the worst pixels as well as means. Keep a record of the system, device, driver, sample count and filtering when adding measurements. Report full-frame and cropped measurements separately.
