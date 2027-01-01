# Match a CAD assembly to a moving camera

Ironshot's [reconstruction solver](../src/tracking/reconstruction.rs)
uses overlapping views of a rigid scene. It returns an Ironshot camera for
each view, sparse 3D landmarks, a shared lens and an inlier mask. Supply a
known lens or estimate it from the motion. Add surveyed control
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

## Estimate a missing focal length

Use at least three translated views with changes in viewing direction.
A lateral dolly with parallel optical axes can have many plausible focal
lengths even with excellent tracks. Include near and far details. For
distortion, include features that move between the center and edges of
the image. Keep zoom and crop fixed.

| Lens information | Last CLI argument | Rust mode | Measurements |
| --- | --- | --- | --- |
| Known vertical field of view | Angle in degrees | `LensFit::Fixed` | Undistorted |
| Unknown focal length | `auto` | `LensFit::Focal` | Undistorted |
| Unknown focal length and radial distortion | `radial` | `LensFit::FocalAndRadial` | Original plate |
| Unknown focal length, radial and tangential distortion | `tangential` | `LensFit::FocalRadialTangential` | Original plate |

The stand-alone `--auto` demonstration adds barrel distortion to the
fixture, starts from 60 degrees and fits both parameters. To repeat the
solve through the CSV interface, run the second and third commands.

```sh
cargo run --release --no-default-features --example reconstruct -- --auto
cargo run --release --no-default-features --example reconstruct -- --radial-fixture > raw.csv
cargo run --release --no-default-features --example reconstruct -- raw.csv 1280 960 radial > cameras.csv
```

The test lens uses a 44 degree vertical field of view and a radial
coefficient of -0.18. The recovered angle was 44.0404 degrees and the
coefficient was -0.1851. The fit retained 565/600 observations, with a
0.357 pixel RMS and 0.189 pixel peak error on the withheld hole. Estimated
lenses add `focal_px` and `k1` to each camera row. Diagnostics include
local standard errors. These synthetic numbers describe this one fixture.

In Rust, the angle supplied to `Reconstructor::new` becomes an initial guess
when estimating a lens.

```rust
use ironshot::tracking::{
    FeatureTrack, LensFit, Reconstruction, ReconstructionError, Reconstructor,
};

fn estimate(tracks: &[FeatureTrack]) -> Result<Reconstruction, ReconstructionError> {
    Reconstructor::new([1280, 960], 60_f32.to_radians())
        .calibrate(tracks, LensFit::FocalAndRadial)
}
```

The solver compares several initial focal lengths using a cost that
penalizes missing inliers. It optimizes log focal length and the selected
distortion coefficients alongside the camera poses and 3D points. The
residual is measured in the **original input pixels**. For a centered
ideal point `p` in pixels, let `v = p / focal_px`. The radial-only
location is `p * (1 + k1 * dot(v, v))`. Negative values produce barrel
distortion and positive values produce pincushion distortion.

## Fit an asymmetric lens

Use the tangential model when offsets near one edge differ systematically
from offsets near the opposite edge. Track points on both sides of the
frame and at varying distances from its center. If adding parameters makes
little difference on withheld landmarks, prefer the simpler radial fit.

```sh
cargo run --release --no-default-features --example reconstruct -- --tangential
cargo run --release --no-default-features --example reconstruct -- --tangential-fixture > decentered.csv
cargo run --release --no-default-features --example reconstruct -- decentered.csv 1280 960 tangential > cameras.csv
```

The example adds two Brown decentering terms to the 44 degree fixture.
The solver uses the same 565 of 600 observations as the radial-only fit.
Allowing tangential distortion reduced RMS error from 0.482 to 0.357 pixels
on this synthetic shot. The maximum held-out hole error was 0.310 pixels.

| Parameter | Input | Recovered | Estimated standard error |
| --- | ---: | ---: | ---: |
| k1 | -0.18 | -0.196784 | 0.018391 |
| p1 | 0.012 | 0.009961 | 0.001197 |
| p2 | -0.017 | -0.016601 | 0.000683 |

The new CSV mode appends `p1,p2` after `focal_px,k1`. In Rust, pass
`LensFit::FocalRadialTangential` to `calibrate`. For known values, use
`Calibration::new(size, focal_px, k1).with_tangential(p1, p2)`.
The simpler modes keep both terms at zero.

For ideal normalized coordinates `(x, y)`, X increases rightward and
Y downward. The fitted model uses the conventional Brown ordering.

```text
r2 = x*x + y*y
xd = x*(1 + k1*r2) + 2*p1*x*y + p2*(r2 + 2*x*x)
yd = y*(1 + k1*r2) + p1*(r2 + 2*y*y) + 2*p2*x*y
```

Multiply `(xd, yd)` by `focal_px` and add the image center for plate pixels.
All four fitted lens parameters are shared across the sequence. The solver
uses analytic derivatives for both coefficients. A damped two-dimensional
Newton solve inverts the mapping when a tangential term is active.

