# Start an edit from local files

`ironshot project init` creates editable Bloodshot v1 project JSON. Each
argument becomes a media entry and a clip on track zero, in command-line
order. The clips play consecutively. A movie with sound carries both streams.
Importing an audio file after a movie appends it to the cut. To overlap it,
edit the audio clip's `track` and `at` properties.

```sh
ironshot project init title.png shot.mov credits.png --match-source --still-frames 48 -o edit.json
ironshot project inspect edit.json --at f48
ironshot project still edit.json --at f48 -o first-shot.png
```

The command prints a JSON report containing the project, its revision, the
output path, frame count, rate, canvas size and clip count. The saved file
contains just the project. Input paths are relative to its directory when
possible. The files stay where they are.

## Choose the timeline

- The default canvas is 1920 by 1080 at 60 fps. Set `--size 1280x720` and
  `--rate 30000/1001` to override them. Each side must be even and between
  16 and 7680 pixels, within the 32-megapixel limit. Frame rates range from
  1 to 240 fps. Use fractions to preserve NTSC cadence.
- `--match-source` finds the first actual movie in the input list. It uses
  the display dimensions after sample-aspect correction and quarter-turn
  rotation. An explicit size or rate overrides just that property.
- Stills last three seconds rounded to the nearest frame. Set
  `--still-frames N` for a fixed length. Stills support PNG, JPEG, EXR and
  Radiance HDR.
- Normal playback uses full project frames. `--include-tail` includes the
  final partial frame for moving pictures. `--picture-clock` instead advances
  through a movie or sequence one source picture per project frame. Changing
  the project rate in this mode changes playback speed. Exact picture
  indexing may require scanning the entire movie.
- Audio and movies require `ffprobe` on PATH. Rendering them uses FFmpeg.
  Project length is limited to one million frames.
- `--bin-only` records the media and leaves `clips` empty for later editing.

## Import numbered renders

Quote the placeholder so the shell passes it through to Ironshot.

```sh
ironshot project init "preview/f_%04d.png" --source-rate 25 --rate 60 -o cuts/review.json
ironshot project init "beauty/part.####.exr" --rate 24 --picture-clock -o part.json
```

A single `%d`, `%04d` or run of `#` characters in the filename selects
a PNG, JPEG or EXR sequence. Existing files such as `frame_0001.png` are
individual stills. Ironshot scans the named directory, checks the padding,
sorts by signed frame number and verifies the size of every frame. Missing
frames, duplicate indices, size changes and sequences over 100,000 frames
are rejected. Numbering can start before zero.

`--source-rate` sets the source clock for all image sequences. It defaults
to the resolved project rate. Five images at 25 fps occupy twelve project
frames at 60 fps, or five project frames with `--picture-clock`. The project
normally stores the pattern, first index and count. It stores an explicit
file list for paths with special directory characters or negative frame
numbers padded separately from their minus sign.

## Link a child project

```sh
ironshot project init product.json outro.png --rate 24 --size 1280x720 -o assembly.json
```

A local Bloodshot v1 JSON file becomes a live picture-only composition.
Its source clock is preserved and its duration rounds up to cover the last
sample in the parent. Child sound is excluded. The importer permits one
nesting level, up to four child compositions and a combined child canvas
budget of 3840 by 2160 pixels.

## Save safely

Use `-o`, `--out` or `--output`. Missing output directories are created.
Ironshot checks the project before publishing a staged file. Existing
outputs require `--replace`. Direct inputs and output symlinks are protected
even with that flag. Media discovery checks headers and metadata. Use a
test render to check decoding and color before rendering the whole edit.
