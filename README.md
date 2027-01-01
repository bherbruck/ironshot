# Ironshot

**[Open Ironshot in your browser](https://bherbruck.github.io/ironshot/)** · [Compare with Cycles](https://bherbruck.github.io/ironshot/compare/) · [Download the offline viewer](https://github.com/bherbruck/ironshot/raw/main/dist/ironshot.html)

Ironshot is a standalone rendering and animation engine built in Rust. It runs in the browser, on the command line, or inside a host application. Build a scene once and render any frame independently on the CPU or GPU. The SolidCraft adapter is optional.

**[Try Celadon](https://bherbruck.github.io/ironshot/#celadon)** · [Compare all 120 frames with Bloodshot](https://bherbruck.github.io/ironshot/compare/celadon/) · [Download all 240 PNGs](https://github.com/bherbruck/ironshot/releases/download/celadon-preview/celadon-frames.zip) · [Denoising options](docs/denoising.md)

Celadon is a [direct Rust port](src/celadon.rs) of [Anomaly’s original Bloodshot film](https://github.com/anomalyco/bloodshot/blob/b3410cf13dd76f8be7ca1764714662fd9fe2e0d2/src/examples/flagship/celadon.blood). The projection lens, thrust bearing and F6 coupling were created for Ironshot. The projects under [examples/bloodshot](examples/bloodshot/) exercise Bloodshot’s project format.

**[Open the projection lens](https://bherbruck.github.io/ironshot/#lens)** · [Compare with Cycles Shadow Caustics](https://bherbruck.github.io/ironshot/compare/#lens/query) · [Photon mapping guide](docs/caustics.md)

[![A rotating glass element focuses light into a five-lobed pattern on ceramic](docs/compare/lens-query.png)](https://bherbruck.github.io/ironshot/#lens)

Pause the lens animation to refine the WebGPU image. Under **Camera & light paths**, turn caustics off and back on to compare the projection. In the matched shot, Ironshot ray queries and [Cycles with `--shadow-caustics`](docs/cycles.md#shadow-caustics) differed by 1.960 levels out of 255 on average, with a peak error of 168. The [study](docs/compare/lens.md) includes the display settings, six reference images and all 144 poses of the native backend comparison.

[Browser project](https://github.com/bherbruck/ironshot/releases/download/fresnel-preview/lens.ironshot) · [Native film](https://github.com/bherbruck/ironshot/releases/download/fresnel-preview/lens.json) · [Lens GLB](examples/lens.glb) · [All 432 PNGs and measurements](https://github.com/bherbruck/ironshot/releases/download/fresnel-preview/lens-frames.zip)

**[Try the Focus studio](https://bherbruck.github.io/ironshot/#focus)** · [Compare all 96 animation frames](https://bherbruck.github.io/ironshot/compare/focus/) · [Desktop and browser stills](https://bherbruck.github.io/ironshot/compare/#focus/query) · [Area lighting guide](docs/area-lights.md)

**[Play the F6 assembly](https://bherbruck.github.io/ironshot/#coupling)** · [Compare with Cycles](https://bherbruck.github.io/ironshot/compare/#coupling/query) · [Animated GLB](examples/coupling.glb) · [STEP workflow](docs/step.md)

[Windows x64](https://github.com/bherbruck/ironshot/releases/download/celadon-preview/ironshot-windows-x64.zip) · [Linux x64](https://github.com/bherbruck/ironshot/releases/download/celadon-preview/ironshot-linux-x64.tar.gz) · [Offline viewer](https://github.com/bherbruck/ironshot/releases/download/celadon-preview/ironshot.html) · [Watch Lens](https://github.com/bherbruck/ironshot/releases/download/fresnel-preview/lens.mp4) · [Source STEP](https://github.com/bherbruck/ironshot/releases/download/fresnel-preview/coupling.step) · [All files and checksums](https://github.com/bherbruck/ironshot/releases/tag/celadon-preview)

[![A blue flange, six socket screws and copper washers in an exploded coupling](docs/compare/coupling-query.png)](https://bherbruck.github.io/ironshot/#coupling)

Press Space to play the six-second loop. The [Rust example](examples/coupling.rs) converts a STEP assembly, shares five mesh definitions across 15 parts, assigns finishes by product name and turns the screws about their CAD axes. The GLB includes the camera. It works offline without a CAD installation.

```sh
ironshot examples/coupling.glb --clip 0 --gltf-camera 0 --frames 144 --at 26 -o coupling.png
```

For frame 26 the Vulkan ray-query render differed from Blender Cycles by 0.434 levels out of 255 on average, or 1.107 in a tighter crop. [Measurements, settings and limitations](docs/compare/coupling.md) cover this shot. See the [parity checklist](docs/parity.md) for remaining work.

The Windows build exported a 144-frame, 960 × 540 preview in [0.88 seconds on an RTX 4090](https://github.com/bherbruck/ironshot/releases/download/layers-preview/coupling-gpu.mp4) and [2.35 seconds on a Ryzen 7 7800X3D](https://github.com/bherbruck/ironshot/releases/download/layers-preview/coupling-cpu.mp4). These are single runs including MP4 encoding with six Rayon threads. For a CPU run, omit `--gpu`.

```sh
ironshot examples/coupling.glb --clip 0 --gltf-camera 0 --frames 144 --fps 24 --width 960 --height 540 --gpu -o preview.mp4
```

[Compare CPU fibres](https://github.com/bherbruck/ironshot/releases/download/cad-preview/fiber-cpu.png) with [GPU fibres](https://github.com/bherbruck/ironshot/releases/download/cad-preview/fiber-gpu.png) at 384 samples per pixel. The two images differ by 4.10 RGB levels on average. See the [overlapping volumes](https://github.com/bherbruck/ironshot/releases/download/cad-preview/plume.png) and [pressure-driven vane](https://github.com/bherbruck/ironshot/releases/download/cad-preview/gas-vane.gif) for smoke examples.

[Compare the plume on CPU and GPU](https://bherbruck.github.io/ironshot/compare/#volume/gpu) or [export a lighting EXR from WebGPU](docs/browser-passes.md). The plume uses two overlapping voxel grids. The CPU and GPU images differ by [1.274 RGB levels on average](docs/gpu-volumes.md) at 32 samples per pixel.

[![Velvet, ceramic, brushed gold and glaze on linked rings](examples/bloodshot/openpbr.png)](docs/openpbr.md)

[Compare OpenPBR on the CPU and GPU](https://bherbruck.github.io/ironshot/compare/#rings/gpu) · [Hardware ray queries](https://bherbruck.github.io/ironshot/compare/#rings/query) · [Bind an OpenPBR finish in Rust](docs/gpu-openpbr.md)

**[Edit the title sequence](https://bherbruck.github.io/ironshot/#titles)** · [Portable project](https://github.com/bherbruck/ironshot/releases/download/graphics-preview/coating.ironshot) · [Film and assets ZIP](https://github.com/bherbruck/ironshot/releases/download/graphics-preview/browser-film.zip) · [Browser guide](docs/browser-graphics.md)

Change **Thin film** at frame 26, adjust its size or color and press Play. Use **Save project** to keep editing in the browser, or unzip the film and assets to render with the CLI.

[Play the thin film edit](https://bherbruck.github.io/ironshot/compare/#title/play) · [Try the interactive model](https://bherbruck.github.io/ironshot/#coated) · [Compare with Bloodshot](https://bherbruck.github.io/ironshot/compare/#title/frame6) · [Original native project](https://github.com/bherbruck/ironshot/releases/download/thin-film-preview/ironshot-coating.zip)

[![Animated title and material labels over the finish study](docs/compare/title-frame26.png)](https://bherbruck.github.io/ironshot/compare/#title/play)

The [16-layer edit](examples/bloodshot/coating.json) combines a path-traced assembly with a title reveal, rounded swatches and an animated outline. At frame 26, the [GPU compute and ray-query renders](https://bherbruck.github.io/ironshot/compare/#coated) differed from Ironshot CPU by 0.277 and 0.278 levels out of 255 on average. See [glTF iridescence](docs/gpu-iridescence.md) for settings.

With the same video and fonts, mean RGB error against Bloodshot 0.1.2 ranged from 0.248 to 0.861 over [eight frames](docs/compare/title.md). At frame 26, using [platform fonts](https://bherbruck.github.io/ironshot/compare/#title/system) raised the mean from 0.836 to 5.497. For portable graphics, package the font files with the project.

Across those same eight frames, Chrome exports from the original MP4 edit differed from Bloodshot by 0.54 to 1.11 RGB levels on average out of 255, and from the Windows CLI by 0.37 to 0.62. These checks measure compositing with a shared movie. To repeat them, follow the [browser test setup](docs/browser-graphics.md#check-a-viewer-build) and run `node web/tests/graphics.mjs dist/ironshot.html --compare` with H.264 support.

**[Edit a Blender material in your browser](https://bherbruck.github.io/ironshot/#patina)** · [Compare with Cycles](https://bherbruck.github.io/ironshot/compare/#patina/query) · [Export a material](docs/blender-shaders.md)

Choose **Studio → Material nodes**, edit the teal enamel ramp and apply it. Download the GLB to keep the graph and animation. Static maps are shared across frames. Animated inputs update at the clip time. The [reference check](docs/blender-shaders.md#reproduce-the-comparisons) compares the original Cycles shader directly with Rust before quantization.

[Editable Focus shot](https://github.com/bherbruck/ironshot/releases/download/focus-preview/focus.ironshot) · [Both PNG sequences and measurements](https://github.com/bherbruck/ironshot/releases/download/focus-preview/focus-frames.zip) · [Filter and sample settings](docs/compare/focus.md#choosing-a-preview-budget) · [Render settings and results](docs/compare/focus.md)

The 96-frame bearing study compares Vulkan ray queries against Blender Cycles. Across the animation, the average absolute RGB error was 0.888 levels out of 255. One channel differed by as much as 140 at a single pixel. Extract the paired sequences and run `ironshot qa query --reference cycles --loop` to reproduce the measurements.

**[Move a coupling drawing in perspective](https://bherbruck.github.io/ironshot/#pin)** · [Bend artwork on a mesh](https://bherbruck.github.io/ironshot/#weave) · [Tracking guide](docs/project-pins.md) · [Measurements across 240 frames](docs/compare/tracking.md)

[Drawing board project](https://github.com/bherbruck/ironshot/releases/download/pins-preview/pin.ironshot) · [Weave project](https://github.com/bherbruck/ironshot/releases/download/pins-preview/weave.ironshot) · [Tracking data, print examples and reference frames](https://github.com/bherbruck/ironshot/releases/download/pins-preview/tracking-source.zip)

**[Review source events on a coupling](https://bherbruck.github.io/ironshot/#events)** · [Inspect event timing](docs/project-events.md) · [Compare frame 48](https://bherbruck.github.io/ironshot/compare/#events/frame48) · [Measurements across 144 frames](docs/compare/events.md)

[Viewer project](https://github.com/bherbruck/ironshot/releases/download/events-preview/events.ironshot) · [Native film](https://github.com/bherbruck/ironshot/releases/download/events-preview/events-film.zip) · [Source and matched fonts](https://github.com/bherbruck/ironshot/releases/download/events-preview/events-source.zip) · [Sample reference](https://github.com/bherbruck/ironshot/releases/download/pins-preview/sample-reference.json)

The cue list follows the source picture through a speed ramp. Select **Cues** to find a bolt alignment, move between repeated hits or see which picture was skipped.

**[Animate the enamel in Flux](https://bherbruck.github.io/ironshot/#flux)** · [Keyframe tutorial](docs/blender-shaders.md#animate-material-inputs) · [Subframe checks against Cycles](docs/blender-shaders.md#check-animated-frames-against-cycles) · [Compare six lit frames](https://bherbruck.github.io/ironshot/compare/#flux/frame72/web)

[Open the viewer project](https://github.com/bherbruck/ironshot/releases/download/flux-preview/flux.ironshot) · [Get the GLB](https://github.com/bherbruck/ironshot/releases/download/flux-preview/flux.glb) · [Blender source](https://github.com/bherbruck/ironshot/releases/download/flux-preview/flux.blend) · [Comparison files](https://github.com/bherbruck/ironshot/releases/download/flux-preview/flux-reference.zip)

![Six poses of Flux with animated Blender shader inputs](docs/compare/flux.png)

[Watch the six-second turntable](https://github.com/bherbruck/ironshot/releases/download/shader-preview/patina.mp4) · [Download the GLB](https://github.com/bherbruck/ironshot/releases/download/shader-preview/patina.glb) · [Blender source](https://github.com/bherbruck/ironshot/releases/download/shader-preview/patina.blend) · [Reproduce the EXR comparison](https://github.com/bherbruck/ironshot/releases/download/shader-preview/patina-reference.zip)

**[Edit a speed ramp](https://bherbruck.github.io/ironshot/#retime)** · [Watch the assembly](https://bherbruck.github.io/ironshot/compare/#retime/play) · [Compare with Bloodshot](https://bherbruck.github.io/ironshot/compare/#retime/frame48) · [Editing guide](docs/browser-retiming.md)

Drag a point on the speed graph to retime the coupling and its on-screen chart together. The browser and CLI share the Rust timing code. Imported movie sound can follow the same curve with varispeed playback. The online study is silent. To hear the parts click into place, [play the version with sound](https://github.com/bherbruck/ironshot/releases/download/retime-preview/mechanism.webm) or [open its editable project](https://github.com/bherbruck/ironshot/releases/download/retime-preview/mechanism.ironshot) in the viewer. Leave **Retime matching sound** enabled in the ramp editor to keep impacts in sync.

[Download the comparison files](https://github.com/bherbruck/ironshot/releases/download/retime-preview/retime-reference.zip) for the H.264 source, fonts and per-frame results. Across all 144 frames the mean RGB error was 0.727 out of 255 against Bloodshot on Vulkan. For a separate comparison with the same WebM plate, the live browser and native CLI averaged 0.980 out of 255. [Download the native film and assets](https://github.com/bherbruck/ironshot/releases/download/retime-preview/retime-film.zip) to reproduce the browser edit.

**[Try motion blur](https://bherbruck.github.io/ironshot/#shutter)** · [Compare sharp and blurred frames](docs/browser-shutter.md) · [Open the source project](examples/bloodshot/shutter.json) · [Download the project](https://github.com/bherbruck/ironshot/releases/download/guiding-preview/swipe.ironshot) · [Watch the swipe](https://github.com/bherbruck/ironshot/releases/download/guiding-preview/swipe.mp4) · [Compare with Bloodshot](https://bherbruck.github.io/ironshot/compare/#shutter/frame37)

At the **swipe** marker, choose **Shutter** and switch between one and 16 samples. The viewer uses a single sample while playing and restores the saved exposure on pause and export. The [seven-frame comparison](docs/browser-shutter.md#reproduce-the-comparison) covers the original H.264 media in Chrome, native Ironshot and Bloodshot 0.1.2.

**[Edit linked clips](https://bherbruck.github.io/ironshot/#motion)** · [How to edit a composition](docs/browser-compositions.md) · [Browser project](https://github.com/bherbruck/ironshot/releases/download/compositions-preview/motion.ironshot) · [Film and media ZIP](https://github.com/bherbruck/ironshot/releases/download/compositions-preview/linked-film.zip) · [Play the nested edit](https://bherbruck.github.io/ironshot/compare/#motion/play) · [Compare with Bloodshot](https://bherbruck.github.io/ironshot/compare/#motion/frame138) · [Portable motion project](https://github.com/bherbruck/ironshot/releases/download/compositions-preview/ironshot-motion.zip)

The [144-frame edit](examples/bloodshot/motion.json) combines three linked 24 fps projects on a 30000/1001 fps timeline. Choose **Edit composition** on a card, make a change and return with **← Film**. Every shot using that child picks up the change.

Across [all 144 frames](web/tests/motion-results.md), mean RGB error against Bloodshot 0.1.2 was 0.30 levels out of 255 for the Windows CLI and 0.65 for Chrome. A [slanted card edge](https://bherbruck.github.io/ironshot/compare/#motion/frame138) had a single-channel error of 153. The browser and offline viewer exported identical PNGs on the test machine.

**[Watch the 216-frame edit](https://github.com/bherbruck/ironshot/releases/download/volume-preview/showcase.mp4)** · [Download its portable project](https://github.com/bherbruck/ironshot/releases/download/volume-preview/ironshot-edit.zip) · [See supported Bloodshot v1 fields](docs/bloodshot.md)

The native CLI can [create a project](docs/project-init.md), [apply edits and undo them](docs/project-ops.md), then render a [subset of Bloodshot v1](docs/bloodshot.md) including [transform curves](docs/plate-transform.md), [clip effects](docs/bloodshot-effects.md) and [blend modes](docs/blend-modes.md). Install FFmpeg and ffprobe to try the examples. The desktop archives include the examples in `bloodshot/`. The [browser](docs/browser.md#open-a-bloodshot-v1-edit) opens `edit.json` with its two videos and PNG. Open `coating.json` together with `coated.mp4` in the browser, or use the [built-in title demo](https://bherbruck.github.io/ironshot/#titles). For `motion.json`, [select all seven files](docs/browser-compositions.md#open-the-source-files) together.

For motion graphics, combine [text and type on a path](docs/bloodshot-text.md), [SVG](docs/project-svg.md), [captions](docs/project-captions.md), [gradients and shapes](docs/bloodshot-generators.md), [groups and mattes](docs/groups.md), [speed ramps](docs/ramps.md) and [audio automation](docs/v1-audio.md).

```sh
ironshot project render examples/bloodshot/motion.json -o motion.mp4
ironshot project inspect examples/bloodshot/edit.json --at @finish
ironshot project render examples/bloodshot/edit.json -o reel.mp4
ironshot project package examples/bloodshot/edit.json -o bundle
ironshot project verify-package bundle
ironshot topology examples/coupling.glb --clip 0 --time 1
```

Explore [opaque OpenPBR finishes](docs/openpbr.md), [mesh inspection](docs/mesh-inspection.md), [deformable tracking](docs/surface-tracks.md), [rotating collision sweeps](docs/rigid.md) and [HDR plates](docs/browser.md). See the [parity checklist](docs/parity.md) for limitations and reproducible checks.

**[Relight the GPU render](https://bherbruck.github.io/ironshot/compare/assembly/)** · [Watch the lighting edit](https://github.com/bherbruck/ironshot/releases/download/assembly-preview/assembly.mp4) · [Source EXR](https://github.com/bherbruck/ironshot/releases/download/assembly-preview/assembly.exr) · [Film JSON](https://github.com/bherbruck/ironshot/releases/download/assembly-preview/assembly-mix.json)

Choose **Material** and click a chrome ball to isolate the whole set. Tint the rim light, export a transparent PNG or [animate the lamp gains](docs/film.md#relight-an-exr). The four-second example uses a single 1,024-sample frame. Download the EXR and film JSON into the same directory to rebuild it.

```sh
ironshot --project assembly-mix.json --width 960 --height 540 -o assembly.mp4
```

The [CPU example](https://bherbruck.github.io/ironshot/compare/relight/) and [two-track GLB edit](https://github.com/bherbruck/ironshot/releases/download/relight-preview/finishes.zip) remain available. Open the extracted JSON and GLB together in the browser studio. In **Sequence**, use **Audio** to add local WAV clips, edit fades, automate gain or pan and export WebM with Opus sound. A saved project embeds the complete WAV files.

[![Exploded bearing rendered on the GPU at 128 samples per pixel](docs/studio.png)](https://bherbruck.github.io/ironshot/)

[Watch the four-second animation](https://github.com/bherbruck/ironshot/raw/main/docs/bearing.mp4) · [Render this shot](docs/studio.md) · [Raster preview GIF](docs/bearing.gif)

The example builds both races, the bronze cage, steel balls and fasteners procedurally. Frame 0 shows the exploded assembly. Frame 48 of the default 96-frame loop shows the bearing seated. [Full-resolution raster preview](docs/bearing.png) · [Demo source](src/demo.rs) · [SolidCraft adapter](integration/solidcraft.rs)

[Parity checklist](docs/parity.md) · [Render a Blender file](docs/blend.md) · [Check frames](docs/verification.md) · [Character animation](examples/character.rs)

[See a moving collar collision](https://github.com/bherbruck/ironshot/releases/download/assembly-preview/collar.gif) · [Inspect CPU fibre scattering](https://github.com/bherbruck/ironshot/releases/download/assembly-preview/fiber.png) · [Fit a lens](docs/reconstruction.md) · [Remesh an open sheet](docs/remeshing.md)

To compare the browser and native audio mixers on the same timed noise fixture, install FFmpeg and run `node web/tests/sound-roundtrip.mjs path/to/ironshot`. The test covers overlaps, panning, gain, fades and reverse playback at 24, 29 and 30 fps.

[Watch Airflow](https://github.com/bherbruck/ironshot/releases/download/coverage-preview/airflow.mp4) or [download the editable project](https://github.com/bherbruck/ironshot/releases/download/coverage-preview/airflow.zip). Extract it and open both files together in the browser. The camera moves across a cutout grille and overlapping translucent filters while the rotor pauses. The [film guide](docs/film.md) shows how to rebuild the model and render the same edit from the CLI.

[CPU transparency](docs/transparency.md) · [Tracing through layers](docs/trace-alpha.md) · [GPU coverage](docs/gpu-alpha.md) · [Strand dynamics](docs/hair.md) · [3D reconstruction](docs/reconstruction.md) · [Adaptive remeshing](docs/remeshing.md) · [Cloth contact](docs/mesh-contact.md) · [Dialogue timing](docs/dialogue.md)

Try [hardware ray queries](docs/ray-query.md) on supported native devices. Vulkan and DirectX 12 have been tested on an RTX 4090. Use the [offline catalog](docs/catalog.md) to search by Rust name or workflow, such as `ironshot catalog Camera::fit`. For models with their own cameras, choose a [glTF scene and lens](docs/import.md) or follow an animation clip.

## Animation and lighting

[![Procedural maple, lake and branching lightning from the Rust example](docs/storm.png)](examples/nature.rs)

[Watch the 48-frame storm](https://github.com/bherbruck/ironshot/releases/download/lighting-preview/ironshot-storm.gif) · [Animate trees and arcs](docs/nature.md) · [Simulate shallow water](docs/water.md) · [Sculpt sparse fields](docs/sparse.md)

Use [emissive meshes](docs/gpu-lights.md) to light a shot on the GPU. Both path tracers support [glass dispersion](docs/dispersion.md). Use [CPU and GPU path guiding](docs/guiding.md) for difficult indirect light and [multilayer EXR](docs/passes.md) for object mattes, motion vectors and custom passes. Read the [glTF material notes](docs/import.md) for transfer limits. For longer edits, [partition and resume a render](docs/batch.md) or [mix and measure audio](docs/audio.md).

[![Standard and guided GPU renders of a relief with reflected light](docs/guided-bounce.png)](docs/guiding.md#use-guiding-on-a-gpu)

Both halves use 32 samples per pixel. In [this indirect-light test](docs/guiding.md#a-difficult-indirect-light-scene), guiding reduced linear RGB error by 26.2%. The first render took longer to train the guide. Choose **Studio → Camera & light paths → Path guiding** in WebGPU mode to try it. [Download a guided browser project](https://github.com/bherbruck/ironshot/releases/download/guiding-preview/guided-bearing.ironshot).

[Compare seven animated poses with Cycles](https://bherbruck.github.io/ironshot/compare/#sweep/frame26/guided) or [inspect the measurements](docs/compare/coupling-motion.md). On the metallic F6 assembly, guiding gave a slightly higher mean error than ordinary ray queries.

Explore [animated shaders](examples/animated_shader.rs), [rigid-body collision detection](docs/rigid.md) and [pressure-projected liquid](docs/liquid.md) in Rust.

Explore [additive lighting passes](docs/lighting-passes.md), [scene-linear compositing](docs/compositing.md), [nested CAD profiles](docs/profiles.md), [joint limits](docs/rigging.md) and [moving smoke boundaries](docs/smoke.md).

## Open in a browser

[Open the viewer](https://bherbruck.github.io/ironshot/) and drop in the [three-shot gimbal project](https://github.com/bherbruck/ironshot/releases/download/sequence-preview/ironshot-gimbal.ironshot). Choose **Sequence** to trim shots, change speed, reorder the edit or add transitions.

[Download a sample project](https://github.com/bherbruck/ironshot/releases/download/passes-preview/ironshot-bearing.ironshot) and drop it into the viewer. **Studio → Save project** keeps the model, camera keys and settings together in one file.

Download [the single-file viewer](dist/ironshot.html) and open it locally. Play the exploded bearing, planetary gears or F6 coupling, drop in a model, select an animation clip, orbit, scrub the timeline, select individual parts, change finishes and export PNGs, animated GIFs or seekable WebM movies. Pause to path trace with WebGPU. Change the material, load an HDR environment or adjust the exposure in Studio. Both WebGPU and the CPU raster fallback run offline. [Browser controls, build and embedding](docs/browser.md)

## Cut a short film

[Watch the GPU render](https://github.com/bherbruck/ironshot/releases/download/quality-preview/ironshot-film.mp4) · [Download the Windows CLI](https://github.com/bherbruck/ironshot/releases/download/cad-preview/ironshot-windows-x64.zip) · [Film guide](docs/film.md) · [Reproduce a sequence on Windows and Linux](docs/replay.md)

The [example edit](examples/showreel.json) includes three shots, a dissolve, a hard cut and a retimed camera move. It runs without model downloads. Render a still at the transition, then encode the sequence with FFmpeg.

```sh
ironshot --project examples/showreel.json --at 34 -o cut.png
ironshot --project examples/showreel.json --gpu --trace 96 --bounces 6 --denoise --vignette 0.23 --width 1280 --height 720 -o film.mp4
```

## Finish a shot in Cycles

[Compare the glass dial](https://bherbruck.github.io/ironshot/compare/#glass/query) with the Cycles reference. Choose **Difference ×8** to see the remaining errors in the rim and highlights. [Measurements and exact commands](docs/compare/glass.md) include both Vulkan ray queries and GPU compute.

Preview and render directly in Rust, or send the same shot through a locally installed Blender 4.2+ using `--cycles`. Use `--cycles --gpu` for supported compute devices. Export an editable, packed snapshot with `-o assembly.blend` or geometry and PBR textures with `-o assembly.glb`. Add `--bake-motion` to include editable rigid part animation. Blender is optional and runs separately from Ironshot. [Setup, matched renders and limitations](docs/cycles.md)

## Run with Docker

The [GHCR package](https://github.com/bherbruck/ironshot/pkgs/container/ironshot) includes the browser viewer, GPU-enabled Linux x86-64 CLI and FFmpeg.

```sh
docker pull ghcr.io/bherbruck/ironshot:latest
docker run --rm -p 127.0.0.1:8080:8080 ghcr.io/bherbruck/ironshot:latest
```

Open [localhost:8080](http://localhost:8080). Models stay in your browser. WebGPU runs on the client and needs localhost or HTTPS. The viewer falls back to CPU rendering.

Pass CLI arguments to render directly. Mount your working directory at `/data`. On Linux, use your own UID and GID so the CLI can write to your directory.

```sh
docker run --rm --user "$(id -u):$(id -g)" -v "$PWD:/data" ghcr.io/bherbruck/ironshot:latest -o bearing.png
docker run --rm --user "$(id -u):$(id -g)" -v "$PWD:/data" ghcr.io/bherbruck/ironshot:latest part.stl --z-up -o turntable.gif --frames 48
docker run --rm --user "$(id -u):$(id -g)" -v "$PWD:/data" ghcr.io/bherbruck/ironshot:latest /usr/share/doc/ironshot/coupling.glb --clip 0 --gltf-camera 0 --frames 144 --at 26 -o coupling.png
```

The image includes the animated GLB. Convert [trusted STEP assemblies](docs/step.md) on a host with the optional Open CASCADE worker before rendering in this image.

On PowerShell with Docker Desktop, use `-v "${PWD}:/data"` and omit `--user`. CPU rendering works without a GPU. For native NVIDIA Vulkan rendering on Linux with NVIDIA Container Toolkit and a compatible host driver, add `--gpus all -e NVIDIA_DRIVER_CAPABILITIES=graphics,utility,compute` **before** the image name and `--gpu` **after** it. The image includes the Vulkan loader. Device access and vendor drivers come from the host.

[GitHub Actions](.github/workflows/container.yml) publishes `latest` from main, `sha-<full-commit>` for each build and version tags like `v0.1.0` on matching Git tags. To build and test locally, run `docker build -t ironshot:local .` and `bash container/smoke.sh ironshot:local` on Linux. The image serves the checked-in viewer. When changing browser code, [rebuild the viewer](docs/browser.md) and update `dist/ironshot.html` before pushing.

## Run the desktop CLI

The [binary release](https://github.com/bherbruck/ironshot/releases/tag/cad-preview) includes an animated GLB and its STEP source. Extract the archive and run `./ironshot coupling.glb --clip 0 --gltf-camera 0 --frames 144 --at 26 -o coupling.png` in its directory. Linux x64 requires glibc 2.39 or newer. [Importing a STEP model](docs/step.md) needs a separate Python environment with cadquery-ocp. No CAD setup is needed to render the GLB.

The checkout pins Rust 1.100.0. Cargo builds the library and CLI without a Blood toolchain, GPU SDK or external encoder.

```sh
cargo run --release --locked -- -o bearing.png --scale 2
cargo run --release --locked --features gpu -- --gpu -o preview.png --width 1920 --height 1080
cargo run --release --locked -- -o assembly.gif --frames 96 --fps 24 --width 800 --height 450 --scale 2 --shutter 2
cargo run --release --locked --features gpu -- --gpu --trace 64 --studio strip --denoise -o studio.png
cargo run --release --locked -- --trace 64 --adaptive --transparent -o bearing.exr
cargo run --release --locked --features gpu -- assembly.glb --clip 0 --gpu --trace 16 --temporal -o motion.mp4
cargo run --release --locked -- bracket.stl --z-up --ortho -o frames --frames 120 --fps 30
cargo run --release --locked -- assembly.glb -o picked.png --pick 480 270 --outline 1
```

Omit the input to use the bearing. By default the camera orbits an imported model. Set `--clip N` for a zero-based glTF animation clip. Use `--z-up` for Z-up coordinates. PNG and EXR write a single frame. MP4 (H.264 or `--hevc`) and MOV (ProRes) require FFmpeg on PATH. GIF loops and supports 1–50 fps. A directory without a file extension receives numbered PNGs starting at `--at`. Existing files with matching names are overwritten. Use `--help` for all controls.

## Choose a backend

[Renderer](src/renderer.rs) provides one interface for CPU rasterization, GPU rasterization, CPU and GPU path tracing and external implementations. See [standalone and embedded rendering](docs/backends.md) for the [independent Rust example](examples/standalone.rs), feature flags, host-owned textures and a custom backend.

With the optional `gpu` feature, `GpuRenderer::headless()` creates its own device. `GpuRenderer::from_device` shares a host's wgpu device and queue. Its `encode` method records into an application-owned texture without copying the frame to the CPU. GPU rendering supports the raster lighting model, including studio reflections, clearcoat and AgX.

| Task | CLI | Rust backend |
|---|---|---|
| Desktop preview with texture maps | default | `Rasterizer` |
| Interactive assembly playback | `--gpu` | `gpu::GpuRenderer` |
| Adaptive tracing, HDRI sampling and edge bevels | `--trace 128 --adaptive` | `PathTracer` |
| Blender Cycles, native hosts | `--cycles --trace 128` | `cycles::Cycles` |
| Progressive compute tracing | `--gpu --trace 128` | `gpu::trace::GpuPathTracer` |

[Studio guide](docs/studio.md) covers lighting, materials, denoising, transparent shadows, video output and backend differences.

All built-in backends produce RGBA8, projected depth, instance IDs and source face labels. `Frame::enable_linear` adds a pre-grade RGB buffer. `Exposure` averages spatial samples and shutter taps there before applying the output grade. The camera supports perspective and orthographic projection. A finite lens aperture affects the tracer.

## Use as a library

Add this dependency to the host manifest. For a reproducible host build, pin the desired Git revision in Cargo.lock.

```toml
[dependencies]
ironshot = { git = "https://github.com/bherbruck/ironshot.git", default-features = false }
```

The core depends on glam, Rayon and thiserror. Enable the optional `import` feature to load models. The default `cli` feature includes import and image encoding.

### SolidCraft integration

[The host module](integration/solidcraft.rs) accepts [SolidCraft display meshes](https://github.com/tangency-labs/solidcraft/blob/e7d9c39e000421560aa2a4dadfcdb868bf3bb629/solidcore/crates/cad-mesh/src/lib.rs). It was compiled and exercised separately with that revision's cad-mesh and cad-values sources. It has no dependency on a running application. Add the module to a host with `cad-mesh` in scope. The live SolidCraft app is unchanged.

1. Choose a shared `CadSpace` with `UpAxis::Z` and an origin near the assembly. The conversion subtracts the origin in f64, rotates (x, y, z) to (x, z, −y) and keeps millimetres.
2. Pass each tessellation through `display_mesh` once. Share repeated parts using `Arc<Mesh>`. Store the ID returned by `Scene::push` alongside the host's body or occurrence key.
3. At each exposure, update instance transforms in renderer coordinates. Keep the same frame allocation and renderer for each viewport. Upload `frame.rgba()` as tightly packed sRGB, top row first.
4. Read `frame.pick(x, y)` for the instance and original `tri_face` label. Use `space.model_point(frame.world_at(&camera, x, y)?)` for a display-space hit in model coordinates. Perform precision measurements in the CAD kernel.

See [the tested viewport flow](tests/viewport.rs) for face labels, large coordinates and seeking. A minimal in-memory render follows.

```rust
use ironshot::{Camera, Frame, Instance, Material, Rasterizer, Scene, geometry, glam::Vec3};

fn preview() -> Result<Frame, Box<dyn std::error::Error>> {
    let mut scene = Scene::default();
    let mesh = geometry::cuboid(Vec3::new(40., 8., 16.))?;
    let id = scene.push(Instance::new(mesh, Material::srgb([66, 120, 160])));
    scene.validate()?;
    let mut frame = Frame::new(960, 540)?;
    let (lo, hi) = scene.bounds().ok_or("empty assembly")?;
    let camera = Camera::fit(lo, hi, frame.aspect()).orthographic();
    Rasterizer::default().render(&scene, &camera, &mut frame);
    frame.outline(id, [255, 159, 45, 255]);
    Ok(frame)
}
```

## Coverage and limits

The starting point is Anomaly's MIT-licensed [Bloodshot, revision b3410cf](https://github.com/anomalyco/bloodshot/commit/b3410cf13dd76f8be7ca1764714662fd9fe2e0d2). The [original MIT notice](LICENSE) is retained. This is a partial port with new Rust APIs. Blood programs require the original toolchain. Agreement with Bloodshot on Metal remains unverified. The [LTC sheen data notice](src/trace/openpbr/LTC-LICENSE.txt) covers the Apache-2.0 lookup table used for OpenPBR fuzz.

| Upstream area | Rust implementation |
|---|---|
| core/time and core/anim | [Rational timing, keyframe channels, Bézier motion paths, quaternion interpolation and shutter kernels](src/animation.rs) |
| scene and camera | [Immutable indexed assets and instances](src/scene.rs), [camera framing, orbit, crane, lens and unprojection](src/camera.rs), [point and planar tracking, corner pins and pose recovery](src/tracking.rs) |
| geometry/mesh | [Lathe, extrusion, loft, sweep and primitives](src/geometry.rs). [Concave caps, through-holes and profile bevels](examples/profiles.rs) use constrained triangulation. |
| geometry and procedural modeling | [Loop subdivision and displacement](src/geometry/refine.rs), [strand meshes](src/geometry/strands.rs), [signed distance fields, booleans and meshing](src/geometry/sdf.rs) |
| geometry/io | [OBJ, STL and glTF 2.0 triangle lists](src/import.rs), [PNG/JPEG PBR maps](src/texture.rs) and [glTF clips with skins and morph targets](src/import/motion.rs), [GLB export](src/export.rs). OBJ expects convex faces. |
| trace and grading | [CPU](src/trace.rs) and [GPU](src/gpu/trace.rs) path tracing, [materials](src/shading/material.rs), [procedural texture graphs](src/nodes.rs), [HDR and area lights](src/shading/environment.rs), [denoising](src/denoise.rs), [LUTs and effects](src/post.rs) |
| rigging and simulation | [Skeletons, joint tracks and weighted skinning](src/animation/rig.rs), [particles, springs, cloth and contact planes](src/simulation.rs), [rigid bodies](src/rigid.rs), [liquid pours](src/fluid.rs), [convex fracture](src/fracture.rs), [strand dynamics](src/hair.rs) and [smoke and fire](src/smoke.rs) |
| film tools | [JSON edits](docs/film.md), [vector compositing and multilingual titles](src/compositor.rs), [plates](docs/plates.md), [timed sound strips](docs/film.md#place-audio-on-the-timeline), [stereo mastering](src/master.rs) |
| editing and output | [Layer compositing and mattes](src/film.rs), [timeline and stereo PCM mixing](src/edit.rs), [PNG, EXR, GIF and video](src/output.rs) |
| CAD additions | [Native STEP import](docs/step.md), [raster preview](src/raster.rs), [coordinate conversion](src/cad.rs), [picking and outlines](src/frame.rs), [product lighting](src/product.rs) |

See [feature boundaries](docs/studio.md#scope) for the differences from a full film pipeline. Picking uses a center sample. At even supersampling factors the nearest lower-right subpixel supplies the face and depth. Exact repeatability is tested within a build. Floating-point results can vary across targets.

## Verify and measure

```sh
cargo fmt --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --release --locked
cargo test --release --locked --no-default-features
# For GPU, Blender, STEP and media tests see prerequisites in docs/parity.md
cargo test --release --locked --all-features -- --include-ignored --test-threads=1
cargo run --release --locked --features gpu -- --gpu --bench --frames 96 --width 1920 --height 1080
cargo run --release --locked -- --bench --frames 96 --width 1920 --height 1080
```

With [Playwright installed](docs/browser.md), run `node web/tests/relight.mjs path/to/ironshot` to render a grouped EXR, open the generated mixer offline, export two grades and compare them with the same mixes rendered natively.

### Fast preview measurements

These are single runs of the [Windows x64 relighting preview](https://github.com/bherbruck/ironshot/releases/tag/relight-preview) on a Ryzen 7 7800X3D with 16 logical processors and an RTX 4090 using Vulkan. Each row covers 96 poses at one spatial and temporal sample. The bearing has 56 instances. The fan has two overlapping translucent filters and a grille with masked openings.

| Assembly | Resolution | CPU ms/frame | GPU ms/frame |
| --- | ---: | ---: | ---: |
| Bearing | 960 × 540 | 10.74 | 1.65 |
| Bearing | 1920 × 1080 | 22.24 | 4.93 |
| Fan | 810 × 540 | 8.46 | 1.54 |
| Fan | 1620 × 1080 | 28.06 | 5.14 |

For the fan, use `ironshot cutouts.glb --clip 0 --gltf-camera 0 --gpu --bench --frames 96 --width 1620 --height 1080`. Omit `--gpu` for the CPU. Timings include animation, rasterization and synchronous GPU readback where applicable. They exclude device initialization, scene loading, file encoding and viewport upload. Large CAD assemblies and interactive host applications need their own measurements.