## Interpret calibration uncertainty

`focal_sigma_px`, `k1_sigma`, `p1_sigma` and `p2_sigma` report first-order standard errors from
the undamped joint normal equations after marginalizing the landmarks
and poses. The noise estimate uses residual degrees of freedom with a
0.25 pixel floor per coordinate. A fixed parameter has no standard error.
These estimates assume independent measurement noise, correct anchors and
a correct lens model. They cannot detect all local minima or systematic
tracking errors. The solver rejects singular fits, relative focal uncertainty
above 12%, radial uncertainty above 0.25 or either tangential uncertainty
above 0.025. Estimated vertical FOV must be between 8 and 120 degrees.
The fitted magnitudes must be below 1.5 for k1 and 0.15 for each
tangential coefficient.

## Align a render with the lens

The recovered cameras render ideal perspective views. Use
`result.lens.distort(pixel)` to place a single ideal annotation over a
raw plate, or `undistort(pixel)` for the reverse direction. The methods
return `None` at folds or if inversion fails.

To warp a single image, pass the input path, output PNG path and the fitted
`focal_px k1 p1 p2` in that order. The numbers below are from the 1280 by
960 fixture. Use your own camera row at the resolution of the source plate.
For a radial-only calibration, enter zero for both tangential terms.

```sh
cargo run --release --no-default-features --features import --example reconstruct -- --rectify raw.png ideal.png 1190.362 -0.196784 0.009961 -0.016601
cargo run --release --no-default-features --features import --example reconstruct -- --distort render.png overlay.png 1190.362 -0.196784 0.009961 -0.016601
```

For a whole sequence, build one lookup table and reuse it for every frame.
Choose `rectification_map()` to remove distortion from the plate, or
`distortion_map()` to match the ideal render to the original plate.
Radial-only maps reuse a single quadrant. Nonzero p1 requires independent
sampling above and below the center. Nonzero p2 does the same for left and
right. A fully asymmetric map stores two floats per output pixel.

```rust
use ironshot::{Frame, Lighting, tracking::{LensMap, TrackingError}};

fn warp_render(
    map: &LensMap, render: &Frame, output: &mut Frame, view: &Lighting,
) -> Result<(), TrackingError> {
    map.apply(render, output, view)
}
```

Input and output must match the calibration size. Filtering uses linear
light and premultiplied alpha. The map copies nearest depth and picking
labels. Missing source pixels become transparent. For decoded sRGB plates,
choose `ToneMap::Clip` with zero exposure. For HDR renders, retain linear
frame data and pass the render's view transform.

## Correct a rolling shutter

When the camera moves during a sensor readout, the top and bottom of the
same image can show different poses. The [rolling shutter example](../examples/rolling_shutter.rs)
fits a moving camera to surveyed 3D points. It also corrects PNG or JPEG
sequences using measured camera poses or motion recovered from the plates.

```sh
cargo run --release --no-default-features --example rolling_shutter
```

The synthetic shot has a 22 ms readout, a distorted lens, subpixel
measurement noise and 16 false matches. The fit retained 124 of 140 pins
at 0.197 pixel RMS. The true midpoint pose alone placed a withheld marker
11.712 pixels away from its rolling-shutter position. The estimated moving
camera placed it within 0.097 pixels. Real results depend on calibration
and the distribution of tracked points.

### Process an image sequence

Use original images in capture order. Include the actual cadence of the
selected frames and the readout time for the recording mode. Readout means
the time between opposite sensor edges. Exposure time and frame interval
are separate quantities. For a 30 fps shot scanned downwards in 12 ms,
the example below uses a 930 pixel focal length, k1 of -0.135, p1 of
0.006 and p2 of -0.009.

```sh
cargo run --release --no-default-features --features import --example rolling_shutter -- --clip corrected 30 12 down 930 -0.135 0.006 -0.009 track median a.png b.png c.png d.png > motion.csv
```

| Argument after `--clip` | Meaning |
| --- | --- |
| `corrected` | Directory for new `corrected-0000.png`, `corrected-0001.png` and subsequent frames. Use a fresh directory for each run. |
| `30 12 down` | Frames per second, readout in milliseconds and scan direction. Use `down`, `up`, `right` or `left` in displayed image coordinates. |
| `930 -0.135 0.006 -0.009` | Calibrated `focal_px k1 p1 p2` at the plate resolution. Enter zero for absent distortion terms. |
| `track` | Automatically match features over 2 to 96 images. Alternatively supply a midpoint camera CSV path. |
| `median` | Approximate each frame by a front-facing plane at the median recovered distance. Alternatively supply a positive axial distance in the camera path's world units, or `infinity` for pure rotation or distant scenery. |
| `a.png b.png ...` | Equally sized input files, in chronological order. |

