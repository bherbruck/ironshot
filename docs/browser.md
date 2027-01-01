# Browser viewer

[Open the live viewer](https://bherbruck.github.io/ironshot/). GitHub Pages serves the same file as the offline download. Pushing an updated `dist/ironshot.html` to main deploys it automatically.

Download [ironshot.html](../dist/ironshot.html) using GitHub's download button and open the saved file in a browser. The page embeds Rust WebAssembly, shaders, controls, notices and a six-second [coupling assembly](https://bherbruck.github.io/ironshot/#coupling). It makes no network requests and needs no server. The bearing and gears are generated at runtime. The F6 coupling uses an embedded animated GLB converted from [STEP](step.md) before packaging.

The viewer starts paused at the first frame. Choose a scene and press Space to play. Open a local static model for a turntable animation. For animated glTF or GLB, choose a clip and inspect its node transforms, joint skinning and morph weights. Model data stays in the browser.

| Control | Action |
| --- | --- |
| Space or play button | Start or pause |
| Left / right arrows | Step one frame |
| Timeline | Seek to an absolute pose |
| Animation clip | Switch between animations in a local GLB or glTF |
| Studio → Model scene or Model camera | Choose a glTF scene or view through an authored camera when available |
| Sequence | Arrange shots on picture tracks, trim, change speed and add transitions |
| Sequence → + Plate | Add a local still image or movie to the timeline |
| Plate → Pass, EV and Film | View an EXR pass, adjust plate exposure and choose a tone map for the film |
| Sequence → Layers | Overlay a scene, reorder tracks, adjust opacity and add gaps or fades |
| Sequence → Audio | Place WAV files, trim and mix clips, preview sound or include it in a WebM |
| Clip time | Enter seconds and press Enter to inspect an exact pose |
| Loop | Repeat the clip or stop at its final key |
| Drag or touch | Orbit relative to the image |
| Wheel, pinch, + or − | Zoom |
| R, double click or fit button | Reset view |
| Projection | Perspective or orthographic |
| K or diamond beside zoom | Add or update a camera key at the displayed frame |
| Timeline diamonds | Jump to recorded views |
| Camera keyframes | Edit transitions, framing and key timing, or save and reopen a camera track |
| Backend | Switch between available renderers |
| Studio | Change materials, lighting, environment strength, rotation, ground plane and exposure |
| Save project | Download the current scene and its assets as a single `.ironshot` file |
| Open project, Open file or drop | Restore a viewer project or open a local model |
| Studio → Film JSON · Bloodshot v1 | Open a Bloodshot edit or native film, package local media and change the frame rate |
| Pick part | Select one visible instance to edit its finish |
| HDR | Load a local Radiance panorama, up to 16 MiB and 4,194,304 pixels |
| Quality | Choose 32, 64, 128, 256 or 512 paths per pixel, or turn refinement off |
| Camera & light paths | Set secondary bounces, aperture and focus distance |
| Pick focus on model | Click or tap a visible model surface to set the focal plane |
| PNG size | Use the current view or request a long edge of 960, 1280, 1920, 2560 or 3840 pixels |
| Export PNG | Save an image without the controls |
| Looping GIF or WebM movie | Render one complete animation from frame zero |
| Escape | Cancel a pick, cancel an export or close Studio |

The WebGPU path submits the same Rust preview pipeline and WGSL shaders as the desktop renderer. A fullscreen triangle transfers the color attachment to the browser surface. A separate Canvas2D surface uses the Rust CPU rasterizer compiled to Wasm when WebGPU is unavailable, initialization times out, or the device is lost. CPU playback uses a smaller image budget to keep interaction responsive. Browser playback samples absolute time and can skip frames on slower devices.

On a supported WebGPU device the image starts refining after 280 ms of stillness. Moving the view or playing the animation returns to rasterization. GPU preview samples material maps. Refraction, area-light shadows and indirect reflections resolve during path tracing. CPU fallback uses rasterization only.

[Try Focus](https://bherbruck.github.io/ironshot/#focus) to start at frame 19. Under **Studio**, adjust **Panel shape** and **Beam spread**. [Area lighting](area-lights.md) explains these settings and how to carry them into native renders.

## Save and reopen a project

Choose **Studio → Save project** to pause at the displayed frame and download a self-contained `.ironshot` file. To continue on another machine, open the viewer and drag the file onto the viewport. You can also use **Open file** or **Studio → Open project**. The viewer checks the file and prepares its scene before replacing your work. Save your current project first if you want to return to it later.

**A project includes the original local model and any loaded HDR panorama.** This includes embedded textures and all clips in a GLB or glTF. The viewer keeps the loaded panorama available even when a different lighting preset is selected. Check the asset reminder in Studio before sharing a file. Saving a built-in scene excludes a local model left in the scene menu.

The project restores the active scene and animation clip, frame or exact clip time, loop and speed, camera and lens, camera keys for all edited clips of that model, pending camera adjustments, lighting, floor, assembly and part finishes, and render and export settings. Playback resumes paused. The viewer fits the view to the current window and restarts path tracing. For matching framing use the same viewport proportions. A device without WebGPU falls back to CPU preview. If the browser cannot encode WebM, it selects GIF.

If you have added shots, **Save project** includes every shot, its assets, the editable source, the sequence playhead, speed and selection, even when the sequence panel is closed. Unused menu entries, undo history and rendered frames are excluded. The [native film CLI](film.md) uses a separate JSON project format. For a camera-only exchange use **Camera keyframes → Save JSON**.

### Viewer file format

Version 1 uses an eight-byte ASCII `IRONSHOT` signature followed by five little-endian unsigned 32-bit integers. The fields are version, UTF-8 JSON settings length, model length, HDR length and CRC-32 over the concatenated payload. The three sections follow in that order, uncompressed. A missing asset has zero length. The checksum detects accidental damage. It does not authenticate a file.

The reader checks all section lengths before allocating their contents. Single scenes use version 1 with limits of 2 MiB of settings, 128 MiB of model data and 16 MiB of HDR data. Normal mesh, image, animation and camera-key limits still apply. Other camera tracks are checked against their clip lengths on first use.

Sequences use version 2 with the same header. JSON holds the source, edit state, ordered shots and byte lengths for the pooled assets. The model and HDR sections contain the corresponding concatenated files. Multiple shots from the same loaded file share one copy. Limits are 4 MiB of settings, 256 MiB of models and 32 MiB of HDR data, with the same per-file limits as version 1. The viewer stages each shot in turn before switching projects. During playback it caches at most two decoded shots alongside the source.

Sequences containing audio without plates use version 3. An additional little-endian 32-bit length after the CRC brings the header to 32 bytes. The original WAV files follow the HDR section and participate in the checksum. The JSON manifest stores file sizes, names and each clip's reference into this pool. Copied clips share one file. **Saving includes the entire WAV file, even for trimmed clips.**

Sequences with file-backed plates use version 4. A little-endian 32-bit plate byte count at offset 32 extends the header to 36 bytes. The preceding WAV count may be zero. The final section concatenates the original media files in the order listed in the JSON `plates` table. The payload checksum includes this section. Image sequences hold ordered references to that table. Shared references reuse one copy of a file. Solids store linear RGBA in the JSON settings and need no media section. **Projects and film ZIPs include complete original movies, including trimmed footage, audio tracks and metadata.**

## Edit a sequence

1. Click **Sequence** in the header. In **Source**, choose a scene, animation clip, view and studio settings. Record any pending camera adjustment with **K**. Select **Add shot** to capture this source, including its entire camera track.
2. Switch scenes or clips, adjust the view and add another shot. Each shot keeps its own settings. The row under the shots edits the selected shot. On narrow screens scroll the row sideways for the remaining controls.
3. Enter inclusive **In** and **Out** frame numbers. **Speed** changes the shot's duration. A negative speed reverses it. Use the arrows to reorder shots, the copy button to duplicate a shot or the trash button to remove it. Undo restores the previous edit.
4. For a shot after the first, choose **Entry**. **Cut** starts on the next frame. **Dissolve**, **Wipe** and **Dip to black** overlap the previous shot by up to the requested frame count. The shot label shows the effective overlap. The viewer reserves one frame outside transitions in each shot, so a single-frame shot always cuts.
5. Select a shot to jump to its first frame, or choose **Sequence** beside **Source** to return to the sequence playhead. The shared transport, clock, scrubber and export controls now operate on the complete sequence. The speed beside the transport scales the whole sequence independently of individual shots. Open **Studio** to set the output format and render quality.

Choose **Edit source** to load the selected shot into the source editor. This replaces the current source. Change its camera keys, clip or look and press **Replace** to update the shot. Switching to **Source** alone returns to the previous source without loading the selected shot. Closing the panel also returns to Source.

Sequences support up to 32 picture tracks, 32 shots in total and 72,000 frames. The default is 24 fps. Change **Studio → Film JSON · Bloodshot v1 → Sequence fps** to set the sequence clock without changing frame numbers. Preview and export evaluate the same absolute frame plan.

Enter a whole number, a fraction such as `30000/1001`, or a decimal. Both **Sequence fps** and **Plate fps** accept rates from 1 to 240 fps. The shortcuts `23.976`, `29.97`, `47.952`, `59.94` and `119.88` select the exact NTSC ratios with denominator 1001. The field shows the reduced fraction after you press Enter. To specify exactly 29.97 instead, enter `2997/100`. A 30,000-frame sequence at `30000/1001` lasts 1,001 seconds at normal speed.

### Layer shots

1. Add a shot, choose **Sequence** and seek to the first frame of the overlay. Open **Layers**. Click **Overlay** to copy the selected shot onto a new track at the playhead. To overlay a different scene, switch to **Source**, prepare the view and click **Overlay** there. **Add shot** appends to the selected track.
2. The top row draws last. Select a shot and use the arrows next to its track number to raise or lower the entire track. **Transparent** removes the world background. A ground plane remains visible until you turn it off in the source and replace the shot.
3. Set **Opacity** as a percentage. **Gap** inserts empty frames before a shot and removes its incoming transition. On the first shot it sets the track's start frame. A fresh transition removes the gap.
4. Enter **Fade in** and **Out** in sequence frames. Fade-in starts at zero opacity on the first frame. Fade-out reaches zero at the exclusive end. Fades multiply the shot's opacity, including during transitions.

Transitions mix within each track before the result covers lower tracks. CPU rendering applies each shot's exposure, composites premultiplied scene-linear colors and applies the first active shot's tone map once. WebGPU returns graded 8-bit pixels, which the viewer converts back to linear display light for compositing. Traced layers each complete their sample budget before the viewer displays the refined composite. Preview can skip frames while decoding assets. PNG preserves uncovered pixels and partial opacity. The preview, WebM and GIF show uncovered areas over black.

### Add images and video

1. Choose **Sequence → + Plate** or drop a PNG, JPEG, Radiance HDR, OpenEXR or movie into the viewer. This appends the file to the selected track. To start a new track at the current frame instead, use **Layers → Overlay plate**. A still defaults to four seconds when appended and fills the remainder of the edit as an overlay.
2. Select the shot and set **In**, **Out** and **Speed** as for a model. **Offset** advances the source in seconds before trimming. Moving the offset forward can shorten the available range. **Plate fps** samples the movie at a fixed cadence from 1 to 240 fps. It defaults to the sequence rate at insertion. A movie's embedded audio stays muted. Import a WAV separately for sound.
3. **Contain** shows the whole image. **Cover** fills the frame and crops the excess. **Stretch** matches the output aspect ratio. After fitting, adjust **Scale** and set the center with **X** and **Y** as percentages from the upper left. Pause and drag in the preview to move the selected plate. Release to apply the outlined placement. **Reset fit** restores the centered, contained image.
4. Use **Layers** to adjust opacity, gaps, fades or track order. To put a 3D model over a movie, position the model on the upper track and check **Transparent** on that shot. PNG alpha and space outside the image let lower layers show through. Preview, stills and movies use the same placement and source timing.

The viewer accepts local WebM, MP4, M4V and MOV files when the browser can decode and seek the video. Use SDR footage. The viewer caches up to four browser decoders and seeks on demand. Long intervals between video keyframes can slow preview. Export waits for each requested sample.

### Grade an HDR plate

1. Add an `.hdr` or `.exr` still as a plate. To light a model with a panorama instead, use **Studio → Load HDR lighting**.
2. For EXR, choose **Pass**. The default reads root RGB or the first `Combined` group. Named RGB and XYZ groups display in color. Choose an individual channel such as `Depth.Z` to see it in grayscale. The viewer assumes scene-linear RGB with premultiplied alpha, with opaque coverage when alpha is absent. It uses the largest resolution of flat, equally sized parts and the first matching layer for repeated names. It does not transform color primaries or normalize data channels.
3. Change **EV** on the selected shot. Each stop doubles or halves linear RGB before compositing and leaves alpha unchanged. For example, setting −3 EV takes a value of 4 to 0.5. The range is −32 to +32 stops. This control also works on SDR plates.
4. Choose **Film → Clip** for direct display or **AgX** to roll off highlights. This setting applies once to the entire film after filtering, fades, transitions and layer blending. The default for a new plate sequence is **Clip**. Save a portable project to keep the original source files and edit different channels later.

Rust decodes HDR and EXR directly into floating-point pixels in Wasm. Samples above white survive exposure, placement and compositing. PNG, JPEG and video use 8-bit sRGB converted to linear light before filtering. GPU model layers pass through an 8-bit intermediate, so highlights can clip earlier than in CPU rendering. The preview and PNG, GIF and WebM exports show the graded result. Video timestamps, color profiles and decoder rounding can differ from native output.

The limits are 64 MiB per file, 128 MiB of plate assets per sequence and 8,192 pixels per side. Active shots share a 128 MiB decoded pixel budget. Each HDR or EXR pixel costs 16 bytes, other source pixels cost four bytes and both sides of a transition count. One float plate can therefore reach 8,388,608 pixels. The EXR reader supports up to 32 equal-sized flat parts with up to 512 channels each, 1,024 selectable ASCII groups or channels in total, and finite values with alpha between zero and one.

### Edit sequence audio

1. Add a picture shot, switch to **Sequence**, then move the playhead to the first frame where you want sound. Choose **Audio → + WAV** or drop a WAV onto the viewer. The waveform appears below the picture tracks. Select a clip from the menu, click its waveform to seek or drag it to move the whole clip.
2. **Start** is the first audible sequence frame. **End** is the first frame after the clip. **Offset** trims seconds from the beginning of the WAV. **Gain** is in decibels. **Fade in** and **Out** use sequence frames. Leave **Pan** blank to preserve stereo or enter a value from −1 to 1 to place the mono mix between left and right. Scroll the controls sideways on a narrow screen.
3. **Copy** places the selected clip at the playhead. New clips go on the first free track. Overlapping clips on separate tracks add together. Move them to the same track for a linear crossfade. Use separate tracks for nested clips or three simultaneous sounds. **Undo** in the audio row restores the previous sound edit.
4. Press **Play** to listen with the picture. Seeking pauses playback. Play again from the new position. Picture length determines the exported duration. The sequence rate and speed determine when clip boundaries fall. An unretimed WAV plays at its original pitch between those boundaries. The preview uses the audio clock, so skipped picture frames do not accumulate drift.
5. In **Studio**, choose **WebM movie** to export stereo audio. The viewer mixes at 48 kHz, limits samples to the output range and uses the browser's Opus encoder at 128 kb/s. A missing encoder produces an error. GIF has no audio. For an editable copy use **Save project** or **Film + assets ZIP**.

To automate a clip, click **Keys** in its audio row. Seek inside the clip, enter additional gain in dB and stereo balance from −1 to 1, then click **Set key**. Repeat at another position. Gain and balance interpolate linearly between keys and hold beyond the first and last keys. Balance attenuates the opposite channel while keeping stereo separation. Use **Jump to** to edit a key or **Clear keys** to return to the clip's base gain and pan.

The viewer supports eight audio tracks, 32 sound clips, up to 32 MiB per file and 64 MiB of WAV data per sequence. Use mono or stereo PCM at 8–192 kHz with 8, 16, 24 or 32 bits per sample, or 32-bit floating-point WAV. For an audio movie over ten minutes use the native renderer.

## Add or edit a title

[Open the editable coating study](https://bherbruck.github.io/ironshot/#titles) or choose **Studio → Film JSON · Bloodshot v1 → title demo**. Select a text layer in the timeline and change **Text**, **Size** or **Ink**. Click away from the field to render. **+ Text** adds a new layer from the current playhead to the end. In an empty sequence it creates a four-second title. Drag the selected layer in the paused preview to change its placement.

The [graphics guide](browser-graphics.md) includes a native reference and steps to load the original H.264 movie. The built-in project uses an embedded VP9 version for broad browser playback. During playback the monitor adapts its internal resolution to rendering speed. Pause to inspect the full preview. This does not affect export resolution.

## Open a Bloodshot v1 edit

1. Choose **Studio → Film JSON · Bloodshot v1 → Open film**. In [examples/bloodshot](../examples/bloodshot), select [edit.json](../examples/bloodshot/edit.json), `coupling.mp4`, `openpbr.png` and `airflow.mp4` together. You can also drop the four files on the page. This example requires a browser with H.264 playback. The example directory contains several projects, so select the four files individually.
2. Use **Markers** to jump to **finish** at frame 98, **fan** at 144 or **last** at 215. The sequence contains 216 frames on four tracks at `30000/1001` fps. Marker anchors resolve to absolute frame numbers during import and stay fixed during subsequent edits.
3. Select **explode**. **Source in** is 9 and **Source speed** is `3/2`. These values map local frames to the original movie clock. Use an integer or signed fraction, including 0 for a hold. The ordinary **In**, **Out** and **Speed** fields trim and retime the result. **Reset fit** removes an imported crop rectangle.
4. Select **studio** to edit its solid color and alpha. **+ Solid** appends a new color clip. Use the Layers controls for opacity, stacking and fades. The preview fits the authored canvas into the window. PNG at **Project canvas** uses the project dimensions up to the eight-megapixel output budget.
5. **Save project** embeds the media and editable settings in one local `.ironshot` file. **Save JSON** and **Film + assets ZIP** write the native Ironshot film format. Keep your original JSON to edit in Bloodshot.

The browser accepts local PNG, JPEG, Radiance HDR, flat EXR, browser-decodable WebM, MP4, M4V and MOV, solid colors and WAV tracks. It can also open `image_sequence` and `exr_sequence` media with a `files` list or a `pattern` and `count`. Patterns accept `####`, `%d` and `%04d`, with an optional signed `frame_origin`. Supply up to 256 plate files in total. Frames in a sequence must share dimensions and color format. The `pictures` clock counts sequence frames at unit speed. Movie clips use the project time base. Set `audio` to false for a hold or reverse.

Import [generated media](bloodshot-generators.md), [text and paths](bloodshot-text.md), [isolated groups and mattes](groups.md), [transform curves](plate-transform.md), [blend modes](blend-modes.md) and [effects](bloodshot-effects.md) including light wrap and Cube LUTs. Select any referenced TTF, OTF and Cube files with the film. The viewer embeds [DejaVu fonts](browser-fonts.md) for symbolic font names. The saved project carries external font and LUT bytes in its version 5 resource section. For the native CLI, **Film + assets ZIP** includes these files.

Open [linked compositions](browser-compositions.md) with the parent and child files together. In a linked shot, choose **Edit composition** to work on its timeline. The portable project stores child tracks and their shared media in version 6.

For [motion blur](browser-shutter.md), choose **Shutter** on the timeline. Parent and linked clips can store separate shutter settings. Playback uses one sample. Pause or export for the full exposure.

[Edit a speed ramp](browser-retiming.md) on constant-rate movies or image sequences. Bloodshot v1 imports can use embedded movie audio, gain curves, equal-power fades and sample offsets. If the browser cannot decode a required track, provide a WAV or disable audio. Linked compositions remain picture-only.

## Exchange films with the native CLI

Open **Studio → Film JSON · Bloodshot v1** and choose **Open film**. Select the JSON, local models, plates and WAV files together. You can also drop those files onto the viewer. Try [showreel.json](../examples/showreel.json) on its own for a three-shot edit with camera motion and a dissolve.

For models in subdirectories, **Open folder** resolves paths relative to the JSON within the selected directory. Select a folder containing one parent film JSON and only its linked child JSON files. In browsers without directory selection, select the JSON and all referenced models together by filename. Duplicate names require a directory selection. The viewer reads only selected local files and never fetches a URL. Embed glTF buffers and textures in each model. A missing file, unsupported edit or model error leaves the current project open.

**Save JSON** writes `film.json` for the [native renderer](film.md). When a sequence exists the whole sequence is exported, even when editing its source. With no sequence the active source becomes one shot. Place the JSON beside the original model files, or choose **Film + assets ZIP** to include them. The ZIP uses a flat directory, shares identical asset references and renames duplicate filenames. Extract the archive before loading it. In the extracted directory, render a frame or animation with these commands.

```sh
ironshot --project film.json --at 0 --width 1280 --height 720 -o first.png
ironshot --project film.json --trace 32 --width 1280 --height 720 -o film.mp4
```

MP4 rendering requires FFmpeg. Native JSON records the sequence rate multiplied by the transport speed. Whole rates use `"fps": 24`. Fractional rates use `"rate": [30000, 1001]`. Supply one field only. Portable projects retain the sequence clock and transport speed separately.

WebM accepts output rates from 1 to 240 fps, subject to browser encoder support. GIF accepts 1 to 50 fps. **Every other frame** halves the rate after transport speed is applied. For example, a `60000/1001` timeline becomes a `30000/1001` GIF with this setting. WebM rounds absolute frame boundaries to microseconds, GIF to centiseconds. Sound starts on the first 48 kHz sample at or after the corresponding frame. This keeps rounding errors from accumulating.

### What transfers

- Native `start` and `end` form a half-open frame interval. The viewer retains cuts, legacy linear overlaps, explicit dissolves, wipes and dips to black. Overlaps can last up to 240 frames and must leave one frame outside transitions in each shot.
- Bearing, planetary, OBJ, STL and self-contained GLB or glTF scenes transfer. The viewer respects glTF scene, camera, clip and material variant indices. Set `gltf_variant` to a zero-based `KHR_materials_variants` index per shot. An explicit assembly finish replaces the selected variant. Omit `clip` for the rest pose. Z-up conversion and turntable motion require a static model without an authored camera.
- A shot's `keys` map local frames to source phase. Holds, reversals, trims and speed changes are baked into the exported mapping. Native `orbit`, `pitch` and `zoom` pairs follow this phase. Explicit `camera_keys` use local output frames, independently of the source animation. The viewer exposes both forms as editable camera keys and exports sampled camera moves. Smooth easing and geometric zoom are evaluated at each output frame. Subframe interpolation in the CLI is linear. Camera angles and roll use degrees in JSON, pan uses frame fractions and the lens uses ratios of the camera-to-target distance.
- The viewer supports image-relative and world-relative camera angles, orthographic projection, zoom from 0.35 to 4.5, shifts up to 75% of the frame, roll up to 180°, aperture ratios through 0.12 and focus ratios from 0.1 to 2. Each shot supports 2,048 camera keys and 8,192 motion keys. A film can have up to 4 MiB of JSON and 256 MiB of model data.
- Assembly finishes, ground planes, clip or AgX tone mapping and native strip, softbox and catalog studios transfer. Choose the **Native film** group in the lighting menu for the CLI rigs. Viewer strip lights map to the native strip rig. Viewer softbox and warm presets map to native softbox. Differences in lighting, display transforms and the stage at which layers are blended can change pixel values.

Picture tracks transfer in back-to-front order, with gaps, `transparent`, `opacity`, `fade_in` and `fade_out`. Empty picture tracks are omitted. Plate shots use one of `plate`, `plate_files`, `generator` or `solid`. Solid values are straight linear RGBA. Placement uses `fit`, `scale`, `position` and an optional `plate_rect` in normalized coordinates. Optional `plate_exposure` is in stops. Optional `exr_pass` selects a group or single channel by name. The film's `tone_map` can be `clip` or `agx`. EXR relighting and matte selection, and tracking pins require native rendering.

Video sampling uses `plate_fps` or a separate `plate_rate` pair. An `offset` in seconds can precede normalized `keys` or `plate_keys` in source seconds. Alternatively, `"plate_clock": {"first": 117, "speed": [-2, 1], "rate": [30000, 1001]}` starts at source frame 117 and backs up two frames per output frame. This clock replaces the offset and keys. The viewer preserves unedited mappings, exports simple retimes as a rational clock and bakes more complex edits to source seconds. If a mapping requires more than 8,192 keys, split the shot or save a portable project.

Local WAV and supported movie strips in `sound` retain their track, `start`, `end`, `offset`, `gain_db`, `fade_in`, `fade_out`, `pan`, `gain_keys`, `pan_keys` and time remapping `keys`. Gain and pan curves accept up to 65,536 keys and time remaps accept 72,001. A remap spans the entire strip. Use **Clear remap** to return to normal playback before changing its duration. Advanced audio routing, triggers and effects need the native renderer.

Native JSON export rejects per-part finish overrides, active HDR lighting and nondefault environment strength, rotation or exposure. Use **Save project** to keep all viewer-specific settings, original key timing, assets and the editable source in a portable `.ironshot` file.

## Part finishes

Open **Studio** and choose **Pick part**. Click or tap a visible surface to pause playback and select the nearest instance. The ground plane is excluded. Choose a finish for that part or use the target menu to switch back to **Assembly**. Previously picked parts remain in the menu.

**Use assembly** removes the selected part's override. **As modeled** keeps its original material and texture maps even when the assembly finish changes. **Clear part finishes** removes all overrides. Edits persist through playback and export, and reset when you switch scenes. For imported models the selectable unit is a placed mesh primitive.

## Focus and lighting

In **Studio**, enable path tracing and expand **Camera & light paths**. Use Perspective for depth of field. Click **Pick focus on model**, then click a part. The viewer pauses, finds the nearest model surface under the pointer and sets the focus plane through that point. It ignores the ground plane. Picking opens a closed aperture to 2%. Increase the aperture for more blur or return it to zero for a sharp pinhole image. Orthographic views always use a pinhole.

The aperture diameter and axial focus distance use the camera-to-target distance as 100%, so the same controls work across different CAD units. A focus of 100% puts the target in focus. The setting stays fixed as a ratio when the model moves. Pick again to refocus on a new pose. **Restore scene settings** clears the lens overrides.

Two bounces is the default. Try four or more for glass and multiple reflections, or zero to examine direct lighting. **Environment** scales ambient illumination and the studio dome or imported panorama. It leaves the light cards and directional lights unchanged. **Exposure** adjusts the final image in stops.

For indirect light, try [Path guiding](guiding.md#use-guiding-on-a-gpu) under **Camera & light paths**. The CPU trains the guide for WebGPU. Start with 4,096 paths and compare the full time to refine a paused view.

[Open the projection lens](https://bherbruck.github.io/ironshot/#lens) and pause the camera. Under **Camera & light paths**, turn caustics off to compare, then choose a photon count to restore the projection. WebGPU tracing is required. The CPU preview rasterizes the scene. See [photon maps](caustics.md) for export behavior and limits.

Choose **Strip lights** for narrow reflections on machined edges. A tall warm light faces the front of the model and a cooler light catches the opposite rim. Use **Rotation** to move the highlights across the surface.

## Animate the camera

1. Select a scene or animation clip. For a static imported model, open **Studio → Camera keyframes** and uncheck **Turntable** if the camera should move independently of the automatic rotation.
2. Go to frame zero, orbit and zoom, then press **K** or click the diamond beside the zoom controls. A diamond appears on the timeline.
3. Seek to another frame, change the view and press **K** again. Try a closer shot with **Zoom**, offset the image with **Shift X** or **Shift Y**, and use **Roll** to tilt the image. Shifts are percentages of the frame width and height at the orbit target.
4. Play or scrub to preview the move. GIF and WebM sample the same camera track. The first and last views hold outside the keyed range. For a seamless loop, finish with the starting view.

Each key stores orbit angles, optical zoom, shifts, roll, projection, focus distance and aperture. Lens blur appears during perspective path tracing. Projection switches at the next key. **Transition** controls the move leaving the selected key. Choose **Ease in and out** for a smooth start and stop, **Linear** for steady movement or **Hold** for a cut. Zoom interpolates by magnification ratio. Full orbit turns are preserved.

Click a timeline diamond or use **Jump to**. Change the target frame and choose **Move** to retime a key. **Delete key** removes one view. **Clear keys** removes the track. **Undo** reverses the last camera edit, including a JSON import. After adjusting a keyed view, the amber diamond means the change is pending. Press **K** to record it before exporting an animation. Playing or seeking discards a pending change. PNG can capture the pending view directly.

Each scene and each clip has its own track in the current tab. Use **Save JSON** before refreshing the page or replacing a local model. **Open JSON** restores the camera keys and turntable setting on a timeline with the same last frame number. Camera files contain no geometry, lighting or materials. The viewer accepts up to 2,048 keys and 1 MiB of JSON. An invalid file leaves the current track intact.

## Save a still

With **Current view**, **Export PNG** saves the image at its current refinement level. To finish all the selected samples, choose a fixed long edge under **PNG size**. The dimensions below the menu preserve the viewport proportions within a budget of 8,388,608 pixels. A 16:9 view can reach 3840 × 2160. Square views use a shorter edge.

The larger sizes pause playback. With WebGPU path tracing enabled, the renderer starts a fresh accumulation at the requested resolution and downloads the PNG when it reaches the selected sample count. **Cancel render**, Escape or a view change stops the export. The preview resolution returns after completion or cancellation. With tracing off, the renderer saves a rasterized still directly.

## Save an animation

Open **Studio** and choose an animation format under **Export**.

- **WebM movie** saves a seekable VP8 video and includes an Opus track when the sequence has sound. Choose a long edge of 320, 640, 1280 or 1920 pixels. The short edge rounds up to an even number. This option requires the browser's WebCodecs VP8 encoder. If it shows **WebM unavailable**, use a compatible browser or choose GIF. Both formats work offline.
- **Looping GIF** saves a repeating animation with a long edge of 320, 640 or 960 pixels.

Choose **Fast preview** for rasterization on either backend. With WebGPU path tracing enabled you can also choose 4, 16 or 32 samples per pixel for each frame. Use tracing for glass, depth of field and indirect lighting. The sample count for the interactive viewport is independent.

Press **Export WebM** or **Export GIF** to render from frame zero. The exporter evaluates every requested frame in order, even on slower devices. The default rate is 24 fps. The playback speed menu scales the sequence rate. **Every other frame** keeps frames 0, 2, 4 and so on. With an odd number of source frames the last frame holds for one extra source interval. The export panel shows the final rate and frame count.

Keep the tab visible while rendering. Progress appears over the preview. Press Escape or **Cancel render** to discard the partial file. The viewer returns to the previous pose and stays paused. Each encoder holds up to 128 MiB of compressed frames in memory. Reduce the size or use every other frame if a long animation exceeds this limit. For a single traced shot use [WebGPU lighting EXR export](browser-passes.md). For image sequences and additional passes use the [native CLI](studio.md).

## Local models

The viewer accepts GLB, self-contained glTF, OBJ and STL with the same geometry restrictions as the native importer. Embed glTF buffers and images. Each selected clip can contain up to one million combined sampler input and output entries. Each model file can occupy up to 128 MiB. The viewer keeps the original geometry. Repeated glTF parts share decoded meshes and GPU vertex buffers. Inactive scenes do not consume the selected scene’s draw budget.

The browser allows 65,536 glTF nodes, 65,536 placed primitives, 384 MiB for decoded geometry and animation, and 32 million vertices and 16 million triangles counted across placements. Individual accessors can have up to 16,777,216 elements. OBJ files have an eight-million-corner budget. Binary STL size already bounds the number of faces. Large opaque CPU previews resolve in batches while retaining depth, face IDs and part IDs. Transparent layers still need extra memory to sort overlapping fragments.

Path tracing requires additional storage for every visible triangle in world space, including repeated parts. If the GPU cannot fit the trace buffers, the viewer keeps the full-detail raster preview. For models outside the browser's memory budget, the [native renderer](https://github.com/bherbruck/ironshot/releases) can read the original files directly.

[Browser regression coverage](../web/tests/large-model.mjs) includes a 3,200,000-triangle GLB, a 1,048,576-triangle STL and a 10,000-part glTF assembly rendered through both WebGPU and the CPU fallback.

### Inspect a clip

For a file with several scenes, **Studio → Model scene** reopens the chosen scene from the local file. This clears source edits, so add a shot first to retain them. **Model camera** selects a placed glTF camera and follows its animation. Orbit, zoom and framing apply relative to that view. Choose **Fit model** to restore the fitted camera. The viewer uses the viewport aspect ratio. **As modeled** preserves authored lights and their animation. A studio lighting preset replaces them until you switch back.

The clip menu appears above the model when a file contains animations. The first clip loads automatically. The menu uses authored names and numbers unnamed clips in file order. Switching clips loads the requested animation from the local asset, fits a fixed camera to the motion and pauses at time zero. Orbit, zoom, material overrides and studio settings carry over. Only one clip stays decoded. A failed switch leaves the previous clip active.

The clock shows the current time and the time of the last key in seconds. Type a value into the first field to inspect a pose between frames. The timeline steps at 24 frames per second and its right edge shows the exact last key. Turn **Loop** off to stop there during playback. Press play again to restart. A zero-duration pose has no playback or scrubbing controls. The speed menu changes playback and export speed while the clock stays in the animation's original time.

PNG saves the current pose. GIF and WebM render one pass through the selected clip, starting at zero and excluding the terminal pose. A fractional final frame rounds up to a full frame. The viewer adds no transition between the first and last keys.

## Build the offline artifact

Use Node 20 or later and the Rust toolchain pinned in this checkout. Run from the repository root.

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.129 --locked
node web/build.mjs
```

The build writes `target/viewer/index.html` under Cargo's target directory. Copy it to `dist/ironshot.html` to refresh the checked-in distribution. The build also leaves the generated JS and Wasm files for integration in another frontend. Set `WASM_BINDGEN` to override the CLI executable path. The version must match Cargo.lock.

## Embed in another browser application

Load the generated `ironshot.js` as a classic script. Pass the Wasm URL to the initializer. Keep a player for each independent scene and reuse the GPU device for the destination canvas. A canvas that has already supplied a WebGPU context cannot switch to Canvas2D, so keep two canvases. The [viewer code](../web/app.js) demonstrates switching and playback.

```js
await wasm_bindgen({module_or_path: "./ironshot_bg.wasm"});
const player = new wasm_bindgen.Player("bearing");
const gpu = await wasm_bindgen.WebGpu.attach(canvas);
const [width, height] = [960, 540];
// Horizontal and vertical shifts use viewport fractions. Roll uses radians.
player.framing(0.1, 0, 0, false);
player.pose(0.25, width / height, 0, 0, 1, false);
// Lens settings follow pose. A center pick falls back to the target.
const focus = player.focus_at(width / height, 0.5, 0.5) ?? 1;
player.lens(0.02, focus);
if (!gpu.trace_error()) gpu.bounces(4);
gpu.draw(player, width, height);
// After movement stops, repeat on subsequent animation frames to refine.
if (!gpu.trace_error()) gpu.refine(player, width, height);
// Release on teardown.
gpu.free();
player.free();
```

For a CPU-only canvas, pass `player.pixels(width, height)` to `context.putImageData(image, 0, 0)`. For local import use `player.open(file.name, new Uint8Array(await file.arrayBuffer()))`, then call `pose(phase, aspect, yaw, pitch, zoom, orthographic)` before drawing. Angles are radians and one complete loop spans phases 0 to 1. For `focus_at`, viewport coordinates start at the top left and run from 0 to 1. Call `lens` after each pose. Call `bounces` only before starting a new accumulation because it clears the previous sample count.

Call `player.framing(x, y, roll, turntable)` before `pose` to change framing. The last argument enables the automatic orbit for static imports. To reuse a saved camera track, load [timeline.js](../web/timeline.js) as a classic script and call `CameraTrack.read(jsonText, lastFrame)`. Sample with `track.sample(frameIndex)`. The viewer converts shifts, focus and aperture percentages to fractions and roll from degrees to radians. Yaw and pitch already use radians.

Use `player.part_at(aspect, x, y)` with the same normalized coordinates as `focus_at`. On a hit, pass the returned instance ID to `player.part_finish(id, "copper")`. Use `"original"` for the authored finish or `"inherit"` to remove that override. Call `player.clear_part_finishes()` to reset every part.

After opening a local asset, enumerate zero-based indices from 0 to `player.clip_count() - 1` and read their labels with `player.clip_name(index)`. Call `player.select_clip(index)` to change clips. Reapply `player.look(...)` if using fitted lights or a floor because the animation bounds may change. Read the current choice with `player.clip_index()` and its duration in seconds with `player.clip_duration()`. Both return `undefined` for a static asset. For an exact pose, pass `duration > 0 ? seconds / duration : 0` to `player.pose` as the phase.

For glTF, pass an optional zero-based scene index as the third argument to `player.open`. Read `scene_count()`, `scene_name(index)`, `scene_index()` and the corresponding `camera_*` methods. Pass an index to `player.select_camera`, or call it without an argument to fit the model. CPU pixels reference Wasm memory. Copy them with `image.data.slice()` before making another Wasm call that could reallocate memory. The [sequence editor](../web/sequence.js) demonstrates rendering independent shots and calling `wasm_bindgen.blend_frames(outgoing, incoming, width, transition, mix)` on two opaque RGBA byte arrays.

For GIF export create `new wasm_bindgen.GifEncoder(width, height, fps)` with dimensions from 1 to 1280 and a whole frame rate from 1 to 50. Use `wasm_bindgen.GifEncoder.with_rate(width, height, 30000, 1001)` for a fractional clock. Call `encoder.push(image.data)` once per full RGBA frame. Yield to the browser between frames for cancellation and progress. Call `encoder.finish()` to consume the encoder and return a `Uint8Array` or `encoder.free()` to cancel.

For a linear still, `JSON.parse(wasm_bindgen.LinearPlate.inspect(kind, bytes))` returns the width, height, color groups and individual channels. Use `"hdr"` or `"exr"` for `kind`. The empty group name selects the default RGB plane. Keep a decoded pass for as many frames as needed. This example composites an EXR at −2 EV.

```js
const source = new wasm_bindgen.LinearPlate("exr", bytes, "View.Combined");
const mixer = new wasm_bindgen.FrameMixer();
try {
  mixer.begin(1280, 720);
  mixer.grade("agx");
  // Center x and y, scale, transition fraction, opacity and exposure in stops.
  const place = Float32Array.of(0.5, 0.5, 1, 0, 1, -2);
  mixer.linear_plate(source, "contain", place, "over");
  context.putImageData(mixer.finish(false), 0, 0);
} finally {
  mixer.free();
  source.free();
}
```

For video export load [movie.js](../web/movie.js) as a classic script and check `await WebMovie.supported()`. Create `new WebMovie(width, height, fps)` with even dimensions. For fractional output load [timeline.js](../web/timeline.js) and pass `new FrameRate(30000, 1001)` as the third argument. When `movie.busy` is true, wait for another animation frame. Otherwise call `movie.push(canvas, index)` with a zero-based sequential index for each rendered frame. Use `await movie.finish(frameCount)` to get a WebM blob. Call `movie.free()` on completion or cancellation.

## Verify

```sh
node --test web/tests/timeline.test.mjs web/tests/movie.test.mjs web/tests/film.test.mjs web/tests/audio.test.mjs web/tests/plate.test.mjs web/tests/bloodshot.test.mjs
npm install --prefix web --no-save --package-lock=false playwright-core@1.66.1
node web/tests/browser.mjs dist/ironshot.html
node web/tests/audio.mjs dist/ironshot.html
node web/tests/ramps.mjs path/to/ironshot dist/ironshot.html
node web/tests/plates.mjs dist/ironshot.html
```

To test the running Docker viewer, use `node web/tests/browser.mjs http://localhost:8080/` instead of passing the file path. Set `CHROMIUM` to the executable path of an installed Chromium if Playwright has no matching browser in its cache. Use a build with WebCodecs VP8 support. Set `REQUIRE_GPU=1` to require WebGPU in the second renderer run or `CPU_ONLY=1` to disable GPU acceleration and skip that run.

The suite checks the unavailable-encoder fallback, then exercises CPU rendering with WebGPU hidden and the automatically selected renderer. Both runs validate local imports, glTF scenes, placed cameras, clip selection, exact seeking, failure recovery, camera editing, project and JSON round trips, part selection, resizing, PNG contents, GIF and WebM cancellation, decoded animation frames and the absence of additional HTTP requests from the page.

The separate audio test runs on CPU, schedules and inspects actual Web Audio buffers, reopens the local film and portable project, then decodes the exported WebM to verify stereo sample count, active interval and silence.

The CPU plate test uses Chromium's VP8 encoder and decoder. It builds local fixtures, seeks forward and backward, checks placement, translucent linear compositing and a transparent model overlay, reopens both project formats and inspects exported movies. A separate float composite combines Radiance pixels with a partially transparent EXR pass, switches to XYZ and depth, changes exposure and checks the restored AgX pixels.

The sequence test edits three shots, reverses a clip, reorders shots, scrubs a dissolve, restores the edit from a portable project and decodes the exported GIF. The CPU run verifies pixel equality after reopening both a single scene with an HDR panorama and a sequence paused during a transition. It also compares a decoded GIF frame to the keyed preview.

The native exchange test imports a JSON edit with a local model, exercises missing-file recovery and frame-rate controls, exports JSON and ZIP, then reopens the native JSON and the portable project. The CPU run checks the same pixels appear during a wipe after both round trips. It also renders a model with two material variants, checks the displayed colors and verifies the indices in the exported film.
