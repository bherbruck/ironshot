# Trees, wind and electrical arcs

Run the CPU example with the default features. The PNG captures the return stroke at peak brightness. The GIF renders 48 frames at 20 fps, including a slower leader and one restrike so the timing is legible. The scene is silent.

```sh
cargo run --release --example nature -- storm.png
cargo run --release --example nature -- storm.gif
```

Both effects use Y-up model coordinates in metres. The seed fixes the branching pattern. Sample an absolute `Duration` to seek, render frames out of order or take multiple shutter samples.

## Grow once, pose per frame

```rust
use ironshot::{Scene, glam::vec3, nature::{TreeSpec, TreeSpecies, TreeWind}};
use std::time::Duration;

let mut spec = TreeSpec::new(TreeSpecies::Willow, 8.0, 119);
spec.sites = 540;
let tree = spec.grow()?;
let wind = TreeWind {
    velocity: vec3(4.5, 0.0, -0.6),
    stiffness: 1.2,
    period: Some(Duration::from_secs(4)),
};
let time = Duration::from_millis(630);
let pose = tree.pose(time, wind)?;
let mut scene = Scene::default();
for part in pose.instances(tree.palette()) {
    scene.push(part);
}
```

The scaffold places the trunk and boughs. Each growth round attracts nearby tips toward unoccupied sites in the crown. Captured sites drop out. The solver sums terminal flow back toward the roots to determine radii, then gives each trunk or branch a tapered tube and a UV seam. Except at the flared base, `parent_radius.powf(p)` equals the sum of the children's radii raised to `p`.

| Preset | Crown | Foliage |
| --- | --- | --- |
| Oak | Broad spreading limbs | Alternate lobed blades |
| Maple | Paired lateral boughs | Opposite palmate blades |
| Pine | Conical with whorled branches | Three-needle clusters |
| Birch | Slender with hanging tips | Ovate blades |
| Willow | Broad arching limbs with cascading shoots | Narrow curved blades |

`Tree::nodes()` exposes the rest skeleton in parent-before-child order. `TreePose::nodes` gives corresponding positions after sway. Children rotate around their posed parents, preserving segment lengths. The wind combines a slow trunk oscillation, faster branch motion and independent leaf flutter. Set velocity to zero for the rest pose. Supplying a loop period locks all three frequencies to integer harmonics, including sub-frame samples.

A tree contributes one bark mesh and up to three foliage meshes, grouped by pigment. For stable picking IDs across frames, push the first pose to your scene once and replace the meshes on those same instances for subsequent poses. The branch and leaf labels, triangle indices and draw order remain stable. Swap in a `TreePalette` with your own linear RGB colors for autumn. Reduce `sites` and `leaves` for distant trees, or set `leaves = 0` for bare branches. Large canopies are limited to 160,000 leaf groups.

## Electrical discharge

```rust
use ironshot::{Scene, glam::vec3, nature::{ArcEnvelope, Discharge}};
use std::time::Duration;

let channel = Discharge {
    source: vec3(-0.4, 1.0, 0.0),
    sink: vec3(0.6, 0.2, -0.1),
    bow: vec3(0.0, 0.1, 0.08),
    radius: 0.003,
    seed: 27,
    ..Default::default()
}.build()?;
let flash = ArcEnvelope::default().sample(Duration::from_millis(38));
let mut scene = Scene::default();
for part in channel.instances(flash)? {
    scene.push(part);
}
```

The main channel is a 128-span Brownian bridge with pinned endpoints and a separate bow offset. Primary and secondary forks originate at actual vertices of their parent. Main and subsidiary channels receive different radii and emission levels. The stepped leader reveals progressively more of the mesh, followed by the return stroke, exponential cooling and optional restrikes along the same ionized path. Use `ArcFlash::PEAK` for a still, or drive `start`, `reach` and `intensity` directly in the unit interval.

The tubes participate in depth testing and ray intersections. The shape is procedural and does not solve an electric field or route around insulating obstacles. For secondary illumination, `light_samples(count)` yields positions at equal arc-length intervals and normalized power fractions. The example modulates a directional fill with the strike's intensity. For a halo, call `Frame::enable_linear()` before rendering and apply `PostProcess` with a nonzero bloom afterward.
