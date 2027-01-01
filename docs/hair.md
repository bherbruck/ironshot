# Guide dynamics and fibre contacts

The CPU solver works in metres and seconds. Each guide starts at a pinned root. Every free point has unit mass. The solver preserves span lengths and resists changes in the authored curl. Air drag acts more strongly across a fibre than along it.

Run the desk lamp example with the default features.

```sh
cargo run --release --example groom -- lamp.gif
cargo run --release --example groom -- lamp.png 18
```

The lamp uses 56 tapered guides in eight locks, with animated airflow, contacts, clump constraints and a glowing tip on each fibre. It settles for one cycle before recording 64 frames at 25 fps. Selecting a still frame evaluates the same fixed animation steps as the GIF.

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
