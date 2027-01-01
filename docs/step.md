# Render a STEP assembly

The native `import` feature opens self-contained `.step` and `.stp` files. Open CASCADE runs in a separate Python process for translation and tessellation. Rendering, materials, picking and GLB export stay in Rust. Reuse the scene for repeated frames or export a GLB for machines without Open CASCADE.

## Set up the optional worker

Install [cadquery-ocp](https://pypi.org/project/cadquery-ocp/) in the interpreter’s environment. The importer runs Python in isolated mode, which ignores user-site packages and `PYTHONPATH`. A virtual environment works without activation. The tested combination was Python 3.14 and cadquery-ocp 8.0.1.1.0 on Windows.

PowerShell

```powershell
python -m venv .venv
$env:IRONSHOT_PYTHON = (Resolve-Path .venv/Scripts/python.exe).Path
& $env:IRONSHOT_PYTHON -m pip install cadquery-ocp
& $env:IRONSHOT_PYTHON -I -c "from OCP.STEPCAFControl import STEPCAFControl_Reader"
```

Linux or macOS with a compatible wheel

```sh
python3 -m venv .venv
export IRONSHOT_PYTHON="$PWD/.venv/bin/python"
"$IRONSHOT_PYTHON" -m pip install cadquery-ocp
"$IRONSHOT_PYTHON" -I -c 'from OCP.STEPCAFControl import STEPCAFControl_Reader'
```

Set `IRONSHOT_PYTHON` to an executable path without extra arguments. The fallback is `python` on Windows and `python3` elsewhere. Ironshot does not install packages, link the kernel into the executable or redistribute Python, OCP or Open CASCADE. If bundling a worker environment, review the licenses distributed with its packages and the [Open CASCADE license](https://dev.opencascade.org/resources/licensing).

## Try the coupling

The [generator](../integration/step_coupling.py) builds a six-bolt flexible coupling from revolved profiles, drilled flanges, an elastomer ring, socket screws and washers. It creates five distinct parts and places 15 occurrences, including six copies of a nested fastener assembly. Run it from the repository root with the configured interpreter.

```powershell
& $env:IRONSHOT_PYTHON -I integration/step_coupling.py coupling.step
```

```sh
"$IRONSHOT_PYTHON" -I integration/step_coupling.py coupling.step
```

Render a still, save a portable scene or render a turntable from that scene.

```sh
cargo run --release --locked -- coupling.step --studio softbox -o coupling.png
cargo run --release --locked -- coupling.step --step-deflection 0.05 --step-angle 12 -o coupling.glb
cargo run --release --locked -- coupling.glb --studio strip --frames 72 -o coupling.gif
```

| Setting | Default | Meaning |
| --- | --- | --- |
| `--step-deflection` | 0.1 | Absolute chordal deflection requested in millimetres |
| `--step-angle` | About 20° | Angular deflection in degrees. The Rust field takes radians |
| `--step-y-up` | Off | Keep the source Y-up basis. The default converts Z-up to Y-up |

Smaller deflections usually produce more triangles on curved faces. For animation, tessellate once before recording camera or part transforms. STEP files contain static CAD geometry. Use `--bake-motion` to record a camera orbit in GLB, or animate a rigid assembly with `TransformClip`.

## Animate the assembly

The [Rust example](../examples/coupling.rs) assigns metal and elastomer materials by product name. It uses `StepPart::product_origin` and `Mesh::with_origin` to rotate all six screws around their shaft axes. The flange halves close, the washers seat and the screws turn, then the motion reverses. The 144-frame loop is a visual demonstration with simplified fasteners.

```sh
cargo run --release --example coupling -- coupling.step coupling.glb
ironshot coupling.glb --clip 0 --gltf-camera 0 --frames 144 --fps 24 --width 960 --height 540 --gpu --ray-query --trace 16 --bounces 4 --denoise --studio strip -o coupling.mp4
```

The second command requires FFmpeg and a GPU build. Use the [prebuilt GLB](../examples/coupling.glb) to skip conversion. [Play it offline or on Pages](https://bherbruck.github.io/ironshot/#coupling) or inspect a [matched frame in Cycles](compare/coupling.md).

## Embed in a Rust host

For just a scene, use `ironshot::import::load(path)`. Use `StepOptions::load` to retain names, assembly paths and source placements.

```rust
use ironshot::{Material, export, import::step::StepOptions};
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let options = StepOptions {
        linear_deflection_mm: 0.05,
        angular_deflection_rad: 12_f64.to_radians(),
        timeout: Duration::from_secs(180),
        ..Default::default()
    };
    let mut model = options.load("coupling.step")?;
    for (part, instance) in model.parts.iter().zip(&mut model.scene.instances) {
        assert_eq!(part.id, instance.id);
        match part.name.as_str() {
            "M8 socket screw" => instance.material = Material::steel(),
            "Copper washer" => instance.material = Material::copper(),
            _ => {}
        }
    }
    std::fs::write("coupling.glb", export::glb(&model.scene)?)?;
    Ok(())
}
```

- `StepPart::name` identifies the product. `path` holds root-to-leaf occurrence names. Use `id` to match a pick or to find the instance after reordering the scene. Names need not be unique.
- `definition` identifies a tessellated color group. Repeated occurrences share an `Arc<Mesh>`. A part with several face colors produces a pickable instance per color group. XCAF surface and general colors become linear RGBA on the default material. Partial opacity selects alpha blending. Assign metal, glass or other physical materials in the host.
- `pick.face` is the zero-based face traversal index within the original product definition, preserved across color groups. These indices are local to an import and can change after a CAD revision. They are unrelated to STEP entity numbers.
- Open CASCADE converts source units to millimetres. `StepPart::placement` is an absolute CAD placement in double precision. Mesh coordinates are relative to a local anchor. The instance transform includes this anchor and the selected up-axis conversion. Set `options.space.origin` near a distant assembly before loading to retain precision in world coordinates. Convert display points back with `options.space.model_point`.
- For a live SolidCraft session with display triangles and authoritative face IDs, the [display mesh adapter](../integration/solidcraft.rs) passes those directly to Ironshot. It needs no Python process.

## Limits and diagnostics

Use trusted CAD files and a trusted interpreter. The worker receives the file on standard input and returns binary triangle records. The original path never becomes Python code. The child process isolates native failures and does not provide an operating-system sandbox. Open CASCADE can allocate memory during translation before output limits apply.

- Supply a single ISO 10303-21 exchange file. External STEP references detected by Open CASCADE are rejected before transfer. Collect linked products into a single file in the authoring system. Compressed STEP archives, drawings, PMI, constraints, edge-only wireframes and parametric history are outside this triangle interface.
- The loader limits input to 128 MiB and the worker stream to 512 MiB. It accepts at most 8 million mesh vertices, 16 million triangles, 1 million faces, 65,536 mesh definitions and 65,536 visible color-group instances. Repeated instances reuse geometry. The default worker deadline is 120 seconds.
- A missing interpreter or OCP module produces a diagnostic naming the worker dependency. For a model exceeding the tessellation limits, increase the deflections or export a smaller subassembly.

Run the optional native acceptance tests with the worker installed.

```sh
cargo test --release --locked --no-default-features --features import --test step -- --include-ignored --test-threads=1
```
