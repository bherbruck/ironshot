# Tracking a flexible surface

Use `SurfaceTracker` to attach a decal, replacement texture or measurement pin
to material that bends in a shot. Start on a frame where most of the surface
is visible. A small printed pouch usually needs fewer vertices than a rippling
banner. Try a 5 by 5 grid first.

## Run the swatch demo

```sh
cargo run --release --example surface_tracks -- swatch
cargo test --release --test surface_tracks -- --nocapture
```

The example generates a woven fabric, moving folds and a swinging metal clip.
The tracker sees the original, unlabeled frames. Its measured mesh places the
print. The example generates a separate foreground matte to keep the clip
in front and modulates the ink with the simulated fabric lighting. It writes
`swatch.png` and a 48-frame `swatch.gif` with default features. With only
`import` it writes the still. With `--no-default-features` it reports the
attachment errors without writing images.

## Use decoded footage

Coordinates start at the top left, with the first pixel center at (0.5, 0.5).
Use `Frame::replace_rgba` to load each unmodified, tightly packed sRGB plate.
All plates must have the same dimensions. The decal uses straight alpha and
fills the selected rectangle. Add transparent margins for a smaller print.

```rust
use ironshot::{
    Frame, Lighting, ToneMap, glam::vec2,
    tracking::{SurfaceError, SurfaceTracker},
};

fn label(reference: &Frame, plates: &mut [Frame], artwork: &Frame)
    -> Result<(), SurfaceError>
{
    let mut tracker = SurfaceTracker::new(
        reference, vec2(120., 80.), vec2(480., 320.), [6, 5],
    )?;
    let lighting = Lighting {
        tone_map: ToneMap::Clip,
        ..Default::default()
    };
    for plate in plates {
        match tracker.track(plate) {
            Ok(track) => track.mesh.composite(plate, artwork, 1., &lighting)?,
            Err(SurfaceError::Lost) => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
```

- `mesh.uv(click)` converts a click on a tracked frame to a persistent
  material coordinate. Use `mesh.position(uv)` on each subsequent frame.
- `mesh.extract(plate, texture, lighting)` unwraps a clean take into a
  reusable frame of any resolution. Composite it onto another mesh to
  replace the surface. Extraction samples whatever is visible, so choose a
  clean take or paint out foreground objects first.
- `track_masked(plate, visibility)` excludes candidate patch centers under
  a foreground matte. Use one byte per plate pixel. Values below 128 exclude
  a match. For compositing, `mesh.composite_masked` accepts an optional matte
  in the same layout and weights opacity continuously from 0 to 255.
- `track.matches` keeps stable patch IDs, reference coordinates, verified
  observations and frame gaps. A missing observation stays `None`. Per-vertex
  confidence indicates the support behind the deformation. It does not
  segment the foreground.
- A lost frame leaves `last_mesh()` at the most recent verified frame.
  Keep calling `track` to reacquire. To seek deterministically, call
  `reset()` and replay the unmodified plates from the reference.

## Method and limits

The design follows Bloodshot's rectangular grid and triangle convention
(`src/project/tracking/surface.blood`), immutable reference patch strategy
(`src/mac/surface_track.m`) and loss recovery
(`src/host/tracking/track_recovery.blood`). Ironshot uses its own CPU
implementation and the same pixel convention as its planar tracker.

Up to 320 spatially distributed reference corners supply 11 by 11 luminance
patches. Each patch is warped through the predicted mesh before normalized
correlation and subpixel refinement. A robust fit estimates vertex motion
from barycentric constraints, penalizing changes in strain, bending and twist.
A second correlation pass uses the new shape. Failure triggers a whole-frame
descriptor search. A displacement cluster can seed a retry, but the same
local verification still has to pass. Original descriptors never change.

The mesh supports 2 through 9 vertices on each axis, with at least 12
reference pixels per cell. Triangle inversion and boundary intersections are
rejected. Severe folds, long-term appearance changes, lack of texture and
large changes in viewpoint can defeat the tracker. Identical copies may be
ambiguous without a visibility matte. The mesh predicts positions in hidden
areas and cannot reconstruct their actual motion. The render and tests use
synthetic imagery, so evaluate accuracy on your own footage.

## Regression checks

On an optimized Windows CPU run the moving-occluder test measured a mean
error of 0.437 pixels and a 95th percentile of 1.289 pixels. It sampled
2,106 points across 18 deforming frames with changing illumination, including
points hidden by a textured band. The swatch example measured 0.940 pixels
mean and 3.461 pixels at the 95th percentile over 6,480 positions.

A separate sequence
requires reacquisition after five missing frames and a large lateral jump.
Another test masks the original of two identical products and requires
relocation to the visible copy. The remaining tests cover folds and overlap,
transparent-edge extraction, shared triangle boundaries and matte blending.
