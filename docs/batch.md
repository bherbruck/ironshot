# Split a render and resume interrupted work

Use the same Ironshot executable, inputs, options and empty output directory on all workers. The directory must support atomic file creation and rename. Each command renders its share of a PNG sequence. Add `--exr-sequence` everywhere for linear EXR.

```sh
ironshot --project examples/showreel.json --shard 1/3 -o frames
ironshot --project examples/showreel.json --shard 2/3 -o frames
ironshot --project examples/showreel.json --shard 3/3 -o frames
ironshot --project examples/showreel.json --resume -o frames
ironshot qa frames --loop
```

Workers can run concurrently on separate machines with a shared filesystem. Worker 1 renders the first, fourth and seventh frames, and so on. Indices start at 1, relative to the requested range. `--at 30 --limit 8 --shard 2/3` renders 31, 34 and 37. Sharding preserves the animation period and absolute sample times.

Rerun a stopped worker or repartition once all workers have stopped. A final `--resume` checks every receipt against the SHA-256 of the actual frame and fills any gaps. It prints counts of reused, rendered and assigned frames. A receipt is published after the image has been atomically renamed. A crash between writes causes a new render on the next attempt. Keep the hidden `.ironshot` directory with the frames.

The fingerprint covers the executable, CLI rendering options, project, models, HDR panorama, fonts, LUT and plate files. Sequence scanning includes all matching files. Use self-contained GLB or glTF. Keep inputs fixed until all workers finish. A new executable, edited project or changed asset requires a new directory. Keep paths consistent across machines. A changed GPU, driver or video decoder can still affect results.

Native independent frames support these flags. Temporal accumulation, Blender, single-file outputs, picks, benchmark mode and in-render QA are incompatible. Review PNG frames with [offline checks](verification.md). Start workers manually or use an external scheduler.

## Override shot settings

```sh
ironshot --project examples/showreel.json --at 34 --set tracks.0.0.zoom.1=2.1 --set tracks.0.1.pitch=[8,4] -o alternate.png
```

Paths use zero-based indices. Each value is JSON. Quote assignments containing spaces or string literals. The project loader validates edits before rendering. Missing parent objects, out-of-range indices, unknown shot fields and wrong types are errors. Repeat `--set` to apply edits in order. The saved project remains unchanged.

For checks across operating systems, [render independent sequences with portable math](replay.md). Windows and Linux executables have different job fingerprints.
