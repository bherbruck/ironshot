# Guide dynamics and fibre contacts

The CPU solver works in metres and seconds. Each guide starts at a pinned root. Every free point has unit mass. The solver preserves span lengths and resists changes in the authored curl. Air drag acts more strongly across a fibre than along it.

Run the desk lamp example with the default features.

```sh
cargo run --release --example groom -- lamp.gif
cargo run --release --example groom -- lamp.png 18
```

The lamp uses 56 tapered guides in eight locks, with animated airflow, contacts, clump constraints and a glowing tip on each fibre. It settles for one cycle before recording 64 frames at 25 fps. Selecting a still frame evaluates the same fixed animation steps as the GIF.

## Render a fibre material

The [interleaved braid example](../examples/fiber.rs) uses three locks
with different absorption spectra. The first number is samples per
pixel and the second is image width.

```sh
cargo run --release --example fiber -- braid.png 32 720
cargo run --release --features gpu --example fiber -- braid-gpu.png 32 720 gpu
```

Use the same `geometry::strands` or `Groom::mesh` output for preview and
final frames. Attach a `Fiber` to each strand instance on the prepared
CPU scene. The argument is the zero-based position in `scene.instances`.
The stable picking ID returned by `Scene::push` has a different meaning.

```rust
use ironshot::{
    Camera, Frame, Instance, Material, PathTracer, Scene,
    geometry::StrandOptions, glam::Vec3, hair::{Fiber, Groom},
};

fn render_lock(groom: &Groom, camera: &Camera, frame: &mut Frame)
    -> Result<(), Box<dyn std::error::Error>>
{
    let mut scene = Scene::default();
    let strand = Fiber::pigment(0.42, 0.75, Vec3::ONE, 0.3)?;
    let preview = Material {
        albedo: strand.bundle_color(),
        ..Material::default()
    };
    let index = scene.instances.len();
    scene.push(Instance::new(groom.mesh(StrandOptions::default())?, preview));
    scene.validate()?;
    let tracer = PathTracer { samples: 32, bounces: 3, seed: 9 };
    let shot = tracer.prepare(&scene).with_fiber(index, strand)?;
    shot.render(camera, frame);
    Ok(())
}
```

For animation, update the mesh from the current guide pose before
preparation. `prepare_cached` also supports `with_fiber`. Apply bindings
to each newly prepared shot. Multiple calls can assign different
materials to different instances. Each mesh can contain many guides.
Rebinding the same index replaces the previous settings. The
[GPU path tracer](gpu-fiber.md) keeps its bindings across renders.

### Control the appearance

| Control | Meaning |
| --- | --- |
| `absorption` | Linear RGB optical depth through a full diameter. A value of 1 leaves about 37% of that channel before interface losses. Zero gives a clear fibre. |
| `ior` | Relative refractive index from 1.01 to 3. The default is 1.55. |
| `longitudinal` | Width of the highlight along the fibre, 0.02 to 1. |
| `azimuthal` | Width around the cross section, 0.02 to 1. |
| `tilt` | Signed cuticle tilt in radians, −0.3 to +0.3. The default is 3 degrees. Reversing guide direction also reverses this effect. |

Use `Fiber::melanin(eumelanin, pheomelanin)` for nonnegative pigment
concentrations. `Fiber::pigment(load, redness, dye, azimuthal)` accepts
normalized pigment load, red pigment fraction and a linear RGB dye.
White dye leaves the pigment unchanged. To start from a bundle colour,
set the load to zero and use that colour as the dye. The reflectance fit
depends on azimuthal roughness. `bundle_color()` gives a corresponding
preview swatch.

### Scattering, sampling and passes

The model follows Bloodshot's CPU cylinder scattering and pigment
conventions. The optical depth here is per diameter, twice the
per-radius coefficient. Scattering combines surface reflection (R),
transmission (TT), one internal reflection (TRT) and the remaining
orders. Each term uses dielectric Fresnel factors and exponential
absorption along refracted chords. A spherical exponential supplies
longitudinal spread. The three resolved paths have wrapped, truncated
logistic azimuths. Higher orders use a uniform azimuth.

For a custom integrator, call `Fiber::scattering(tangent, view, h)` once
per intersection. Both directions point away from the hit, with the
tangent running from root to tip. The signed width coordinate `h` runs
from −1 to 1 along the normalized cross product of tangent and view.

- `evaluate(direction)` returns projected RGB and a PDF per steradian.
  Multiply by incident radiance directly. A surface cosine is already
  accounted for in the solid-angle measure.
- `sample(u)` takes four independent variates in [0, 1) and returns a
  unit direction, PDF and throughput multiplier. All four lobes
  contribute to the returned density.
- `albedo()` integrates the response over the full sphere. A colourless
  fibre without absorption returns one per channel. This is a
  single-intersection quantity, distinct from the bundle swatch.

The CPU and GPU tracers use the same kernel for direct lights and secondary
paths, including multiple importance sampling of area lights, emissive
triangles and HDR environments. Light groups keep their original source
assignments. At the first hit, outgoing paths on the view side enter
the glossy passes. Paths crossing the geometric surface enter the
transmission passes. The ten lighting passes still sum to beauty.

