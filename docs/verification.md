# Picture checks

Use the same CLI to inspect existing PNG/JPEG files and to review a new render. The commands emit JSON on standard output. A failed threshold returns a nonzero process status. The Rust API lives in [qa](../src/qa.rs), available with the default features.

## Compare reference frames

```sh
ironshot measure docs/compare/glass-native.png docs/compare/glass-cycles.png --max-mae 1.6
ironshot measure docs/compare/bearing-native.png docs/compare/bearing-cycles.png --mask-background 8
ironshot measure preview.png
```

The first image is the candidate. The second is the reference. With `--mask-background N`, pixels are omitted when every reference RGB channel differs from its top-left counterpart by at most N levels. An empty mask is an error. Omit the mask for full-frame measurements. No alignment or resizing takes place.

- `mae` and `rmse` use RGB byte values composited over black. `peak` is the largest absolute channel difference. `worst` is its first pixel coordinate from the top left. Alpha has a separate mean error. `psnr_db` is null when visible RGB matches exactly.
- `block_ssim` averages a local similarity score on non-overlapping 8 × 8 luma blocks. Edge blocks can be smaller. It uses population moments and the standard 8-bit stability constants. Scores from implementations using Gaussian windows or a different transfer function are not directly comparable. `--min-ssim` sets a lower bound.
- `rgba_sha256` covers raw, straight RGBA8 scanlines, including invisible RGB. `alpha_bounds` uses an exclusive right and bottom. Saturation counts visible pixels with at least one channel at 255. Percentiles give display luma at 5%, 50% and 95%. Display luma uses the Rec. 709 coefficients on encoded RGB.

## Review a film

```sh
ironshot --project examples/showreel.json --qa-report report.jsonl --width 320 --height 180 -o frames
ironshot qa frames --loop
ironshot qa frames --max-step 70 --max-pop 20
ironshot qa held-frames --frozen
```

The in-render report contains one JSON object per frame, including part bounds and visible pixel counts from the picking plane. Review `edge_ids` for accidental cropping. A full-frame plate may have no pick IDs. The report ends with a count and seam value. Pick a fresh report filename. The CLI writes the report through a temporary file and publishes it on success. Use `--bench` in place of image output to check a loop without writing images.

Offline `qa` reads numbered files such as `a9.png` and `a10.png` in numeric order. Use one prefix and a single resolution. Gaps and duplicate indices fail the check. `--frozen` requires every decoded RGBA hash to match. This also checks hidden RGB. When reviewing edited footage, expect jumps at hard cuts.

The step is the mean absolute change in display luma between consecutive frames. `rising` and `falling` are the fractions of pixels that rose or fell by at least 26 levels. `previous_pop` measures the middle frame's mean excursion outside the luma range of its two neighbors. A monotone ramp contributes zero. The step threshold also checks the last-to-first transition with `--loop`. These diagnostics have no motion compensation and do not constitute a flash-safety certification.

Run the tests with `cargo test --locked --test qa`. The [backend notes](backends.md) include the frozen project and the [Cycles comparison](cycles.md) gives complete render settings.

## Compare two animations

Render the same frames to two directories. The filenames may have different prefixes. Frame numbers and dimensions must agree.

```sh
ironshot qa candidate --reference cycles --loop > comparison.jsonl
ironshot qa candidate --reference cycles --max-mae 3 --max-temporal-mae 4 --min-ssim 0.96
```

Each JSON line has the still comparison in `difference`. Starting with the second pair, `temporal_mae` measures how much the changes disagree. For each pixel and RGB channel over black, subtract the previous value from the current one in each sequence. Take the absolute difference between those two signed changes, then average. The range is 0 to 510. A constant color offset has zero temporal error even when the images differ. Changes in opposite directions add up. Noise, camera mismatch and slightly different edges can also raise this value.

The last line summarizes the mean, worst value and frame number for each metric under `comparison`. The temporal numbers refer to the destination frame. With `--loop`, the last-to-first comparison counts as a transition to the first frame. A single frame has no temporal measurements. Reports without a reference retain their original format.

Thresholds apply to individual frames and transitions, including the requested loop seam. A failure returns a nonzero status after reporting the affected frames. Choose limits for the actual shot and inspect the worst frames. The figures above illustrate the syntax. See the [Focus study](compare/focus.md) for a complete example.

## Check clearance during animation

Use part IDs from the imported scene. Measure in model units. The optional clip time is in seconds.

```sh
ironshot --bake-motion -o motion.glb
ironshot clearance motion.glb 1 2 --clip 0 --time 1
ironshot clearance motion.glb 1 2 --clip 0 --time 2 --minimum 0.39
```

The [world-space hierarchy](../src/clearance.rs) tests edge crossings, closest edge pairs and vertex-to-face distances in double precision. A positive value is a gap. A negative value means that sampling found penetration. Zero includes touch and intersections with no sampled interior. The reported depth is an estimate. Two incident triangles per exactly welded edge enable an even-odd interior test. Open meshes have unsigned distances. Self-intersections, tiny cracks or near-degenerate input can invalidate signs. Use a positive threshold to flag uncertain contact. This is a visual QA aid.

The [tests](../tests/clearance.rs) adapt the [Bloodshot clearance fixtures](https://github.com/anomalyco/bloodshot/blob/b3410cf13dd76f8be7ca1764714662fd9fe2e0d2/src/verify/scene/clearance3d_tests.blood). They cover face and corner distances, contact, separation, penetration, crossing rods with no interior vertices and a one-frame vertex spike. Hosts can pass three matching world-space poses to `clearance::motion` for peak speed and acceleration.
