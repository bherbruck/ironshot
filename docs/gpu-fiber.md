# GPU fibre scattering

Render the [braid example](../examples/fiber.rs) on the GPU using 32 paths
per pixel at 720 pixels wide.

```sh
cargo run --release --features gpu --example fiber -- braid.png 32 720 gpu
```

Use `ray-query` as the final argument to request experimental native hardware
traversal. The example reports whether the adapter used ray queries or the
compute fallback. Both paths run the same WGSL fibre integrator. Use `cpu`
to compare against the Rust implementation.

## Attach a model

The following native function expects a scene containing a tube or ribbon
created by `geometry::strands` or `Groom::mesh`. Pass its zero-based position
in `scene.instances`. The picking ID returned by `Scene::push` is separate.

```rust
use ironshot::{
    Camera, Frame, Renderer, Scene,
    gpu::trace::GpuPathTracer, hair::Fiber,
};

fn render(
    scene: &Scene, camera: &Camera, index: usize, frame: &mut Frame,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut tracer = GpuPathTracer::headless(32, 3)?;
    tracer.set_fiber(scene, index, Fiber::melanin(0.3, 0.7))?;
    tracer.render_frame(scene, camera, frame)?;
    Ok(())
}
```

Keep the tracer alive across animation frames. Replacing a guide mesh
or changing its transform rebuilds the affected strand data on the next
render. Binding a different model restarts progressive accumulation.
Calling `set_fiber` again with identical parameters preserves the sample
count. Call `clear_fibers()` before switching to a different instance order.
For a host that supplies its own device and queue, bind fibres before
`encode`. This also works with WebGPU compute traversal.

Set the underlying material's glass transmission to zero. Its emission
and alpha coverage remain active. The strand frame replaces the surface
normal map. Raster previews can use `Fiber::bundle_color()` for albedo.
The [material guide](hair.md#control-the-appearance) covers pigment,
optical depth, refractive index, roughness and tilt.

## Imported strands

Preserve the strand builder's vertex order and UVs. Each section occupies
one row of equal length. U increases from 0 to 1 across the row. A tube
duplicates its seam position at both ends. V increases from root to tip,
then resets to zero at the next guide. Triangle order and CAD face labels
can change. Welding seams, reordering the vertex rows or repacking UVs
can invalidate the binding. Ordinary meshes without this layout should
use a surface material.

The shader interpolates the root-to-tip tangent and measures signed
impact against the projected width of each transformed section. Transmission
skips the next wall only when it exits the same guide. Other guides and
embedded geometry can still cast shadows. The optical model assumes a
locally circular fibre. A ribbon represents one cylinder across its width.

## Energy and passes

Four terms describe reflection, transmission, one internal reflection
and the remaining internal paths. A continuation chooses a term by
luminance, samples the full sphere and evaluates the complete mixture
density. The projected response already includes the angular measure.
Multiple importance sampling combines these paths with HDR, area and
emissive mesh samples. For a tube, the competing light density includes
the distance crossed inside the fibre.

At the bounce limit, both tracers test whether the last scattered ray
can reach ambient or studio light. This keeps a dense lock from receiving
unoccluded sky light through neighbouring strands.

Native `render_lighting` records these contributions in one integration.
Paths leaving the first hit on the view side enter glossy passes. Paths
crossing the surface enter transmission passes. [Light groups](light-groups.md)
retain the source that supplied each contribution.

Run the CPU reference and GPU comparisons on a native adapter with

```sh
cargo test --release --features gpu --test gpu_fiber -- --include-ignored --test-threads=1
```

The comparisons cover transformed tubes and ribbons, neighbouring shadows,
alpha coverage, source attribution, clear-fibre energy in a uniform sky
and a close emitter checked against numerical integration.
