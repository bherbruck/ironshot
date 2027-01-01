# Reproducible CPU previews

Use **ironshot-portable** for CPU raster jobs where a matching sequence matters more than throughput. The ordinary **ironshot** command keeps the fast CPU and GPU backends. The two executables use different math implementations. Pick one per job.

The portable build uses Rust libm for vector math, selected camera and mesh calculations, procedural studio reflections and the standard AgX display conversion. This reduces differences from platform math libraries. It does not make every operation in the engine bit-exact.

## Reproduce the test

From a Windows x64 release directory, run the following in PowerShell. Use a fresh output directory.

```powershell
.\ironshot-portable.exe --project showreel.json --width 320 --height 180 -o replay
$files = Get-ChildItem replay/f*.png | Sort-Object Name
$hashes = ($files | Get-FileHash -Algorithm SHA256).Hash -join ""
$bytes = [Text.Encoding]::ASCII.GetBytes($hashes.ToLowerInvariant())
[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes)).ToLowerInvariant()
```

On Linux x86-64, build from source or select the portable entry point of the container.

```sh
cargo run --locked --release --features portable-math --bin ironshot -- \
  --project examples/showreel.json --width 320 --height 180 -o replay

docker run --rm --user "$(id -u):$(id -g)" -v "$PWD:/data" \
  --entrypoint ironshot-portable ghcr.io/bherbruck/ironshot:latest \
  --project /usr/share/doc/ironshot/showreel.json --width 320 --height 180 -o replay-docker

sha256sum replay/f*.png | cut -c1-64 | tr -d '\n' | sha256sum
sha256sum replay-docker/f*.png | cut -c1-64 | tr -d '\n' | sha256sum
```

## Results

Both 96-frame edits were tested on Windows x64 and Linux x86-64 under WSL on the same physical computer with Rust 1.100.0. The sequence digest is SHA-256 of the lowercase hexadecimal file digests in frame order with no separators. It includes PNG encoding.

| Frame size | Identical files | Sequence digest |
| --- | ---: | --- |
| 320 × 180 | 96 / 96 | `e944d3d3347a20b42f3271b543addba023d67a73dedcbcf15565ddba0e529de1` |
| 640 × 360 | 96 / 96 | `557e61a22a823b03e73fe4fd8b465652363ef5aa3c84d41c7dc4f5f3f80ff349` |

The [container smoke test](../container/smoke.sh) verifies the smaller digest before publishing. With platform math at 320 × 180, 69 of the 96 files matched across systems. Of 5,529,600 pixels, 36 differed, with a maximum single-channel difference of 134. On the Windows run the portable build took about 16 ms per frame compared with about 11 ms for the default CPU preview. These timings include rendering and exclude file writes.

GPU drivers, other CPU architectures, additional scene types, user code, external decoders, path tracing and arbitrary compiler settings remain outside these checks. For [resumption](batch.md), a worker must use the same executable as the original job. Separate operating systems can compare independent jobs, but their builds cannot share a checkpoint directory.
