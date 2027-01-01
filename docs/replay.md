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

The digests below come from the Windows x64 portable build with Rust 1.100.0 after the correlated GGX lighting update. Each digest is SHA-256 of the lowercase hexadecimal file digests in frame order with no separators. This includes PNG encoding.

| Frame size | Frames | Sequence digest |
| --- | ---: | --- |
| 320 × 180 | 96 | `108ac44641febf80d151d8e714b402b3966f807bbc3505833c876ebd5f7e66d2` |
| 640 × 360 | 96 | `4051195dbada281efed8c70e4937556674117dbf3331be626548ad61b6c17087` |

The [container smoke test](../container/smoke.sh) requires Linux to match the smaller Windows digest before publishing. Both sizes can be checked with the commands above. When upgrading, regenerate reference images if the renderer changes. The [previous release](https://github.com/bherbruck/ironshot/blob/lens-preview/docs/replay.md) used different shading and has its own reference digests.

GPU drivers, other CPU architectures, additional scene types, user code, external decoders, path tracing and arbitrary compiler settings remain outside these checks. For [resumption](batch.md), a worker must use the same executable as the original job. Separate operating systems can compare independent jobs, but their builds cannot share a checkpoint directory.
