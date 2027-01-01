# A moving projection lens

[Try the WebGPU demo](https://bherbruck.github.io/ironshot/#lens) · [Compare with Cycles](https://bherbruck.github.io/ironshot/compare/#lens/query) · [Watch the six-second loop](lens.mp4) · [Download the model](../../examples/lens.glb)

![A blue glass lens projects a five-lobed pattern onto a ceramic plate](lens-query.png)

## Where the images differ

The projection comes from the shape and orientation of the [glass element](../../examples/lens.py). The plate has no baked projection. The [Cycles render with Shadow Caustics](lens-cycles.png) and the [Ironshot photon map](lens-query.png) agree on the position and broad outline of the pattern. Ironshot gives it a cyan tint, softens the edges and loses fine structure inside the lobes. The background, contact shadows and reflections differ too.

For controls, compare [Ironshot without photons](lens-off.png) and [Cycles with the exported defaults](lens-default.png). Neither control resolves the five lobes at this budget. The standard Cycles bridge does not set the caster, receiver and light switches. For this comparison we enabled those switches on the exported Blender scene with [shadow.py](shadow.py).

## Frame 0

Each renderer used camera 0, 960 × 540, 64 camera samples, eight bounces and denoising. The three photon runs launched 262,144 paths with automatic radius. The reference was Blender 4.2.0 Cycles on OptiX. Native GPU tests used Vulkan on the same RTX 4090. All six renders were saved as linear EXRs. [grade.py](grade.py) applied Blender's AgX transform with identical exposure and no dithering to every image. Browser images and direct CLI PNGs can differ from this display transform.

| Compared with Cycles Shadow Caustics | Mean absolute RGB error | RMS | Peak | Block SSIM |
| --- | ---: | ---: | ---: | ---: |
| [Hardware ray queries](lens-query.png) | 11.354 | 15.442 | 168 | 0.93567 |
| [GPU compute](lens-gpu.png) | 11.354 | 15.442 | 168 | 0.93568 |
| [CPU](lens-cpu.png) | 11.431 | 15.497 | 168 | 0.93306 |
| [Hardware ray queries without photons](lens-off.png) | 13.019 | 17.441 | 154 | 0.91650 |

Errors are in 8-bit levels. The largest difference for each photon render is at (550, 323) on the projection. Averaging over the entire frame can obscure local differences. This study measures one lens and one lighting setup.

## All 144 poses

For a lower-cost motion check, we compared three **Ironshot** paths at 640 × 360, four camera samples, eight bounces, 65,536 photons, automatic radius and spatial denoising. These are CLI PNGs before video encoding with the same native display settings. Each of the [432 rows](lens-frames.csv) records one comparison, with the loop change in frame 0. Change error compares the signed RGB difference from the preceding frame at each pixel.

| Candidate vs reference | Mean RGB error | Mean change error | Worst frame mean | Peak channel error |
| --- | ---: | ---: | ---: | ---: |
| Ray queries vs CPU | 1.3810 | 1.0991 | 1.4834 | 243 |
| GPU compute vs CPU | 1.3812 | 1.0994 | 1.4831 | 243 |
| GPU compute vs ray queries | 0.0129 | 0.0252 | 0.0154 | 158 |

The separate [movie](lens.mp4) uses ray queries at 960 × 540, 32 camera samples, 262,144 photons and 24 fps. See [the rendering guide](../caustics.md) to change the budget.

## Repeat the study

Run from a fresh checkout at the repository root with the GPU-enabled CLI and Blender 4.2. The commands below use a POSIX shell and write to the current directory. The scripts operate on the local scene produced here. Check the output filenames before running.

```sh
shot() {
    ironshot examples/lens.glb --clip 0 --gltf-camera 0 --frames 144 --fps 24 \
        --at 0 --width 960 --height 540 --trace 64 --bounces 8 --denoise "$@"
}
shot --gpu --ray-query --caustics 262144 -o query.exr
shot --gpu --caustics 262144 -o gpu.exr
shot --caustics 262144 -o cpu.exr
shot --gpu --ray-query -o off.exr
shot -o scene.blend
blender --factory-startup -b --disable-autoexec scene.blend --python-exit-code 1 -P docs/compare/shadow.py
for name in shadow scene
do
    ironshot "$name.blend" --gpu --trace 64 --denoise --width 960 --height 540 -o "$name.exr"
done
blender --factory-startup -b --disable-autoexec shadow.blend --python-exit-code 1 -P docs/compare/grade.py
ironshot measure lens-query.png lens-shadow.png

sequence() {
    ironshot examples/lens.glb --clip 0 --gltf-camera 0 --frames 144 --fps 24 \
        --width 640 --height 360 --trace 4 --bounces 8 --denoise --caustics 65536 "$@"
}
sequence -o cpu
sequence --gpu -o gpu
sequence --gpu --ray-query -o query
ironshot qa query --reference cpu --loop
ironshot qa gpu --reference cpu --loop
ironshot qa gpu --reference query --loop
```
