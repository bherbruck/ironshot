# Comparing tracked artwork

[Inspect the plane](https://bherbruck.github.io/ironshot/compare/#pin/frame36) · [Inspect the mesh](https://bherbruck.github.io/ironshot/compare/#weave/frame24) · [Use a tracking file](https://github.com/bherbruck/ironshot/blob/main/docs/project-pins.md)

Ironshot on Windows and Bloodshot 0.1.2 on Linux with Vulkan rendered every frame of two original motion studies. Each pair uses the same JSON, observations and explicit DejaVu fonts. The measurements use the PNGs before movie encoding. All frames are 960 × 540 at 24 fps.

| Study | Frames | Mean absolute RGB difference out of 255 | Range of frame means | Lowest block SSIM |
| --- | ---: | ---: | ---: | ---: |
| [Plane](pin.csv) | 144 | 0.598 | 0.563–0.685 | 0.99449 |
| [Surface](weave.csv) | 96 | 0.928 | 0.893–0.975 | 0.99254 |

A small mean can hide a visible edge error. On the [board at frame 0](https://bherbruck.github.io/ironshot/compare/#pin/frame0) the largest channel error was 211 at (553, 366) in the nameplate. On the [grid at frame 5](https://bherbruck.github.io/ironshot/compare/#weave/frame5) it was 218 at (814, 211). [Frame 2](https://bherbruck.github.io/ironshot/compare/#weave/frame2) had the largest mean error on the grid. Switch to the difference view to see where the outlines diverge.

These are synthetic tracks. They exercise projection, interpolation, clip effects and rasterization. They do not measure how well a tracker follows a real object through a camera move.

## Repeat the measurements

Extract [tracking-source.zip](https://github.com/bherbruck/ironshot/releases/download/pins-preview/tracking-source.zip). Use Python 3, Ironshot and an installed Bloodshot 0.1.2 executable. The two programs can run on different machines if the reference and candidate folders are brought together before the last command.

```sh
mkdir -p reference
for study in pin weave; do
  count=144
  if [ "$study" = weave ]; then count=96; fi
  ironshot project render "matched/$study.json" -o "$study-frames"
  for frame in $(seq 0 $((count - 1))); do
    bloodshot project still "matched/$study.json" --at "$frame" --engine vulkan -o "reference/$study-$frame.png" || exit 1
  done
  python3 check-events.py "$study-frames" reference "$study-measured.csv" --study "$study"
done
```

The original projects use platform fonts. The matched versions specify the same fonts on both platforms. Use the original versions with [check_samples.py](https://github.com/bherbruck/ironshot/blob/main/scripts/check_samples.py) to compare source timing and UV positions. Six tracking cases add 672 rows to the 1,572 other samples.

## Check the browser

Opening the two studies on GitHub Pages, saving the viewer project and reopening it yielded identical PNG files at the selected frames. After exporting the browser film ZIPs and rendering them in the Windows CLI, the mean RGB differences were 0.056 at drawing frame 36 and 0.148 at mesh frame 24. The viewer uses bundled fonts. Browser and desktop compositing and text handling can differ.

The archive also includes four short variations of the ribbon under `matched/`. The synthetic bake uses 9 × 9 control fields and 33 × 33 relief samples. The two colored paths carry the print finish. Run `python3 matched/print.py` to regenerate the test files in place. For example, render foil with the following command.

```sh
ironshot project still matched/foil.json --at 3 -o foil.png
```

For the browser, select one finish JSON, both `weave.track` and `print.track`, and the two bold and mono font files. Export a PNG at frame 3 at the project resolution. The live viewer with GPU disabled and the Windows build matched all pixels for each of ink, embroidery, vinyl and foil. These four checks compare Ironshot to itself across platforms. [Bloodshot's cloth and print effects require Metal](https://github.com/anomalyco/bloodshot/blob/b3410cf13dd76f8be7ca1764714662fd9fe2e0d2/docs/cloth.md), so their appearance against Bloodshot remains unverified.
