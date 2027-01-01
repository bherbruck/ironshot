# Checking linked motion

[Edit the film](https://bherbruck.github.io/ironshot/#motion) · [Original 144-frame input](../../examples/bloodshot/motion.json) · [All frame measurements](motion-frames.csv) · [Interactive comparisons](https://bherbruck.github.io/ironshot/compare/#motion/frame84)

The parent runs at 30000/1001 fps and selects pictures from three 24 fps projects. Two projects use H.264 clips and one uses a still image. This test opens the original sources on all three paths. The built-in viewer demo uses VP9 copies for browser compatibility.

## Whole-film results

The [CSV](motion-frames.csv) compares independently exported 960 × 540 PNGs. `native` is Ironshot on Windows x64 and `browser` is Ironshot in headless Chrome on Windows. Both use [Ironshot acd792f](https://github.com/bherbruck/ironshot/tree/acd792fbcd8cdbed0213016d90b40f88358654ce). `reference` is Bloodshot 0.1.2 on Vulkan under Ubuntu. The first two sets of columns compare each Ironshot render to Bloodshot. The last two compare the two Ironshot renderers directly.

| Pair | Mean absolute error over all frames | Largest frame mean | Frame | Largest channel error |
| --- | ---: | ---: | ---: | ---: |
| Windows CLI and Bloodshot | 0.298 | 0.695 | 86 | 153 |
| Chrome and Bloodshot | 0.650 | 1.374 | 128 | 153 |
| Chrome and Windows CLI | 0.385 | 0.828 | 132 | 11 |

The largest single-channel difference occurred at pixel (901, 243) in [frame 138](https://bherbruck.github.io/ironshot/compare/#motion/frame138), along a slanted card edge. The offline viewer and GitHub Pages produced identical PNG bytes at all 144 frames on this machine.

Each comparison covers 74,649,600 pixels. RGB differences are measured on a scale from 0 to 255. The report also includes root mean squared error and block SSIM against Bloodshot. Every frame is opaque. The [measurement code](../../src/qa.rs) compares visible color, so the transparency tests below also check stored pixel values. Large static backgrounds can conceal local errors. These results measure decoding, transforms, timing and compositing of shared footage. They do not compare 3D light transport.

## Reproduce the measurements

Use a fresh directory, FFmpeg, ffprobe, Bloodshot 0.1.2 with Vulkan, Ironshot and a Chrome build with H.264. Set `CHROMIUM` to the browser executable and run the following from a repository checkout. The three sequences can live on different machines. Collect them under the same directory for the last command.

```sh
npm install --prefix web --no-save --package-lock=false playwright-core@1.66.1
mkdir -p work/pairs/reference
project=examples/bloodshot/motion.json
ironshot project render "$project" -o work/pairs/native
node web/tests/compositions.mjs dist/ironshot.html --compare --frames=work/pairs/browser
for n in $(seq 0 143)
do
  bloodshot project still "$project" --engine vulkan --at "$n" -o "work/pairs/reference/$(printf 'f%06d' "$n").png"
done
node web/tests/measure-motion.mjs work/pairs > work/pairs/results.csv
```

## Check transparent edges and independent clocks

Run `node web/tests/linked-frames.mjs ironshot-path dist/ironshot.html` with the path to the native executable. These small tests need no movie codec. The script converts each linked project and renders the original in the CLI. It then seeks backwards in the browser through both versions. The 35 frames gave 70 exact matches on the tested system. This checks the stored color of every pixel with nonzero coverage in either image. It ignores RGB at pixels where both alpha values are zero.

| Project | What can go wrong | Frames |
| --- | --- | ---: |
| [triple](linked/triple.json) | A shared canvas is reused at the wrong source time for a reverse or frozen shot | 13 |
| [alpha](linked/alpha.json) | Gaps and fractional coverage lose precision after a canvas round trip | 10 |
| [crop](linked/crop.json) | Placement and animated crop alignment drift while rotating | 8 |
| [steps](linked/steps.json) | A held key changes one frame late on either clock | 4 |

For matching upstream stills, run `bloodshot project still web/tests/linked/steps.json --at 1 --engine vulkan --transparent -o step.png`. The four hold frames matched exactly. Across the other three synthetic projects, frame-average RGB error was at most 0.659 levels against Bloodshot. Decoder and device differences can affect results.
