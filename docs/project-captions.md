# Editable captions

Plan captions for a Bloodshot v1 cut with a numbered UTF-8 SRT file or a JSON
transcript of timed words. The planner reads local text and reports JSON. It
doesn't transcribe, upload, or alter the footage.

```sh
ironshot project captions cut.json --input lines.srt
ironshot project captions cut.json --input lines.srt --plate -o titled.json
ironshot project still titled.json --at 25 -o check.png
```

To inspect and replay the exact edits with undo support, save the operation
list and run [project apply](project-ops.md) separately.

```sh
ironshot project captions cut.json --input words.json --active-color "#FCB604" --emit-ops > captions.json
ironshot project apply cut.json --ops captions.json --with-undo -o highlighted.json > receipt.json
```

Each plan begins with a revision guard. A changed input requires a fresh plan.
Direct `-o` or `--out` saves a new file and refuses to overwrite any existing
path. Text, masks, opacity curves and optional backings remain editable.

## Timing

Use numeric seconds for the transcript's `start` and `end`. Each entry carries
one nonblank word.

```json
{
  "words": [
    {"text": "Insert", "start": 0.12, "end": 0.42},
    {"text": "bearing.", "start": 0.44, "end": 0.92},
    {"text": "Tighten.", "start": 1.40, "end": 1.96}
  ]
}
```

The project clock rounds both boundaries up to the next frame sample.
End frames are exclusive. Word times support 18 decimal places. Phrases break
at sentence ends, pauses of at least 400 ms, or a nine-word or 3.6-second
limit. The planner prefers a clause boundary near a length limit. Timings
must be ordered and non-overlapping. Use `--clip-to-cut` to drop and shorten
outlying text before phrase grouping, including negative times.

SRT uses `HH:MM:SS,mmm --> HH:MM:SS,mmm`. Standard inline formatting and ASS
override tags are removed. `<br>` becomes a line break. Cue numbers determine
IDs such as `cc.s0007`. Transcript IDs such as `cc.w0003` use the first word's
one-based index in the original input.

## Layout and updates

- `--prefix cc`, `--track 2` and `--size 54` are the defaults. Set a custom
  caption box with `--rect X Y W H` using even integers inside the canvas.
- `--plate` adds a rounded backing on the track below. For timed left-to-right
  words, `--active-color "#RRGGBB"` adds a masked highlight on the track above.
- A label can occupy one or two lines. The planner measures the local font,
  tries balanced breaks at spaces and rejects overflow. Actual widths and
  wrapping depend on installed fonts.
- `--update` revises matching generated IDs. Repeat the original track,
  backing and custom rectangle settings. Shared or restyled titles can
  block updates. IDs omitted from a later import stay in the project.
- Input limits are 4,000,000 bytes, 20,000 words, 2,000 cues, 2,048 UTF-8
  bytes per label and 8,192 distinct text measurements.