For known motion use one camera row per image in the format written by
`reconstruct`. With no rates provided, the example computes central
differences of positions and relative rotations, with one-sided rates at
the ends. It also accepts a CSV ending in `vx,vy,vz,wx,wy,wz` for supplied
world-space velocities. These are world units per second and right-handed
radians per second, respectively. The output `motion.csv` contains these
columns and can be reused. Supply a numerical depth or `infinity` when
using CSV poses, which have no associated point cloud.

### Use rolling poses in Rust

```rust
use ironshot::{
    Camera, glam::Vec3,
    tracking::{Calibration, RollingCamera, RollingError, RollingShutter, ScanDirection},
};

fn exposure(midpoint: Camera, v: Vec3, omega: Vec3) -> Result<RollingCamera, RollingError> {
    let lens = Calibration::new([1280, 960], 930., -0.135)
        .with_tangential(0.006, -0.009);
    let mut sensor = RollingShutter::new(lens, 0.012);
    sensor.direction = ScanDirection::TopToBottom;
    sensor.camera(midpoint, v, omega)
}
```

The Rust API takes **seconds**. `RollingShutter::trajectory` converts a
uniformly sampled camera path into one moving camera per frame. For a
static point, `RollingCamera::project` solves for the scan time at which
the projected, distorted position coincides with the scanned sensor line.
`ray`, `at_pixel` and `time_offset` accept raw pixels. The first pixel
center is (0.5, 0.5). `rectify` maps a raw observation into the ideal
midpoint image given its axial distance at exposure. Pass `None` to
correct rotation and lens distortion only.

For surveyed landmarks, call `camera.refine(&pins)` with normalized
raw UVs. It jointly fits the midpoint pose, linear velocity and angular
velocity using robust reprojection residuals and analytic derivatives.
Use at least ten reliable points spread over depth and at least a quarter
of the scan. The starting pose must be close. For measured velocities,
`refine_pose` holds the motion fixed and requires six reliable pins.
Inspect the returned mask and pixel RMS on the original moving plate.

For unknown landmarks, `sensor.reconstruct(&tracks, fps)` takes raw pixel
`FeatureTrack` values with optional survey anchors. A pinhole solve provides
initial depths and poses. Up to five passes transfer observations to the
midpoint using their estimated depths and line poses, then refit the
bundle. The solver retains the best pass by reprojection on the original
plates, charging a penalty for rejected observations. This method needs
enough overlap and parallax for the initial solve. Use known poses for
pure rotation or severe skew.

Use `camera.rectification_map(surface)` to correct a decoded frame and
`camera.distortion_map(surface)` to place an ideal render on the original
footage. Apply each map with `LensMap::apply` as above. The camera maps
include the lens warp. Regenerate the table for each new pose and motion.

- `RollingSurface::Infinity` ignores translation.
- `RollingSurface::Plane { point, normal }` supplies a world-space plane.
- `RollingSurface::Depth(&depths)` uses positive linear axial distances
  at **output** pixels. For correction use a depth image from the ideal
  midpoint camera. For simulation use depths in each instantaneous camera.
  Convert projected NDC depths first. Invalid depths map to transparency.

For a CAD assembly, render the model once with `camera.midpoint()` at
the image resolution and call `camera.rectification_from_render(&render)`.
The returned map converts Ironshot depth values and samples the raw
footage at the visible CAD surfaces. Background pixels remain transparent.
This lets nearby and distant parts use different parallax corrections.

A single plane cannot correct parallax at every depth. The map resamples
colors and copies nearest picking metadata. It does not reconstruct newly
visible surfaces. The model assumes a rigid scene and constant linear and
angular velocity within each readout. Split shots at cuts. Rapid
acceleration, motion blur and independently moving subjects can leave
residual distortion. Readout time, scan direction and lens calibration
must be supplied.

## Prepare a shot

1. Use the resolution and vertical field of view **after** any centered crop.
   Undistort first unless fitting lens distortion. Use constant focal length, square pixels and a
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
height and vertical field of view in **degrees** or a lens mode from the
table above. Diagnostics go to stderr.
The output CSV contains eye, target, up, near and far for each view.
The target encodes viewing direction. Set focus distance separately when
adding depth of field.

## Work directly from decoded images

To start from a short sequence of PNG or JPEG images, list the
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
the camera. Multiply by the image dimensions to position the annotation
on an ideal render. Apply `result.lens.distort` before marking raw footage.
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

This CPU solver targets short sequences with a common centered lens.
It produces sparse points. It does not solve for a shifted principal point,
zoom, higher-order distortion, unknown sensor timing, a dense mesh
or a continuous camera spline. A low pixel residual alone
cannot establish metric accuracy. Check withheld landmarks before using a
solve for dimensional comparisons.

```sh
cargo test --release --no-default-features --lib tracking::reconstruction
```
