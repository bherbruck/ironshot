# Standalone and embedded rendering

[Run the example](../examples/standalone.rs) with either command. It generates and animates a brass cam entirely in memory. No application, assets or window system are required.

```sh
cargo run --release --no-default-features --example standalone
cargo run --release --no-default-features --features gpu --example standalone -- --gpu
```

## A CPU-readable frame

Use this interface for files, thumbnails or other consumers that need pixels in host memory. The caller owns the scene and the frame. Keep the renderer alive across frames to reuse resources.

```rust
use ironshot::{Camera, Frame, RenderError, Renderer, Scene};

fn draw(backend: &mut dyn Renderer, scene: &Scene, camera: &Camera,
        output: &mut Frame) -> Result<(), RenderError> {
    backend.render_frame(scene, camera, output)
}
```

Use `Rasterizer` or `PathTracer` directly on the CPU. The `gpu` feature adds `gpu::GpuRenderer::headless()?` for rasterization and `gpu::trace::GpuPathTracer::headless(32, 4)?` for 32 paths per pixel and four bounces. Headless initialization selects a high-performance adapter and reports failures to the caller. In the CLI, `--gpu` selects the device and `--trace N` selects the algorithm.

The GPU rasterizer uses a single staging buffer for color, half-float radiance, picking keys and depth. Budget 24 bytes per pixel plus row alignment for staging alone. Calling `render_frame` submits commands and waits for readback. This is useful for exports. An interactive viewport can stay on the GPU.

## A host-owned GPU texture

Enable `gpu` without enabling `cli`. The host and renderer must resolve to the same wgpu 30 package and source. Use the re-export at `ironshot::gpu::wgpu` or unify the dependency in the host workspace. Keep any workspace-level wgpu patch at the application root.

```rust
use ironshot::{Camera, RenderError, Scene, gpu::{GpuRenderer, wgpu}};

fn record(renderer: &mut GpuRenderer, encoder: &mut wgpu::CommandEncoder,
          scene: &Scene, camera: &Camera, target: &wgpu::Texture)
          -> Result<(), RenderError> {
    renderer.encode(encoder, scene, camera, target)
}
```

1. Construct `GpuRenderer::from_device(device.clone(), queue.clone())?` once per viewport. These are shared handles to the host device.
2. Create a 2D `gpu::COLOR` (RGBA8 sRGB) texture on that same device, with a single mip level, layer and sample. Include `RENDER_ATTACHMENT | TEXTURE_BINDING` to sample it in a later pass. A BGRA swap chain can composite this texture in the host's final pass.
3. Record the preview with `encode`. The host owns submission and presentation. This path creates neither a staging buffer nor a CPU image.
4. Access `picking_texture()` (RG32Uint instance and face), `depth_texture()` (Depth32Float), and `linear_texture()` (RGBA16Float) after encoding. Copy or consume those attachments before the next encode, which may reuse them. Each pass snapshots camera and object data, so multiple poses can share a command buffer.

Only visible meshes remain resident. Instances holding the same `Arc<Mesh>` reuse the vertex buffer. Adjacent occurrences of one asset share a draw. Animated poses update the transform and material data. The pipeline expands triangles on initial upload to retain face labels and flat normals. Each triangle costs 84 bytes in GPU vertex storage. The preview uses a separate storage buffer for unique RGBA8 images, descriptors and texture attributes. Textured vertices add 8 bytes each for UVs or 24 bytes with tangents. Instances share these uploads.

## Progressive tracing

With the CPU tracer, keep one acceleration cache per animated scene. Repeated assets share a mesh tree. For rigid animation the upper tree can be refitted. Keep the prepared scene for as long as only the camera changes.

```rust
use ironshot::{Camera, Frame, PathTracer, Scene, trace::Bvh};

fn refine(bvh: &mut Bvh, scene: &Scene, camera: &Camera, frame: &mut Frame) {
    let tracer = PathTracer::default();
    let prepared = tracer.prepare_cached(scene, bvh);
    let mut passes = prepared.progressive(camera, frame);
    for _ in 0..8 {
        passes.advance(frame, 4);
        // Present the latest frame here.
    }
}
```

