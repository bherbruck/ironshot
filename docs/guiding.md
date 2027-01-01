# CPU and GPU path guiding

Path guiding helps when much of a scene's light arrives through a small
opening or bounces off a bright surface outside the frame. A separate
training pass finds directions that delivered light to the camera. The
final render traces fresh rays with a preference for those directions.

## Try the comparison

```sh
cargo run --release --no-default-features --example guiding -- bounce.ppm 32
```

Both halves of the PPM show the same relief illuminated by two colored
reflectors. The left half uses the standard sampler. The right half uses
131,072 extra training paths shared across the frame. Each half takes
32 final samples per pixel. The example prints both mean linear RGB
values before tone mapping. No denoising is applied.

## Use the guide

For command-line rendering, add `--guide 65536` to a CPU or GPU trace with
positive samples and at least one bounce. In Rust, train the prepared
scene before rendering the frame.

```rust
use ironshot::{Camera, Frame, PathTracer, Scene, trace::Guiding};

fn render(scene: &Scene, camera: &Camera, frame: &mut Frame) {
    let tracer = PathTracer { samples: 32, bounces: 3, seed: 7 };
    let view = tracer.prepare(scene).with_guiding(
        camera,
        frame.aspect(),
        Guiding { paths: 65_536, ..Default::default() },
    );
    println!("Learned {} directional distributions", view.guiding_cells());
    view.render(camera, frame);
}
```

Use at least one indirect bounce. For a fixed scene, reuse the prepared
scene across progressive batches and nearby camera poses. Retrain after a
large camera move for better coverage. When combining guiding with
caustics, build the photon map before training.

| Setting | Default | Effect |
| --- | ---: | --- |
| `paths` | 65,536 | Training paths for the whole reference view. Zero disables guiding. |
| `cell_size` | 0 | Width in world units. Zero uses the view height at the target and the training budget. Larger cells share more observations. |
| `strength` | 0.7 | Maximum fraction of guided continuations. The implementation caps it at 0.95. |

Training costs time and can increase noise in uniformly lit scenes or
when too few paths find a useful direction. Compare at equal render time
when choosing settings. Areas without enough observations use ordinary
surface sampling. The guide applies to opaque, predominantly diffuse
surfaces. It leaves refraction, volume collisions, metals and subsurface
walks to their dedicated samplers.

## Estimator and repeatability

At each eligible training bounce, the tracer records the direction and
the subsequent contribution to the camera. It accumulates these values
in a spatial grid split by the dominant signed normal axis. Each cell
has 256 equal-solid-angle bins. A cell needs eight positive observations
to activate and reaches its requested strength at 32. The grid retains
at most 8,192 cells. Unseen regions remain sampleable.

For strength `a`, the continuation density is
`(1 - a) * p_surface + a * p_guide`. The tracer divides throughput by
that density for either sampling branch. It uses the same density for
both sides of multiple importance sampling with rectangular lights,
emissive meshes and HDR environments.

Training uses its own sample sequence and merges observations in path
order. A render uses the frozen distributions throughout, including
adaptive and progressive batches. Training samples are excluded from
the image and from the reported final sample count.

## Use guiding on a GPU

```sh
ironshot --gpu --trace 32 --bounces 3 --guide 65536 --studio strip -o guided.png
ironshot --gpu --ray-query --trace 64 --guide 65536 --multilayer --lighting-passes -o guided.exr
cargo run --release --no-default-features --features gpu --example guiding -- bounce.ppm 32 gpu 1024
```

In [the viewer](https://bherbruck.github.io/ironshot/), choose **WebGPU**, enable path tracing in **Studio**, then open **Camera & light paths → Path guiding**. Use a positive bounce count. Start with 4,096 training paths. Pause to refine. The status reports how many distributions were useful. The project saves the training budget per scene. The browser offers up to 65,536 paths and defaults to **Off**. Training can briefly pause the UI, particularly on animated shots.

In Rust, set `GpuPathTracer::guiding` to `Some(Guiding::default())` before rendering. Call `guiding_cells()` after the first pass. Both compute traversal and native ray queries sample the trained distributions. The CPU traces the training paths. The GPU reads the frozen table from an integer texture, with one distribution per spatial cell and normal orientation. The shader mixes it with the surface sampler for eligible reflections, including opaque layered finishes. Multiple importance sampling uses the mixture density. Glossy filtering continues to use the original material density.

Training happens again after a change to the scene, attachments, camera, seed, bounce depth, transparency, filter or guiding options. Repeated passes at the same settings reuse the distribution, including after an accumulation reset. Empty guides use the standard shader. Changing only the number of final samples does not invalidate the guide.

### A difficult indirect-light scene

![The same relief with standard sampling at left and path guiding at right](guided-bounce.png)

Both halves use 32 final paths per pixel. The GPU example measures linear RGB root mean squared error against a separately seeded standard render at 1,024 samples per pixel. The reference still contains noise. On an RTX 4090 with Vulkan, error fell from 0.5773 to 0.4260, a 26.2% reduction. The guide used 131,072 training paths and populated 79 cells.

| 192 × 128 view | Elapsed time across four runs |
| --- | ---: |
| Standard sampling | 8.13–8.23 ms |
| Guided, including training and upload | 23.45–26.90 ms |
| Guided, reusing the table with a fresh accumulation | 5.06–5.10 ms |

Both shaders were warmed before timing. Times include readback. First use can take much longer during shader compilation. Compare total time for your shot, especially if the camera moves between frames. This test measures equal final sample counts. It does not establish a general speedup.

## CPU measurements

[See both samplers at 32 samples per pixel](https://github.com/bherbruck/ironshot/releases/download/passes-preview/ironshot-guiding.png). For this 224 × 152 scene, we compared each half with the standard sampler at 1,024 samples per pixel. Set `RAYON_NUM_THREADS=8` and run the example above with 20, 32 and 1024 as the final argument.

| Sampler | Final samples per pixel | Total time | Mean absolute RGB error (0–255) |
| --- | ---: | ---: | ---: |
| Standard | 32 | 80.1–87.4 ms | 32.96 |
| Guided | 20 | 80.8 ms | 12.55 |
| Guided | 32 | 114.2–120.1 ms | 9.81 |

The x86-64 Linux runs under WSL include training time. The ranges cover four runs, with a single timing for guided 20. Error uses display RGB in the generated PPM. The reference shares a seed and some samples with the shorter renders and retains noise. This one scene measures the benefit of concentrating samples on narrow paths to light. Training can cost more than it saves on evenly lit scenes.
