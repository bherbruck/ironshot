# Ironshot

Ironshot is a standalone rendering and animation engine built in Rust. It runs in the browser, on the command line, or inside a host application. Build a scene once and render any frame independently on the CPU or GPU. The SolidCraft adapter is optional.

[![Animated exploded thrust bearing rendered by this crate](docs/bearing.gif)](docs/bearing.png)

The example builds both races, the bronze cage, steel balls and fasteners procedurally. Frame 0 shows the exploded assembly. Frame 48 of the default 96-frame loop shows the bearing seated. [Full-resolution raster preview](docs/bearing.png) · [Demo source](src/demo.rs) · [SolidCraft adapter](integration/solidcraft.rs)

## Open in a browser

Download [the single-file viewer](dist/ironshot.html) and open it locally. Play the exploded bearing or planetary gears, drop in a model, orbit, scrub the timeline and export PNGs. WebGPU and the CPU fallback both run offline. [Browser controls, build and embedding](docs/browser.md)

## Run with Docker

The private [GHCR package](https://github.com/users/bherbruck/packages/container/package/ironshot) includes both the browser viewer and the GPU-enabled Linux x86-64 CLI. Sign in with a GitHub account that has package access. At the Docker password prompt use a classic personal access token with `read:packages`.

```sh
docker login ghcr.io -u YOUR_GITHUB_USERNAME
docker pull ghcr.io/bherbruck/ironshot:latest
docker run --rm -p 127.0.0.1:8080:8080 ghcr.io/bherbruck/ironshot:latest
```

Open [localhost:8080](http://localhost:8080). Models stay in your browser. WebGPU runs on the client and needs localhost or HTTPS. The viewer falls back to CPU rendering.

Pass CLI arguments to render directly. Mount your working directory at `/data`. On Linux, use your own UID and GID so the CLI can write to your directory.

```sh
docker run --rm --user "$(id -u):$(id -g)" -v "$PWD:/data" ghcr.io/bherbruck/ironshot:latest -o bearing.png
docker run --rm --user "$(id -u):$(id -g)" -v "$PWD:/data" ghcr.io/bherbruck/ironshot:latest part.stl --z-up -o turntable.gif --frames 48
```

On PowerShell with Docker Desktop, use `-v "${PWD}:/data"` and omit `--user`. CPU rendering works without a GPU. For native NVIDIA Vulkan rendering on Linux with NVIDIA Container Toolkit and a compatible host driver, add `--gpus all -e NVIDIA_DRIVER_CAPABILITIES=graphics,utility,compute` **before** the image name and `--gpu` **after** it. The image includes the Vulkan loader. Device access and vendor drivers come from the host.

[GitHub Actions](.github/workflows/container.yml) publishes `latest` from main, `sha-<full-commit>` for each build and version tags like `v0.1.0` on matching Git tags. To build and test locally, run `docker build -t ironshot:local .` and `bash container/smoke.sh ironshot:local` on Linux. The image serves the checked-in viewer. When changing browser code, [rebuild the viewer](docs/browser.md) and update `dist/ironshot.html` before pushing.

## Run the desktop CLI

The checkout pins Rust 1.100.0. Cargo builds the library and CLI without a Blood toolchain, GPU SDK or external encoder.

```sh
cargo run --release --locked -- -o bearing.png --scale 2
cargo run --release --locked --features gpu -- --gpu -o preview.png --width 1920 --height 1080
cargo run --release --locked -- -o assembly.gif --frames 96 --fps 24 --width 800 --height 450 --scale 2 --shutter 2
cargo run --release --locked -- -o assembled.png --at 48 --trace 64 --bounces 2
cargo run --release --locked -- bracket.stl --z-up --ortho -o frames --frames 120 --fps 30
cargo run --release --locked -- assembly.glb -o picked.png --pick 480 270 --outline 1
```

Omit the input to use the bearing. An imported model stays fixed while the camera orbits its bounds. Use `--z-up` for Z-up coordinates. PNG writes a single frame. GIF loops and supports 1–50 fps. A directory without a file extension receives numbered PNGs starting at `--at`. Existing files with matching names are overwritten. Use `--help` for all controls.

## Choose a backend

[Renderer](src/renderer.rs) provides one interface for CPU rasterization, CPU path tracing, GPU rasterization and external implementations. See [standalone and embedded rendering](docs/backends.md) for the [independent Rust example](examples/standalone.rs), feature flags, host-owned textures and a custom backend.

With the optional `gpu` feature, `GpuRenderer::headless()` creates its own device. `GpuRenderer::from_device` shares a host's wgpu device and queue. Its `encode` method records into an application-owned texture without copying the frame to the CPU. GPU rendering supports the raster lighting model, including studio reflections, clearcoat and AgX.

| | Rasterizer / GpuRenderer | PathTracer |
|---|---|---|
| Best use | Scrubbing, camera movement, selection | Still renders, light and reflection checks |
| Visibility | Clipped triangles, depth buffer, CPU bands or GPU draw calls | World-space BVH, deterministic Sobol samples |
| Lighting | GGX direct light, ambient and studio reflections | Hard shadows, glossy and diffuse bounces, emissive surfaces |
| Reuse | Keep a rasterizer and frame per viewport | Use `prepare(&scene)` once for camera-only changes |

All built-in backends produce RGBA8, projected depth, instance IDs and source face labels. `Frame::enable_linear` adds a pre-grade RGB buffer. `Exposure` averages spatial samples and shutter taps there before applying the output grade. The camera supports perspective and orthographic projection. A finite lens aperture affects the tracer.

## Use as a library

Add this dependency to the host manifest. For a reproducible host build, pin the desired Git revision in Cargo.lock.

```toml
[dependencies]
ironshot = { git = "https://github.com/bherbruck/ironshot.git", default-features = false }
```

The core depends on glam, Rayon and thiserror. Enable the optional `import` feature to load models. The default `cli` feature includes import and image encoding. The repository is private, so a consuming build needs GitHub access.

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

The starting point is Anomaly's MIT-licensed [Bloodshot, revision b3410cf](https://github.com/anomalyco/bloodshot/commit/b3410cf13dd76f8be7ca1764714662fd9fe2e0d2). The [original MIT notice](LICENSE) is retained. This is a partial port with new Rust APIs. It does not run Blood programs or aim for pixel parity with the Metal renderer.

| Upstream area | Rust implementation |
|---|---|
| core/time and core/anim | [Rational timing, keyframe channels, Bézier motion paths, quaternion interpolation and shutter kernels](src/animation.rs) |
| scene and camera | [Immutable indexed assets and instances](src/scene.rs), [camera framing, orbit, crane, lens and unprojection](src/camera.rs) |
| geometry/mesh | [Lathe, extrusion, loft, sweep and primitives](src/geometry.rs). Extrusion accepts simple contours without holes. Loft and sweep caps assume convex profiles. |
| geometry/io | [Static glTF 2.0 and GLB triangle lists with PBR factors, OBJ and STL](src/import.rs). OBJ expects convex faces. Textures, alpha, morphs and imported animation clips are ignored. Skins and sparse accessors are rejected. |
| linux/trace and shading/grade | [CPU path tracing](src/trace.rs), [opaque GGX, clearcoat, studio lighting, AgX and AgX OCIO fits](src/shading.rs) |
| CAD additions | [CPU raster preview](src/raster.rs), [coordinate conversion](src/cad.rs), [picking and outlines](src/frame.rs) |

GPU path tracing, full OpenPBR, SDF modeling, physics, character animation, 2D compositing, audio, editing, EXR and video codecs remain outside this port. Picking uses a center sample. At even supersampling factors the nearest lower-right subpixel supplies the face and depth. Exact repeatability is tested within a build. Floating-point results can vary across targets.

## Verify and measure

```sh
cargo fmt --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --release --locked
cargo test --release --locked --no-default-features
# With a native GPU, include the hardware tests
cargo test --release --locked --all-features -- --include-ignored
cargo run --release --locked --features gpu -- --gpu --bench --frames 96 --width 1920 --height 1080
cargo run --release --locked -- --bench --frames 96 --width 1920 --height 1080
```

A local Windows x64 release run on a Ryzen 7 7800X3D with 16 logical processors averaged **17.10 ms/frame at 1920×1080** and **7.63 ms/frame at 960×540** across 96 poses of the 56-instance bearing. These are single-run CPU raster measurements with one spatial and temporal sample. They include animation and rendering and exclude scene creation, image encoding, file I/O and viewport upload. Large CAD assemblies need their own measurements.

On the same machine, the GPU rasterizer used an RTX 4090 via Vulkan and averaged **4.87 ms/frame at 1920×1080** and **1.54 ms/frame at 960×540** on the same 96 poses. This run includes synchronous frame readback and excludes device initialization and file encoding. A live application viewport has a different workload.
