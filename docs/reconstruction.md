# Match a CAD assembly to a moving camera

Ironshot's [calibrated reconstruction solver](../src/tracking/reconstruction.rs)
uses overlapping views of a rigid scene. It returns an Ironshot camera for
each view, sparse 3D landmarks and an inlier mask. Add surveyed control
points to recover the coordinates and scale of your CAD model.

## Run a measured example

The [reconstruct example](../examples/reconstruct.rs) simulates a camera moving
440 mm past 72 machined bosses at five heights. Four surveyed corners locate
the part. The other positions and all nine camera poses are unknown to the
solver. Measurements include subpixel noise, missing observations and 35
deliberately displaced matches.

```sh
cargo run --release --no-default-features --example reconstruct
cargo run --release --no-default-features --example reconstruct -- --fixture > fixture.csv
cargo run --release --no-default-features --example reconstruct -- fixture.csv 1280 960 44 > cameras.csv
```

On this synthetic shot the solver retained 565 of 600 observations. Joint
refinement reduced RMS reprojection error from 0.382 to 0.361 pixels. Peak
camera position error was 0.653 mm. A separate check projected a hole center
that the solver never saw. Its largest displacement from the true image
position was 0.188 pixels. Real footage depends on calibration, feature
distribution, motion and tracking quality.

## Prepare a shot

1. Undistort the frames and use the resolution and vertical field of view
   **after** any crop. Use constant focal length, square pixels and a
   centered principal point. For focal length `fy` in pixels, the vertical
   angle is `2 * atan(height / (2 * fy))` radians.
2. Choose 2 to 96 keyframes. Move the camera through space and include
   features at several depths. Aim for dozens of well-spread landmarks
   visible across multiple keyframes. The seed pair needs ten common
   nonplanar landmarks. Each new view needs at least six reliable previously
   triangulated landmarks. Repeated camera centers, a pure pan or a single
   plane make depth ambiguous. Use [corner pinning](../examples/corner_pin.rs)
   for a flat panel.
3. Track **one rigid body**. For a turntable, mask the stationary background
   and interpret the result as camera motion relative to the rotating part.
   Avoid specular highlights, moving tools and features on the operator.
4. For metric alignment, identify at least three noncollinear tracks with
   known 3D positions. Spread them over the part. Extra controls let the
   solver reject mislabeled points. A strict majority of triangulated
   controls must agree. Reserve a few measured points to verify alignment.

## Supply your own observations

The CLI accepts a simple comma-separated table with unquoted fields.
Use one row per visible measurement. Omit missing rows. Indices are
contiguous, zero-based keyframe numbers. The same track ID always refers to
one physical point. Image coordinates are in pixels from the top left,
with the first pixel center at (0.5, 0.5). A control's final three columns
can be specified once or repeated consistently, in any common CAD unit.

```csv
track,frame,x,y,X,Y,Z
boss-a,0,432.3,252.2,-140,91,46
boss-a,1,448.4,250.9,,,
rim-3,0,277.1,712.8,,,
rim-3,2,300.6,718.1,,,
```

This excerpt shows the format. Use the generated fixture for a complete
dataset. Replace the last command's arguments with your table, width,
height and vertical field of view in **degrees**. Diagnostics go to stderr.
The output CSV contains eye, target, up, near and far for each view.
The target encodes viewing direction. Set focus distance separately when
adding depth of field.

## Work directly from decoded images

To start from a short sequence of undistorted PNG or JPEG images, list the
files in chronological order. The first command writes measured tracks.
You can review them and add known XYZ controls before the second command.
Replace the dimensions and vertical angle with your own calibration.

```sh
cargo run --release --features import --example reconstruct -- --detect a.png b.png c.png d.png > tracks.csv
cargo run --release --example reconstruct -- tracks.csv 1280 960 44 > cameras.csv
```

To use frames already in memory, call the same detector from Rust.

```rust
use ironshot::{Frame, tracking::{Reconstruction, ReconstructionError, Reconstructor}};

fn match_move(plates: &[Frame]) -> Result<Reconstruction, ReconstructionError> {
    let lens = Reconstructor::new([1280, 960], 44_f32.to_radians());
    let tracks = lens.detect(plates, 384)?;
    lens.solve(&tracks)
}
```

For streaming video, create a `FeatureDetector` with the resolution and
per-frame corner budget. Call `push` on each decoded frame and `finish`
at the end. The frame can be reused immediately after each push.

Pass original plates before drawing overlays. The detector matches
distinctive corner patches in adjacent images using normalized correlation
and mutual checks. A lost feature starts a new track when matched again.
Use externally measured `FeatureTrack` values for substantial scale changes,
rotation, occlusion or repeated texture. Each track contains one
`Option<Vec2>` per keyframe and an optional world-space `Vec3` anchor.
Convert normalized values from `tracking::track` to pixels by multiplying by
width and height. The Rust lens constructor takes **radians**.

Render your CAD scene with `result.cameras[i]` at the plate aspect ratio.
For a screen annotation, `result.cameras[i].rays(aspect).project(point)`
returns normalized image coordinates in `uv` when the point is in front of
the camera. Multiply by the image dimensions to position the annotation.
The default clipping bounds come from recovered landmarks. Expand them
for geometry outside that range. Inspect `result.inliers[k][i]` to diagnose
a drifting track. A missing or rejected landmark has `result.points[k] ==
None`. Without controls, the first selected seed camera sits at the origin
looking down -Z with +Y up. The seed cameras are one unit apart. Use
`result.seed_views` to identify that pair, which may differ from views 0 and 1.

## Solver and limits

The solver ranks view pairs by overlap and displacement, tries up to 12
pairs and estimates epipolar geometry with a normalized eight-point fit and
deterministic random sampling. It rejects homography-dominated pairs, checks
positive depth and parallax, triangulates landmarks and registers the
remaining cameras. The default minimum triangulation angle is 0.75 degrees.
A robust joint bundle adjustment uses analytic derivatives, eliminates
point variables and solves a dense camera system. A final pass refits
observations within 2.5 pixels by default. With controls, a similarity fit
establishes the model coordinate system and a second bundle pass fixes the
accepted surveyed positions.

This CPU solver targets short calibrated sequences. It produces sparse
points. It does not estimate focal length, lens distortion, rolling shutter,
a dense mesh or a continuous camera spline. A low pixel residual alone
cannot establish metric accuracy. Check withheld landmarks before using a
solve for dimensional comparisons.

```sh
cargo test --release --no-default-features --lib tracking::reconstruction
```
