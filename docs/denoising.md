# Denoising a preview or final frame

In the [viewer](https://bherbruck.github.io/ironshot/#celadon), pause playback and open **Camera & light paths**. Choose a sample budget and toggle **Denoise**. WebGPU filters the current image in linear light using object IDs, coverage, depth and color. Turning it off restores the raw accumulation. Sampling can continue without a restart. The CPU browser fallback preserves the setting when saving a project and shows a raster preview.

## Native rendering

```sh
ironshot --project examples/celadon.json --at 57 --gpu --trace 48 --bounces 5 --width 960 --height 540 --vignette 0.16 --bloom 0.042 --log-contrast 1.03 -o rim.png
ironshot --studio focus --at 19 --trace 16 --denoise -o focus.png
ironshot --studio focus --at 19 --gpu --trace 16 --oidn --oidn-device cuda -o focus-cuda.png
```

* **Built-in** uses a guided à trous filter on CPU, including for native GPU readback. Its strength tapers as the sample count increases to preserve detail. Adaptive sampling uses conservative settings because the requested cap can exceed the actual samples. The existing temporal filter remains a separate option.
* **Open Image Denoise** uses an optional [OIDN 2 runtime](https://www.openimagedenoise.org/documentation.html). Set `IRONSHOT_OIDN` to the absolute path of a trusted library, or set `IRONSHOT_BLENDER` to the absolute path of a Blender executable with a compatible adjacent runtime. The runtime and device modules must be installed together. Ironshot does not bundle them or accept executable paths from a project. An explicit missing runtime or unsupported device produces an error.
* **Device choice** is independent of tracing. `--oidn` defaults to CPU and implies denoising. Choose `auto`, `cpu`, `cuda`, `sycl`, `hip` or `metal` with `--oidn-device`. Availability depends on the runtime and hardware. CPU and CUDA were tested with Blender 4.2 on Windows. GPU filtering currently includes a host round trip.
* **Film clips** accept `"denoise": true` or `false` on a 3D shot. Omission inherits the command-line setting. Raster previews ignore the flag. OIDN cannot be combined with temporal filtering, lighting passes or the external Cycles renderer.

Rust hosts can use `GpuPathTracer::set_denoise` and `refresh` for live resolves. Lighting pass capture remains unfiltered. With the native `oidn` feature, use `denoise::Oidn::spatial` on a frame with linear RGB enabled. The guides reconstruct albedo and world normals from center picks, including shared CAD face labels. These guides describe the first surface. A reflection, refracted background or out-of-focus highlight can still lose detail.

## Projection lens at frame zero

Mean absolute RGB error in 8-bit display levels against the [Cycles Shadow Caustics reference](compare/lens-cycles.png). The same 960 × 540 pose, eight bounces, 262,144 photons, RTX 4090 Vulkan ray queries and Blender AgX display transform were used throughout. OIDN ran on CPU.

| Samples | Raw | Guided | OIDN |
| ---: | ---: | ---: | ---: |
| 4 | 3.685 | 2.307 | 1.889 |
| 16 | 2.269 | 1.747 | 1.610 |
| 64 | 1.658 | 1.531 | 1.490 |

At 64 samples, the [earlier guided image](compare/lens-query.png) measured 1.960 with a peak difference of 168. The new guided image peaks at 181 and OIDN at 170. Both reduce average error while some individual pixels differ more. The measurement includes renderer and sampling differences. It does not measure temporal stability.

To repeat the test, follow the [lens study](compare/lens.md), keeping the same reference EXR and transform. Vary `--trace` and use no filter, `--denoise` or `--oidn` for each run. Compare each graded PNG to the reference with `ironshot measure`.
