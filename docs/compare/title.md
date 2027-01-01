# Title motion against Bloodshot

[Play the edit](https://bherbruck.github.io/ironshot/compare/#title/play) or [inspect a frame](https://bherbruck.github.io/ironshot/compare/#title/frame6). Pause the movie and select **Compare nearest frame**. Drag the slider to compare the same moment in both engines. **Difference ×8** amplifies the absolute channel differences.

The [source timeline](../../examples/bloodshot/coating.json) has 16 clips on a 960 × 540 canvas at 24 fps. The picture is the same [coated coupling](../gpu-iridescence.md) movie in both engines. This test measures the composite, including the effect of decoding, placement, text, transparency and resampling. It does not test path tracing against Bloodshot. The movie player shows the encoded Ironshot edit. Measurements use independent PNG renders before movie encoding.

## Results

Ironshot on Windows and Bloodshot 0.1.2 on Linux with Vulkan rendered the same v1 input. The first frame starts with the title hidden. The following frames sample the moving group, letter reveal, seated assembly and final frame. The first eight pairs use identical DejaVu font files. RGB errors are in 8-bit levels over the entire frame. The large dark area and shared product video reduce the average. Look at the high-contrast lettering for the largest errors.

| Frame | Mean absolute error | RMS | Peak | Peak location | Block SSIM |
| ---: | ---: | ---: | ---: | --- | ---: |
| 0 | 0.248 | 3.744 | 189 | 144, 54 | 0.9978 |
| 3 | 0.811 | 7.039 | 189 | 144, 54 | 0.9871 |
| 6 | 0.861 | 7.532 | 217 | 124, 389 | 0.9898 |
| 9 | 0.845 | 7.248 | 219 | 186, 385 | 0.9896 |
| 14 | 0.813 | 7.106 | 198 | 105, 420 | 0.9909 |
| 26 | 0.836 | 7.915 | 234 | 130, 383 | 0.9887 |
| 72 | 0.847 | 7.916 | 234 | 130, 383 | 0.9886 |
| 143 | 0.838 | 7.915 | 234 | 130, 383 | 0.9887 |
| [26 with platform fonts](https://bherbruck.github.io/ironshot/compare/#title/system) | 5.497 | 31.992 | 246 | 216, 158 | 0.9267 |

## Reproduce

In a copy of [examples/bloodshot](../../examples/bloodshot), save this Python script beside `coating.json`. Place the three DejaVu files in the same directory on both machines. The example maps the semibold weight to the bold face explicitly.

```python
import json
from pathlib import Path

edit = json.loads(Path("coating.json").read_text())
for source in edit["media"].values():
    if isinstance(source, dict) and source.get("type") == "text":
        weight = source.pop("weight", "regular")
        face = "Mono" if source.get("font") == "mono" else "-Bold" if weight != "regular" else ""
        source["font"] = f"DejaVuSans{face}.ttf"
Path("matched.json").write_text(json.dumps(edit))
```

Run the render commands on the respective hosts and copy their outputs together for measurement. Use the original `coating.json` to test the platform fonts.

```sh
ironshot project still matched.json --at 6 -o frame6.png
bloodshot project still matched.json --at 6 -o reference6.png --engine vulkan
ironshot measure frame6.png reference6.png
```

The DejaVu files can be identified by SHA-256.

```text
ae7b7855e115a5966d8b1b3f80f254ccc117ec86f9965e202ee2940453837280  DejaVuSans.ttf
5c1247acef7f2b8522a31742c76d6adcb5569bacc0be7ceaa4dc39dd252ce895  DejaVuSans-Bold.ttf
c805f9436dbc268644c1d9584f01a601a653e028e08fd74b9b949f6cf8304d88  DejaVuSansMono.ttf
```
