# Render a Blender project

Pass a trusted local `.blend` file directly to the CLI. Ironshot runs Blender 4.2 or newer in the background, opens the active scene and renders with Cycles. Install Blender locally and put `blender` on your PATH, or set `IRONSHOT_BLENDER` to the executable. This PowerShell example uses Blender 4.2.

```powershell
$env:IRONSHOT_BLENDER = 'C:\Program Files\Blender Foundation\Blender 4.2\blender.exe'
ironshot assembly.blend --at 42 --trace 32 -o detail.png
ironshot assembly.blend --at 42 -o detail.exr
ironshot assembly.blend --at 10 --frames 24 --width 1280 -o frames
ironshot assembly.blend --exr-sequence -o linear
ironshot assembly.blend --denoise -o review.mp4
```

The scene stays in Blender. Cycles evaluates the authored cameras, geometry, modifiers, shader nodes, lights, world, volumes, motion blur and keyframes. References to textures, libraries and simulation caches resolve from the original project. Keep those files accessible. Bake simulations before seeking to a later frame.

## Frame selection

- PNG and EXR render one still. The default is the scene’s start frame. Use `--at N` for an absolute Blender timeline frame.
- A directory without an extension receives a PNG sequence named by Blender frame number, such as `f000042.png`. Use `--exr-sequence` for linear EXR files. GIF, MP4 and MOV use the same frame selection. MP4 and MOV need FFmpeg.
- Animation honors the scene’s end frame and frame step. `--frames N` requests exactly N output images starting at `--at`. The selection must end within the scene. With a step of two, `--at 10 --frames 3` renders frames 10, 12 and 14.
- Encoded playback uses the project frame rate divided by the frame step. For fractional rates, choose an integer playback rate with `--fps` or export individual frames. Changing playback speed keeps the native animation evaluated at its original frame numbers.
- Output dimensions include the saved resolution percentage. Specify both `--width` and `--height` to replace them, or specify one to preserve the image aspect ratio. Encoded media is limited to 8192 pixels on each axis.

## Render and export controls

CPU Cycles is the default. `--cycles` is optional. `--gpu` requests an available Cycles compute device. The file’s sampling settings apply unless overridden with `--trace N`, `--bounces N`, `--adaptive` or `--denoise`. Use a positive sample count. `--transparent` enables a transparent film. `--exposure` sets Blender’s view exposure in stops.

PNG uses Blender’s color management and 8-bit RGBA. EXR carries the scene-linear combined image in 32-bit float RGBA. Native Blender output has no Ironshot picking channels. GIF and video use the same display colors as PNG. Use `--hevc` for HEVC MP4. Supply `--audio` and optionally `--lufs` for movie audio. Blender timeline sound strips are not automatically mixed. `--bench` renders the selected range without saving frames.

## File handling and limitations

Only open projects you trust. Blender runs with factory startup, offline mode and automatic Python execution disabled. These settings do not sandbox Blender. Scripts and Python-dependent drivers may behave differently. The bridge mutes compositor File Output nodes, renders a single view without border cropping and writes its result in a temporary directory. It never saves changes to the source scene. Completed files replace the corresponding output paths.

The bridge accepts the controls described above. Ironshot camera, material and lighting replacements, picking, titles, post-processing, simulation controls, project edits and scene conversion are unavailable on this path. Set these up in Blender before rendering.

## Multilayer output

Enable the desired [view-layer passes](https://docs.blender.org/manual/en/latest/render/layers/passes.html) in the source scene. Use `--multilayer` to let Blender write the layers and channels directly to EXR. The flag needs either an EXR filename or `--exr-sequence` with a directory.

```sh
ironshot scene.blend --at 12 --multilayer -o passes.exr
ironshot scene.blend --exr-sequence --multilayer --frames 8 -o passes
```

The [integration test](../tests/blend.rs) inspects the written channels for Combined, Depth, Normal and Object Index in a real Blender scene. An authored pass has to be enabled for it to appear. For an Ironshot plate, use the simpler combined EXR.
