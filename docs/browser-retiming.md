# Edit a speed ramp

[Open the coupling study](https://bherbruck.github.io/ironshot/#retime) · [Watch the result](https://bherbruck.github.io/ironshot/compare/#retime/play) · [Compare frame 48](https://bherbruck.github.io/ironshot/compare/#retime/frame48) · [Source project](../examples/bloodshot/retime.json)

The six-second assembly starts at half speed, reaches twice normal speed and slows to half speed again. The 15 keys use exactly 144 source pictures in 144 timeline frames. The study is silent. The movie on the right is a rendered plate. To change the camera or parts, render a new plate from [the animated model](../examples/coupling.glb).

![Frame 48 of the assembly, with a speed curve and playhead](compare/retime-frame48.png)

## Make an edit

1. Open the study at the **rush** marker. With **assembly** selected, choose **Ramp · 15 keys**. Frame 48 uses source picture 31. Both counts start at zero.
2. Drag a point or select key 5 at frame 45. Change **Speed ×** from `17/16` to `1/2`. Fractions preserve exact speeds. Decimal input accepts up to six places. The valid range is 1/16× to 16×.
3. Choose linear interpolation or hold the current speed until the next key. Double-click the graph to add a key. **Source in** skips whole source pictures. **Curve offset** skips time along the speed curve. The dialog checks the required source length before it applies an edit.
4. Leave **Update chart layers** enabled for this study. **Apply ramp** updates the video timing and redraws the regular vector and text layers that describe the curve. The moving dot follows the new keys. **Undo** restores both. Editing the JSON by hand requires updating the artwork separately.

Save an `.ironshot` project to keep editing. For the native CLI export the film ZIP, extract it, and run these commands in the extracted directory.

```sh
ironshot project still film.json --at @rush -o rush.png
ironshot project render film.json -o retimed.mp4
```

## Picture and sound

The browser and CLI use the [same Rust calculation](../src/plate/ramp.rs) to integrate rational speeds. A picture uses an integer frame index. Sound uses continuous source time through the end of the last frame. Trims advance the curve offset. Reverse playback or a different playback rate can bake the result to ordinary picture keys on export. Clear existing plate time keys and any seconds offset before authoring a new ramp.

Bloodshot v1 ramps use an image sequence at the project rate or a constant-rate movie. Use `"audio": false` for silent ramps. For movie sound set `"audio": true` and `"sound": "varispeed"` inside `ramp`. Pitch changes with speed. This short example needs at least 12 source pictures at the project rate.

```json
{
  "version": 1, "rate": "24", "size": [640, 360],
  "media": { "shot": "shot.webm" },
  "clips": [{
    "id": "clip", "src": "shot", "track": 0, "at": 0, "duration": 12,
    "audio": true,
    "ramp": {
      "sound": "varispeed",
      "keys": [{"at": 0, "speed": "1/2"}, {"at": 12, "speed": "3/2"}]
    }
  }]
}
```

**Retime matching sound** is available when exactly one movie strip matches the picture, the time span and the previous clock. Independently trimmed or shifted sound stays independent. Changes to paired picture and sound can be undone together. Native JSON uses `plate_clock`, `plate_ramp` and per-frame sound keys. A portable project retains the link when the movie is present. The film ZIP stores a separate stereo WAV, so reopening it preserves the mix and treats that strip as independent.

Ordinary v1 movie clips try to load sound unless muted. An unavailable implicit track can produce a warning. Explicit audio requests require a decodable track. Linked compositions remain picture-only. Gain automation, equal-power fades and signed 48 kHz sample offsets are supported. Use sample offsets on normal-speed material.

## Decoder limits

- Ramps need a readable picture clock. Supported inputs include standard WebM and unfragmented MP4 or MOV. Variable frame rates, complex edit lists and laced WebM packets can prevent indexing. Codec availability depends on the browser.
- The decoded 48 kHz stereo float WAV has a 32 MiB limit per asset, roughly 87 seconds. Trim long recordings first. Standard mono and stereo WebM Opus use WebCodecs where available. Other supported tracks use Web Audio and can differ in priming or resampling from FFmpeg.
- The browser sample uses WebM. The source JSON uses H.264. Browser and native decoders can round colors differently. Text rasterization varies with fonts and platform.

## Verification

The [11 still pairs](https://bherbruck.github.io/ironshot/compare/#retime/frame48) compare the Windows CLI against Bloodshot 0.1.2 on Vulkan under Linux. Both used the same H.264 source and explicit DejaVu Sans Bold and DejaVu Sans Mono files from the browser bundle. To reproduce, place those files beside the project, replace every bold text source's weight with `"font": "DejaVuSans-Bold.ttf"` and replace `"mono"` with `"DejaVuSansMono.ttf"`. The mean absolute RGB difference ranges from 0.723 to 0.731 on a 0–255 scale. The peak is 233 at the lower text edges. These figures describe the stills, before movie encoding.

Across all 144 stills, mean RGB error averaged 0.7266 and reached 0.7341 at frame 65. These comparisons retain the default smooth glyph edges. For a closer match to Bloodshot's tracked lettering, select each tracked title and disable **Smooth edges**. Static labels use different hinting on each platform.

With FFmpeg, FFprobe, Chromium and Playwright Core installed, run the [browser integration test](../web/tests/ramps.mjs).

```sh
node web/tests/ramps.mjs path/to/ironshot dist/ironshot.html
```

The test seeks backward over 11 pictures through v1, portable, native JSON and film ZIP imports. It edits and undoes linked sound, checks the mixer before lossy encoding, and compares zero and negative starting Opus packet timestamps to native output. On the tested Chromium build, PNG sequences matched exactly, the largest movie channel difference was 3, and stereo mean absolute sample error was below 0.00000018.