### Geometry and limits

- Preserve the original vertex rows and UVs from the strand builder.
  The UV rows identify each guide even if mesh exchange loses face
  labels. The tracer interpolates the root-to-tip axis and measures
  the projected span of each tube section. Ribbons approximate one
  cylinder across their width. They do not model a thick fibre bundle.
- A ray travelling through a tube skips the immediate exit wall of
  that guide once. Other guides still cast shadows and scatter light.
  More bounces improve light transport in dense locks. An individual
  cylinder's internal reflections count as one interaction.
- The underlying material supplies emission and alpha coverage. Leave
  its glass transmission at zero. Fibre scattering replaces GGX,
  coatings and subsurface response in both path tracers. Raster
  previews continue to use the underlying material.
- The cylinder model assumes local circular sections. Tight bends,
  intersecting guides, extreme nonuniform scaling and nearby lights
  comparable in size to a fibre can expose this approximation.
  Dedicated photon caustics and directional guiding are bypassed at
  fibre interactions. Other surfaces retain those features.

## Enable contacts

```rust
use ironshot::{
    geometry::StrandPoint,
    glam::Vec3,
    hair::{Clump, FiberContacts, Groom, Playback},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = |x| [0., 0.02, 0.04, 0.06].map(|t| StrandPoint {
        position: Vec3::new(x, -t, 0.),
        radius: 0.0008 - 0.006 * t,
    });
    let mut groom = Groom::new(&[&path(0.), &path(0.003)])?;
    groom.contacts = Some(FiberContacts {
        self_collision: true,
        gap: 0.0001,
        friction: 0.3,
        ..Default::default()
    });
    groom.add_clump(Clump {
        guides: [0, 1],
        strength: 0.65,
        compliance: 0.00002,
    })?;

    let mut shot = Playback::new(groom, 1. / 60., |frame, settings, roots| {
        let t = frame as f32 / 60.;
        settings.wind = Vec3::Z * (t * 3.).sin();
        for root in roots {
            root.position.x += 0.004 * (t * 2.).cos();
        }
    })?;
    shot.seek(30)?;
    shot.checkpoint();
    let mesh = shot.seek(45)?.mesh(Default::default())?;
    let stats = shot.seek(32)?.contact_stats();
    println!("{} vertices, {} contact corrections", mesh.positions().len(), stats.corrections);
    Ok(())
}
```

## Choose the interaction

- `contacts = None` is the default. Guides move independently unless you add a clump. Solid sphere and plane contacts remain active.
- `Some(FiberContacts::default())` enables contacts between different guides and between distant spans of one guide. Set `self_collision` to false for inter-guide contacts alone. Adjacent spans share a point and are excluded. A short rest arc inside the combined local fibre thickness is also excluded.
- `gap` adds surface clearance without changing the rendered thickness. Fibre friction limits tangential displacement corrections to the coefficient times the normal correction. Use `settings.friction` separately for solid colliders.
- Each `Clump` adds one-sided distance constraints at the free points of its first guide. Its second guide is sampled at matching fractions of rest arc length. `strength` removes a fraction of the original separation at the tip and fades quadratically towards the roots. The tether allows closer motion and never pulls beyond the combined radii and configured gap. A zero strength still resists spreading beyond the rest distance. Raise compliance to soften a lock or call `clear_clumps()` to remove all ties. Use one central guide and a small number of neighbours per lock.

## Seeking and performance

`Playback` preserves the initial state, current state and at most one optional checkpoint, including velocities. Each call to the control function starts with the original settings and roots. Compute changes from the supplied frame number for deterministic replay. Seeking backwards replays complete steps from the nearest saved state. Save a checkpoint immediately before a region that will be scrubbed frequently. For live controls use `Groom::step_to` directly.

A bounding volume hierarchy over swept spans is rebuilt each substep and refitted during constraint sweeps. Traversal streams pairs in a repeatable order and uses linear scratch storage. Each sweep permits up to `max_pairs` narrow-phase pairs, defaulting to 262,144. A separate traversal budget limits work on degenerate trees. If either budget is exceeded, `Groom::step` and `Groom::step_to` return `HairError::ContactBudget` and restore the previous roots, positions and velocities. Reduce local guide density or raise the budget before retrying.

`contact_stats()` aggregates all sweeps of the last successful step. Candidate pairs, corrections and swept corrections can count the same physical pair several times. The maximum incoming penetration measures the size of a correction request before projection. It does not measure remaining overlap.

## Limits

The solver minimizes centreline separation minus linearly interpolated radii over each span pair. It advances separating planes through the motion of the endpoints to detect crossings between substeps. The search is bounded to 16 advances per pair and each projection limits displacement near pinned roots. Dense tangles, fast grazing motion, coincident pins and conflicting constraints can leave overlap. Increase substeps for fast motion and iterations for densely packed locks. Solid obstacles use discrete point contacts. Sample guides closely enough to avoid skipping thin obstacles.

Contact geometry follows straight guide segments. Rendered Catmull–Rom curves, ribbon widths and decorative tip meshes may differ. Use enough simulation points to represent bends and add a small gap where necessary. The guide model has no torsional degree of freedom.