For native GPU readback, call `GpuPathTracer::render_progressive` repeatedly. For a host renderer, construct the tracer with `from_device_async` and submit each `encode` in order. The tracer maintains one accumulation buffer per viewport. Changing the scene, camera, resolution, seed or bounce count resets the image. Call `reset` explicitly if you discard a recorded pass. The GPU backend builds a world-space tree on the CPU and reuses it across camera changes. It uses WGSL compute for traversal on both native and browser devices.

[Studio examples and backend differences](studio.md) · [GPU tracer reference](../src/gpu/trace.rs)

## Another renderer

Implement [Renderer](../src/renderer.rs) in your own crate. Use `frame.planes_mut()` to fill all requested planes, or `frame.replace_rgba(bytes)?` for an sRGB-only image. The latter clears picks and decodes display RGB into the optional linear buffer. Supply true scene radiance via the planes for HDR or shutter accumulation. Use `RenderError::Backend` to preserve a backend-specific error.

The [renderer tests](../tests/renderer.rs) exercise a third-party implementation. The [GPU tests](../tests/gpu.rs) check CPU agreement on interior pixels and multi-view command recording. Small differences near edges, highlights and half-float limits are expected.

## GPU exports and repeatability

For native headless rendering, `WGPU_BACKEND=vulkan` or `WGPU_BACKEND=dx12` selects an API when supported by the driver. On Windows, DirectX 12 tracing needs the modern shader compiler. Make `dxcompiler.dll` and `dxil.dll` from the Windows SDK available on PATH and set `WGPU_DX12_COMPILER=dxc`. Vulkan is the tested default on the development RTX 4090. Hosts may supply an existing device instead.

The compute tracer divides large outputs into horizontal bands of workgroups. Each invocation owns the sample sum for one pixel for up to 128 paths. For larger requests it accumulates in chunks. This avoids repeatedly loading and storing a pixel across dozens of four-path dispatches during a typical final render. The GPU test `repeated_banded_frames_are_identical` checks a non-aligned viewport across repeated frames. Use a fixed seed and identical device, driver and render settings when comparing results. Temporal denoising intentionally depends on preceding frames. Different backends and progressive sample schedules can round differently.

### Measuring frame differences

The Windows RTX 4090 release check rendered the dissolve at frame 34 both independently and in a six-frame segment. Both PNGs had the same SHA-256 digest. The full four-second movie also matched a separate still at frame 34 before video compression at 32 samples. For a local comparison, run the following in PowerShell.

```powershell
$shot = @("--project","examples/showreel.json","--gpu","--trace","96","--bounces","6","--denoise","--vignette","0.23","--width","1280","--height","720")
ironshot @shot --at 34 -o still.png
ironshot @shot --at 30 --limit 6 -o sequence
Get-FileHash still.png,sequence/f000034.png
```

A separate 100-frame test locked both camera and object pose. The quality preview returned 95 identical PNGs and five slightly different frames on Vulkan. A diagnostic found differences in the generated camera directions despite identical CPU inputs. Ironshot now passes the rounded reciprocal of each viewport dimension to the shader. The integrated Vulkan run matched all 100 PNGs byte-for-byte. An additional 200-frame hold also matched throughout. CPU and DX12 with DXC returned 100 matching frames in control runs. For exact reuse, preserve your rendered frames. Run expensive exports sequentially on a shared GPU. A stress test with several heavy workloads reset the driver during development.

```json
{"tracks":[[{"start":0,"end":100,"studio":"strip","orbit":[-20,-20],"keys":[[0,0.22],[100,0.22]]}]]}
```

Save that project as `frozen.json` and use a fresh output directory.

```powershell
ironshot --project frozen.json --width 640 --height 360 --gpu --trace 96 --bounces 6 --denoise -o frozen
Get-ChildItem frozen/*.png | Get-FileHash | Group-Object Hash | Select-Object Count, Name
```
