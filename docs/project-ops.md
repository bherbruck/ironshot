# Editing a Bloodshot v1 project

Use `ironshot project apply` to turn an authored v1 project and an ordered
JSON operation list into a new revision. The original file stays untouched.
To preview the result, run the first command below. The second writes a new
document and saves a guarded undo receipt. The third replays that receipt
against the exact revision it describes.

```sh
ironshot project apply scene.json --ops cuts.json --dry-run
ironshot project apply scene.json --ops cuts.json --with-undo -o next.json > receipt.json
ironshot project apply next.json --ops receipt.json -o restored.json
```

For a clip called `clip1` starting at frame zero and lasting at least 72 frames,
this `cuts.json` splits at frame 24, trims six frames from the new head, closes
the gap on that track and binds a marker to the new edit point.

```json
[
  {"op":"split","id":"clip1","at":24,"new_id":"detail"},
  {"op":"trim","id":"detail","start":30,"ripple":true},
  {"op":"marker","name":"cut","clip":"detail","edge":"start"},
  {"op":"set","id":"detail","fields":{"opacity":0.9}}
]
```

`--ops` accepts an inline JSON array, a filename, or `-` for standard input.
Use `--base REVISION` to require an exact starting document. `--compact`
omits the full project from the JSON reply. The reply includes a revision
hash, resolved marker frames, clip count, project extent and a change summary.
Dirty intervals conservatively cover whole affected clips in the old and
new revisions. Object member order and whitespace do not affect revisions.

## Operations

Frames use integer project coordinates. Intervals include the start and
exclude the end. Operations run in order, and placements and references are
validated together at the end, so two clips can exchange positions.

| Operation | Fields and behavior |
| --- | --- |
| `add` | `clip` is a complete v1 clip with `id`, `src`, `track`, `at`, `in` and `duration`. |
| `duplicate` | Copy `id` to `new_id` at `at` on `track`. |
| `set` | Replace the supplied `fields` on `id`. Move a clip by setting `at` or `track`. IDs are immutable. |
| `split` | Cut `id` at `at` and name the right side `new_id`. End markers follow the new side. A split inside a fade fails. |
| `trim` | Keep the part of `id` between optional `start` and `end`. Supply at least one. With `ripple:true`, the kept part begins at the old start and later clips shift left. |
| `remove` | Delete `id`. Optional `ripple:true` pulls later clips on that track left by its duration. |
| `insert` | Insert `clip` at its authored position and shift following clips on that track right. |
| `lift` | Remove `[start,end)` from `track`, optionally closing the gap with `ripple:true`. |
| `slip` | Add signed `delta` to the source `in` of `id`. For a freeze, `rejoin` can name an adjacent moving clip from the same source to slip with it. |
| `roll` | Move the shared edge of adjacent `left` and `right` clips by `delta`. |
| `slide` | Move `id` by `delta`, adjusting both contiguous neighbors while preserving the center clip's duration and source. |
| `marker` | Specify `name` and either a fixed `at` or a `clip` with optional `edge` (`start` or `end`) and signed `offset`. |
| `group` | Create or replace the complete [group](groups.md) object in `group` under `id`. Set a clip's `parent` with a separate `set` operation. |
| `ungroup` | Remove the named group by `id`. Detach or redirect references in the same edit list. Use `null` in `set.fields` to detach a clip's parent or matte. |
| `unmarker` | Remove `name`. |
| `media` | Set `id` to a local `path`, a linked child with `type:"comp"` and `path`, or an image/EXR sequence `source`. |
| `generate` | Set `id` to a supported generator `source`, such as a solid. |
| `unmedia` | Drop media `id`. Remove or relink all its uses in the same batch. |
| `shutter` | Set `degrees` and `samples` together, or omit both to reset. |

For `insert` and `lift`, supply `right_id` exactly when the edit divides one
clip into two surviving pieces. Source advances use rational speed arithmetic.
Choose a cut that lands on an integer source frame. Trimming preserves
clip-local curve timing by shifting keys, including offscreen keys.

## Boundaries

This command edits v1 JSON. Native track documents and unsupported operations
fail explicitly. The renderer's v1 feature limits still apply. Linked children,
sequence patterns and clocks stay authored. Relative media references are
rebased when the new file is in another directory. Undo restores those links
relative to the edited file. The revision covers the document, so changes to
a linked file's contents alone do not change its hash.

A receipt starts with a `guard`. Some inverses end with a structural
`delta` to restore clip order and optional-field presence. Use receipts
produced by Ironshot. External receipts with unsupported structural changes
are rejected. The destination must be new. Publication uses a temporary file
in its directory and refuses to overwrite existing paths. Project and operation
input files are limited to 16 MiB each.
