# Event cues compared with Bloodshot

[Play the six-second edit](https://bherbruck.github.io/ironshot/compare/#events/play) or [compare frame 48](https://bherbruck.github.io/ironshot/compare/#events/frame48). In the [interactive viewer](https://bherbruck.github.io/ironshot/#events), select an occurrence in the cue list to seek to its project frame.

## What was measured

Ironshot on Windows and Bloodshot 0.1.2 with Vulkan on Linux rendered 144 frames at 960 × 540 and 24 fps. Both used the same H.264 assembly movie and explicit DejaVu fonts. Each pair of uncompressed pixel arrays came from the two PNG sequences, before any delivery encoding. The web viewer uses a WebM proxy and was checked separately for cue timing.

Across 144 frames the mean absolute difference was **0.872 RGB levels out of 255**. Frame means ranged from 0.854 to 0.980. [Frame 53](https://bherbruck.github.io/ironshot/compare/#events/frame53) had the largest mean difference. [Frame 17](https://bherbruck.github.io/ironshot/compare/#events/frame17) had the lowest block SSIM at 0.98547. The peak channel error was 195 at (85, 53) on the text in every frame.

The [per-frame measurements](https://github.com/bherbruck/ironshot/blob/main/docs/compare/events.csv) include the worst pixel and block SSIM. The comparison gallery shows 13 pairs including both sides of the skipped contact at frames 65 and 66. Check the top-left lettering at full resolution. Default platform fonts increased the error at frame 48 from 0.868 to 4.716 RGB levels.

## Reproduce the comparison

Extract [events-source.zip](https://github.com/bherbruck/ironshot/releases/download/events-preview/events-source.zip) and run these commands from the extracted directory. Install FFmpeg and ffprobe, Python 3, Bloodshot 0.1.2 and the Ironshot CLI. The two renders can run on separate hosts. Copy both directories to the same machine before measuring.

```sh
ironshot project render matched/events.json -o native
mkdir -p reference
for frame in $(seq 0 143); do
  bloodshot project still matched/events.json --at "$frame" --engine vulkan -o "reference/$frame.png" || exit 1
done
python3 check-events.py native reference measured.csv
```

Use the root `events.json` for a platform-default comparison. The `frames` directory contains the same 13 pairs shown in the gallery. The [sampler checks](https://github.com/bherbruck/ironshot/blob/main/docs/project-events.md#reproduce-the-sampler-checks) compare timing and projected coordinates separately from pixel accuracy. These results apply to this edit and these render settings.
