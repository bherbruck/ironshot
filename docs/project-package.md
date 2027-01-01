# Portable project directories

An Ironshot package gathers a supported Bloodshot v1 edit or native film into a new directory. It contains a resolved native film and copies of the referenced media. The format is specific to Ironshot. Keep the entire directory together when moving it to another computer.

Explicit local [font files](bloodshot-text.md) and [Cube lookup tables](bloodshot-effects.md) travel with their layers. Symbolic fonts such as `system` resolve on the receiving computer. For repeatable titles, use a file you have permission to redistribute.

```sh
ironshot project package edit.json -o cut
ironshot project verify-package cut
ironshot project inspect cut/film.json --markers
ironshot project still cut/film.json --at f0 -o preview.png
```

Use repeated `--set PATH=JSON` arguments on the package command to apply overrides before conversion. For example, `--set size=[1280,720]` changes the saved frame dimensions. The output directory must be new, even if an existing one is empty. Use a fresh destination after an interrupted copy.

The command resolves v1 markers, metadata and bounded image sequences using the same conversion as `project convert`. The package contains full source files, including unused portions of trimmed movies and audio, embedded tracks and metadata. Review these files before sharing.

## Layout

| Entry | Contents |
| --- | --- |
| `film.json` | Native project with relative asset paths, including explicit `plate_files` arrays |
| `assets/<sha256>.<ext>` | A copy of each unique asset, named by its lowercase SHA-256 digest and normalized extension |
| `manifest.json` | Format `ironshot-package`, version `1`, and a `files` object mapping each film or asset path to its `bytes` and `sha256` |

Identical files of the same type share a single copy, even if their names differ. JPEG suffixes normalize to `.jpg`. The manifest is written last. Both commands print a JSON summary with the asset count and combined byte count of the film and assets.

Verification checks exact file membership, byte counts, SHA-256 digests, the film's asset references and project preparation. It rejects extra entries, missing files and renamed or altered content. Checksums detect accidental damage. They do not authenticate the package author. Verification does not decode every frame or audio sample. Use an actual render to check playback.

## Supported inputs

Keep the sources under the directory containing the input JSON. Use local relative paths without parent traversal, drive prefixes or links. Symlinks and Windows reparse points are rejected along asset paths. Work from a stable copy while packaging or verifying.

- Models can be self-contained GLB, embedded glTF, STL or standalone OBJ. Embed image and buffer dependencies. External glTF files, OBJ material libraries, STEP and Blender inputs require conversion first.
- Plates support PNG, JPEG, Radiance HDR, EXR and local movies. List numbered frames with native `plate_files` or use a bounded v1 sequence with a pattern and count. A native `plate` containing a dynamic `####` pattern is rejected.
- Sound strips can use WAV, MP3, FLAC, M4A, AAC, Ogg, Opus or the audio stream of a supported movie. Movie extensions include MP4, MOV, M4V, MKV, WebM, AVI and GIF. Supply self-contained media files.

The directory excludes executables, FFmpeg and other runtime tools. Supported v1 audio and movie inputs need FFprobe during conversion. Install the normal rendering dependencies on the receiving computer.
