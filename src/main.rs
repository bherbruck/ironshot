//! Headless still, sequence, and animated GIF renderer.
mod output;
use anyhow::{Context, Result, ensure};
use bloodshot::{
    Camera, Exposure, Frame, PathTracer, Rasterizer, Renderer,
    animation::{FrameRate, Shutter, ShutterKernel},
    demo, import,
};
use clap::Parser;
use std::{
    f32::consts::TAU,
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Debug, Parser)]
#[command(
    version,
    about = "Render a CAD turntable or the built-in exploded bearing"
)]
struct Args {
    /// A GLB, glTF, OBJ or STL file. Omit for the bearing.
    input: Option<PathBuf>,
    /// Still (.png), animation (.gif), or PNG sequence (directory).
    #[arg(short, long, default_value = "bearing.png")]
    output: PathBuf,
    #[arg(long, default_value_t = 960)]
    width: u32,
    #[arg(long, default_value_t = 540)]
    height: u32,
    /// Frames in one complete loop.
    #[arg(long,default_value_t=96,value_parser=clap::value_parser!(u32).range(1..=1_000_000))]
    frames: u32,
    /// Start frame, also used to seek to a single PNG.
    #[arg(long, default_value_t = 0)]
    at: u32,
    #[arg(long,default_value_t=24,value_parser=clap::value_parser!(u32).range(1..=240))]
    fps: u32,
    /// Convert a Z-up source model into the renderer's Y-up frame.
    #[arg(long, requires = "input")]
    z_up: bool,
    /// Use a parallel projection.
    #[arg(long)]
    ortho: bool,
    /// Use the headless GPU rasterizer (requires the gpu Cargo feature).
    #[arg(long, conflicts_with = "trace")]
    gpu: bool,
    /// Trace this many paths per pixel on the CPU. Zero selects rasterization.
    #[arg(long, default_value_t = 0)]
    trace: u32,
    /// Indirect scattering events per path.
    #[arg(long,default_value_t=2,value_parser=clap::value_parser!(u32).range(0..=32))]
    bounces: u32,
    /// Spatial supersampling factor along each axis.
    #[arg(long,default_value_t=1,value_parser=clap::value_parser!(u32).range(1..=4))]
    scale: u32,
    /// Temporal taps over a 180-degree shutter.
    #[arg(long,default_value_t=1,value_parser=clap::value_parser!(u8).range(1..=16))]
    shutter: u8,
    /// Highlight a part by picking ID.
    #[arg(long)]
    outline: Option<u32>,
    /// Report the visible part and depth at X,Y in the first output.
    #[arg(long, value_names=["X","Y"],num_args=2)]
    pick: Option<Vec<u32>>,
    /// Time a full loop without writing images.
    #[arg(long)]
    bench: bool,
}

fn renderer(args: &Args, tracer: PathTracer) -> Result<Box<dyn Renderer>> {
    if args.gpu {
        #[cfg(feature = "gpu")]
        {
            let gpu = bloodshot::gpu::GpuRenderer::headless()
                .context("initializing the headless GPU renderer")?;
            if let Some(name) = gpu.adapter_name() {
                eprintln!("GPU adapter: {name}");
            }
            return Ok(Box::new(gpu));
        }
        #[cfg(not(feature = "gpu"))]
        anyhow::bail!(
            "--gpu requires GPU support. Rebuild with `cargo build --release --features gpu` or omit --gpu"
        );
    }
    if args.trace > 0 {
        Ok(Box::new(tracer))
    } else {
        Ok(Box::new(Rasterizer::default()))
    }
}

fn main() -> Result<()> {
    let args = Args::parse();
    let tracer = PathTracer {
        samples: args.trace,
        bounces: args.bounces,
        ..Default::default()
    };
    let mut renderer = renderer(&args, tracer)?;
    let mut frame = Frame::new(args.width, args.height)?;
    if let Some(p) = &args.pick {
        ensure!(
            p[0] < args.width && p[1] < args.height,
            "pick outside viewport"
        )
    }
    let rate = FrameRate::new(args.fps, 1)?;
    let period = f64::from(args.frames) / f64::from(args.fps);
    let shutter = Shutter::new(args.shutter, 180, ShutterKernel::Box)?;
    let mut exposure = (args.shutter > 1 || args.scale > 1)
        .then(|| Exposure::new(&frame, args.scale))
        .transpose()?;
    let mut scene = match &args.input {
        Some(path) => import::load(path).with_context(|| format!("opening {}", path.display()))?,
        None => demo::scene()?,
    };
    if args.z_up {
        let basis = bloodshot::cad::UpAxis::Z.matrix();
        for part in &mut scene.instances {
            part.transform = basis * part.transform;
        }
    }
    if args.input.is_some() {
        scene.lighting.studio = Some(bloodshot::Studio {
            intensity: 0.35,
            rotation: 0.0,
        });
    }
    scene.validate()?;
    let (min, max) = scene.bounds().context("no visible geometry")?;
    let mut base = if args.input.is_some() {
        Camera::fit(min, max, frame.aspect())
    } else {
        demo::camera(frame.aspect())
    };
    if args.ortho {
        base = base.orthographic()
    }
    ensure!(base.is_valid(), "invalid camera for these scene bounds");
    let lighting = scene.lighting.clone();
    // A camera-only turntable keeps the same world-space acceleration structure.
    let model = (args.input.is_some() && args.trace > 0).then(|| std::mem::take(&mut scene));
    let prepared = model.as_ref().map(|s| tracer.prepare(s));
    let mut draw = |time: Duration, target: &mut Frame| {
        let phase = (time.as_secs_f64() / period).fract() as f32;
        let cam = if args.input.is_some() {
            base.orbit(TAU * phase, 0.)
        } else {
            demo::animate(&mut scene, phase);
            base
        };
        if let Some(static_scene) = &prepared {
            static_scene.render(&cam, target);
            Ok(())
        } else {
            renderer.render_frame(&scene, &cam, target)
        }
    };
    let mut out = output::Output::new(&args)?;
    let count = if matches!(out, output::Output::Still(_)) {
        1
    } else {
        args.frames
    };
    let mut elapsed = Duration::ZERO;
    for i in 0..count {
        let index = u64::from(args.at) + u64::from(i);
        let start = Instant::now();
        if let Some(exposure) = &mut exposure {
            exposure.try_render(
                &mut frame,
                &lighting,
                shutter.samples(rate, index),
                &mut draw,
            )
        } else {
            draw(rate.time(index), &mut frame)
        }
        .with_context(|| format!("rendering frame {index}"))?;
        if let Some(id) = args.outline {
            frame.outline(id, [255, 159, 45, 255])
        }
        elapsed += start.elapsed();
        if i == 0
            && let Some(p) = &args.pick
        {
            if let Some(hit) = frame.pick(p[0], p[1]) {
                println!(
                    "id={} face={} depth={} rgba={:?}",
                    hit.id, hit.face, hit.depth, hit.rgba
                )
            } else {
                println!("background")
            }
        }
        out.write(&frame, index, args.fps)?;
    }
    out.finish()?;
    let seconds = elapsed.as_secs_f64();
    let unit = if count == 1 { "frame" } else { "frames" };
    eprintln!(
        "{count} {unit} at {}x{} | {:.2} ms/frame | {:.2} fps (render only)",
        args.width,
        args.height,
        1000. * seconds / f64::from(count),
        f64::from(count) / seconds
    );
    Ok(())
}
