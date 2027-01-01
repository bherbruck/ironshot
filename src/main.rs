//! Headless still, sequence, and video renderer.
mod audio;
mod batch;
mod blend;
mod bloodshot;
mod capture;
mod catalog;
mod composite;
mod filter;
mod inspect;
mod output;
mod plate;
mod project;
mod sound;
use anyhow::{Context, Result, ensure};
use capture::Capture;
use clap::{CommandFactory, FromArgMatches, Parser, ValueEnum};
use ironshot::{
    Camera, Exposure, Frame, Material, PathTracer, Rasterizer, Renderer, Scene,
    animation::{FrameRate, Shutter, ShutterKernel},
    cycles::{Cycles, Settings},
    demo,
    denoise::OidnDevice,
    glam::Vec3,
    import,
    product::{Rig, ground},
    shading::Hdri,
    trace::{AdaptiveSampling, Bvh, Caustics, Guiding, passes::LightPasses},
};
use std::{
    f32::consts::TAU,
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, ValueEnum, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Set {
    Softbox,
    Strip,
    Catalog,
    Focus,
}

#[derive(Clone, Copy, Debug, ValueEnum, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum LightShape {
    Rectangle,
    Ellipse,
}

impl From<LightShape> for ironshot::shading::AreaShape {
    fn from(value: LightShape) -> Self {
        match value {
            LightShape::Rectangle => Self::Rectangle,
            LightShape::Ellipse => Self::Ellipse,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Finish {
    Steel,
    Aluminum,
    Copper,
    Anodized,
    Glass,
    Rubber,
    Plastic,
}

impl Finish {
    fn material(self) -> Material {
        match self {
            Self::Steel => Material::steel(),
            Self::Aluminum => Material::brushed_aluminum(),
            Self::Copper => Material::copper(),
            Self::Anodized => Material::anodized(Vec3::new(0.05, 0.21, 0.5)),
            Self::Glass => Material::glass(),
            Self::Rubber => Material::rubber(),
            Self::Plastic => Material::plastic(Vec3::new(0.83, 0.13, 0.025)),
        }
    }
}

#[derive(Debug, Clone, Parser)]
#[command(
    version,
    about = "Render a CAD turntable or the built-in exploded bearing"
)]
struct Args {
    #[command(subcommand)]
    command: Option<inspect::Command>,
    /// Resume an independent-frame directory render and repair missing or changed files.
    #[arg(long, conflicts_with_all=["temporal","bench","qa_report","cycles","pick"])]
    resume: bool,
    /// Render a 1-based shard I/N, e.g. 2/4. Implies verified resume.
    #[arg(long, conflicts_with_all=["temporal","bench","qa_report","cycles","pick"])]
    shard: Option<batch::Shard>,
    /// Override a project field with a JSON value, e.g. tracks.0.0.pitch=[5,15].
    #[arg(long = "set", requires = "project", value_name = "PATH=JSON")]
    overrides: Vec<String>,
    /// Write per-frame hashes, luma changes and part bounds to a new JSONL file.
    #[arg(long)]
    qa_report: Option<PathBuf>,
    /// Write linear EXR frames instead of PNGs to an output directory.
    #[arg(long, conflicts_with_all=["outline","bench"])]
    exr_sequence: bool,
    /// Write native surface, motion and Cryptomatte passes or authored .blend passes.
    #[arg(long)]
    multilayer: bool,
    /// Include additive direct and indirect lighting in a raw CPU or GPU multilayer EXR.
    #[arg(long, requires = "multilayer", conflicts_with_all=["denoise","temporal","cycles"])]
    lighting_passes: bool,
    /// Group a light by name for EXR relighting. Repeat for each source, e.g. Key=area:0.
    #[arg(long, requires = "lighting_passes", value_name = "NAME=SOURCE")]
    light_group: Vec<String>,
    /// Camera samples per shutter tap for native object mattes (default 8).
    #[arg(long, requires="multilayer",value_parser=clap::value_parser!(u32).range(1..=64))]
    matte_samples: Option<u32>,
    /// A GLB, glTF, OBJ, STL, STEP (requires cadquery-ocp) or BLEND file. Omit for the bearing.
    input: Option<PathBuf>,
    /// Render an edit with layered shots and frame-accurate transitions from JSON.
    #[arg(long,conflicts_with_all=["input","bake_motion","frames","temporal","shadow_catcher"])]
    project: Option<PathBuf>,
    /// Render up to this many frames of a project starting at --at.
    #[arg(long,requires="project",value_parser=clap::value_parser!(u32).range(1..=1_000_000))]
    limit: Option<u32>,
    /// Composite a lower-third title with --font.
    #[arg(long, requires = "font")]
    title: Option<String>,
    /// Local TrueType or OpenType font for --title.
    #[arg(long, requires = "title")]
    font: Option<PathBuf>,
    /// Mix a supplied local audio track into MP4, MOV or WAV. Repeat for layers.
    #[arg(long)]
    audio: Vec<PathBuf>,
    /// Route and process supplied audio using a JSON bus graph.
    #[arg(long)]
    mix: Option<PathBuf>,
    #[arg(skip)]
    sound_mix: Option<sound::Mix>,
    #[arg(skip)]
    sound: Vec<Vec<sound::Strip>>,
    /// Normalize supplied audio to this LUFS target with a -1 dBTP ceiling.
    #[arg(long, allow_hyphen_values = true)]
    lufs: Option<f32>,
    /// Scene (GLB, BLEND), still (PNG, EXR), animation (GIF, MP4, MOV), or PNG sequence (directory).
    #[arg(short, long, default_value = "bearing.png")]
    output: PathBuf,
    #[arg(long, default_value_t = 960)]
    width: u32,
    #[arg(long, default_value_t = 540)]
    height: u32,
    /// Bake rigid animation or a static model's camera orbit into GLB or BLEND.
    #[arg(long, conflicts_with = "at")]
    bake_motion: bool,
    /// Frames in one complete loop.
    #[arg(long,default_value_t=96,value_parser=clap::value_parser!(u32).range(1..=1_000_000))]
    frames: u32,
    /// Start frame, also used to seek to a single PNG.
    #[arg(long, default_value_t = 0)]
    at: u32,
    #[arg(long,default_value_t=24,value_parser=clap::value_parser!(u32).range(1..=240))]
    fps: u32,
    #[arg(skip)]
    edit_rate: Option<FrameRate>,
    /// Encode an MP4 with HEVC instead of H.264 (requires FFmpeg with libx265).
    #[arg(long)]
    hevc: bool,
    /// Convert a Z-up source model into the renderer's Y-up frame. Automatic for STEP.
    #[arg(long, requires = "input")]
    z_up: bool,
    /// STEP tessellation chordal deflection in millimetres (default 0.1).
    #[arg(long, requires = "input", value_name = "MM")]
    step_deflection: Option<f64>,
    /// STEP tessellation angular deflection in degrees (default about 20).
    #[arg(long, requires = "input", value_name = "DEGREES")]
    step_angle: Option<f64>,
    /// Treat STEP coordinates as Y-up instead of the default Z-up.
    #[arg(long, requires = "input", conflicts_with = "z_up")]
    step_y_up: bool,
    /// Use a glTF animation clip (zero-based) instead of a turntable.
    #[arg(long, requires = "input", conflicts_with = "z_up")]
    clip: Option<usize>,
    /// Select a zero-based scene within glTF or GLB.
    #[arg(long, requires = "input")]
    gltf_scene: Option<usize>,
    /// Select a zero-based KHR_materials_variants finish.
    #[arg(long, requires = "input")]
    gltf_variant: Option<usize>,
    /// Keep all glTF material variants, cameras and punctual lights in GLB output.
    #[arg(long, requires="input", conflicts_with_all=["gltf_variant","material","z_up","abbe","studio","hdri"])]
    keep_variants: bool,
    /// Use the indexed camera in the selected glTF scene, following its animation.
    #[arg(long, requires="input", conflicts_with_all=["z_up","ortho","zoom","pitch","bake_motion"])]
    gltf_camera: Option<usize>,
    /// Optical zoom relative to automatic framing.
    #[arg(long, default_value_t = 1.)]
    zoom: f32,
    /// Change the camera elevation by this many degrees.
    #[arg(long, default_value_t = 0., allow_hyphen_values = true)]
    pitch: f32,
    /// Use a parallel projection.
    #[arg(long)]
    ortho: bool,
    /// Use GPU rasterization or, with --trace, compute path tracing.
    #[arg(long)]
    gpu: bool,
    /// Request experimental native hardware ray queries, falling back to GPU compute.
    #[arg(long, requires = "gpu", conflicts_with = "cycles")]
    ray_query: bool,
    /// Use local Blender Cycles (set IRONSHOT_BLENDER if blender is not on PATH).
    #[arg(long, conflicts_with = "bevel")]
    cycles: bool,
    /// Enable Cycles shadow caustics (MNEE) on lamps and glass parts.
    ///
    /// Use with --cycles or .blend output. Transmissive parts cast caustics
    /// on the other parts. Mesh emitters and HDR environments are excluded.
    #[arg(long, conflicts_with = "caustics")]
    shadow_caustics: bool,
    /// Trace this many paths per pixel. Zero selects rasterization.
    #[arg(long, default_value_t = 0)]
    trace: u32,
    /// Indirect scattering events per path (default 2 in Ironshot, 8 in Cycles).
    #[arg(long,value_parser=clap::value_parser!(u32).range(0..=32))]
    bounces: Option<u32>,
    /// Stop converged pixels early (CPU path tracing or Cycles).
    #[arg(long)]
    adaptive: bool,
    /// Broaden glossy paths after diffuse scattering (GPU tracer, 0 disables).
    #[arg(long, requires = "gpu", conflicts_with = "cycles")]
    glossy_filter: Option<f32>,
    /// Train a diffuse path guide for CPU or GPU tracing.
    ///
    /// Use 1–10,000,000 extra CPU training paths across the view. Requires
    /// positive --trace samples and at least one bounce. Unavailable in Cycles.
    #[arg(long, value_name = "PATHS", conflicts_with = "cycles",
        value_parser = clap::value_parser!(u32).range(1..=10_000_000))]
    guide: Option<u32>,
    /// Launch photons for refractive caustics on CPU or GPU.
    ///
    /// Requires positive --trace samples. Use 1–10,000,000 photons on CPU
    /// or 1–1,048,576 on GPU. Unavailable in Cycles.
    #[arg(long, value_name = "PHOTONS", conflicts_with = "cycles",
        value_parser = clap::value_parser!(u32).range(1..=10_000_000))]
    caustics: Option<u32>,
    /// Caustic gathering radius in scene units (default automatic).
    #[arg(long, requires = "caustics")]
    caustic_radius: Option<f32>,
    /// Filter still frames using guided denoising or Cycles Open Image Denoise.
    #[arg(long, conflicts_with = "temporal")]
    denoise: bool,
    /// Filter native traced RGB with Open Image Denoise 2 and surface guides.
    ///
    /// Set IRONSHOT_OIDN to the absolute path to the trusted shared library.
    /// An absolute IRONSHOT_BLENDER path can also supply the runtime.
    #[arg(long, conflicts_with_all=["cycles", "temporal", "lighting_passes"])]
    oidn: bool,
    /// OIDN device, independent of --gpu. Defaults to CPU.
    #[arg(long, requires = "oidn", value_enum)]
    oidn_device: Option<OidnDevice>,
    /// Accumulate adjacent animation frames with reprojection, then filter.
    #[arg(long)]
    temporal: bool,
    /// Override all model materials.
    #[arg(long, value_enum)]
    material: Option<Finish>,
    /// Set the Abbe number on transmissive materials. Zero disables dispersion.
    #[arg(long, conflicts_with = "cycles")]
    abbe: Option<f32>,
    /// Place a three-panel studio around the model.
    #[arg(long, value_enum)]
    studio: Option<Set>,
    /// Full emission cone in degrees for each studio panel (0 < degrees <= 180).
    #[arg(long, requires = "studio", value_name = "DEGREES")]
    spread: Option<f32>,
    /// Change the studio panels' outline, preserving their flux.
    #[arg(long, requires = "studio", value_enum)]
    light_shape: Option<LightShape>,
    /// Load a Radiance HDR panorama for lighting and reflections.
    #[arg(long)]
    hdri: Option<PathBuf>,
    /// Rotate the environment in degrees.
    #[arg(long, requires = "hdri", allow_negative_numbers = true)]
    rotation: Option<f32>,
    /// Linear panorama radiance multiplier.
    #[arg(long, requires = "hdri")]
    strength: Option<f32>,
    /// Adjust display exposure in stops. EXR stays scene-linear.
    #[arg(long, allow_negative_numbers = true)]
    exposure: Option<f32>,
    /// Scale AgX contrast about middle gray in log space (0.25..4).
    #[arg(long, default_value_t = 1.)]
    log_contrast: f32,
    /// Redistribute this fraction of highlight energy into bloom (0..1).
    #[arg(long, default_value_t = 0.)]
    bloom: f32,
    /// Corner light loss (0..1).
    #[arg(long, default_value_t = 0.)]
    vignette: f32,
    /// Monochrome display grain (0..1).
    #[arg(long, default_value_t = 0.)]
    grain: f32,
    /// Apply a display-referred 1D or 3D .cube color table.
    #[arg(long)]
    lut: Option<PathBuf>,
    /// Apply a scene-linear compositing graph from a JSON file after titles.
    #[arg(long, conflicts_with_all=["multilayer", "bench"])]
    composite: Option<PathBuf>,
    /// Lens radius in scene units.
    #[arg(long, conflicts_with = "ortho")]
    aperture: Option<f32>,
    /// Axial distance to the focus plane.
    #[arg(long, requires = "aperture")]
    focus: Option<f32>,
    /// Round hard shading edges within this object-space radius (CPU tracer).
    #[arg(long, conflicts_with = "gpu")]
    bevel: Option<f32>,
    /// Add a neutral floor below the subject.
    #[arg(long, conflicts_with = "shadow_catcher")]
    ground: bool,
    /// Export the model and its neutral shadow on a clear background.
    #[arg(long)]
    shadow_catcher: bool,
    /// Clear the camera background. Use --scale for edge coverage.
    #[arg(long)]
    transparent: bool,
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

fn cycles_renderer(args: &Args) -> Cycles {
    Cycles::new(Settings {
        gpu: args.gpu,
        samples: args.trace,
        bounces: args.bounces.unwrap_or(8),
        denoise: args.denoise,
        adaptive: args.adaptive,
        transparent: args.transparent,
        shadow_caustics: args.shadow_caustics,
        ..Settings::default()
    })
}

/// Fully resolved for each draw, including the default and disabled states.
/// One backend may serve several overlapping shots or child compositions.
#[derive(Clone, Copy)]
struct ShotOptions {
    transparent: bool,
    denoise: bool,
    caustics: Option<Caustics>,
}

impl ShotOptions {
    fn new(args: &Args) -> Result<Self> {
        let photons = args.caustics.unwrap_or(0);
        ensure!(
            photons <= 10_000_000,
            "caustics supports at most 10000000 photons"
        );
        ensure!(
            photons > 0 || args.caustic_radius.is_none(),
            "caustic_radius requires a positive caustics count"
        );
        // The gather kernel uses a squared distance and its reciprocal.
        ensure!(
            args.caustic_radius
                .is_none_or(|r| r > 0. && (r * r).is_normal()),
            "--caustic-radius must be positive with a finite, normal squared radius"
        );
        ensure!(
            photons == 0 || !args.cycles,
            "caustics is unavailable in Cycles"
        );
        // An authored shot can be inspected and previewed without tracing.
        ensure!(
            args.trace == 0 || !args.gpu || photons <= 1_048_576,
            "GPU --caustics supports at most 1048576 photons"
        );
        Ok(Self {
            transparent: args.transparent,
            denoise: args.denoise,
            caustics: (photons > 0 && args.trace > 0).then(|| Caustics {
                photons,
                radius: args.caustic_radius.unwrap_or(0.),
                ..Caustics::default()
            }),
        })
    }
}

enum Backend {
    Cycles(Box<Cycles>),
    Preview(Rasterizer),
    #[cfg(feature = "gpu")]
    Gpu(Box<ironshot::gpu::GpuRenderer>),
    Cpu {
        bvh: Box<Bvh>,
        adaptive: bool,
        guiding: Option<Guiding>,
        tracer: PathTracer,
    },
    #[cfg(feature = "gpu")]
    Compute(Box<ironshot::gpu::trace::GpuPathTracer>),
}

impl Backend {
    fn new(args: &Args) -> Result<Self> {
        if args.cycles {
            return Ok(Self::Cycles(Box::new(cycles_renderer(args))));
        }
        ensure!(
            !(args.adaptive && args.gpu),
            "GPU adaptive sampling needs --cycles"
        );
        let guiding = args.guide.map(|paths| Guiding {
            paths,
            ..Guiding::default()
        });
        if args.gpu {
            #[cfg(feature = "gpu")]
            {
                use ironshot::gpu::{GpuRenderer, trace::GpuPathTracer};
                ensure!(
                    args.trace <= 4096,
                    "GPU tracing allows up to 4096 paths per pixel"
                );
                if args.trace > 0 {
                    let depth = args.bounces.unwrap_or(2);
                    let mut gpu = if args.ray_query {
                        let tracer = GpuPathTracer::headless_with_ray_query(args.trace, depth)?;
                        eprintln!(
                            "Ray queries: {}",
                            if tracer.uses_ray_query() {
                                "hardware"
                            } else {
                                "unavailable, using compute traversal"
                            }
                        );
                        tracer
                    } else {
                        GpuPathTracer::headless(args.trace, depth)?
                    };
                    if let Some(strength) = args.glossy_filter {
                        gpu.glossy_filter = strength;
                    }
                    gpu.guiding = guiding;
                    eprintln!("GPU tracer: {}", gpu.adapter_name().unwrap_or("unknown"));
                    return Ok(Self::Compute(Box::new(gpu)));
                }
                let gpu = GpuRenderer::headless()?;
                eprintln!("GPU adapter: {}", gpu.adapter_name().unwrap_or("unknown"));
                return Ok(Self::Gpu(Box::new(gpu)));
            }
            #[cfg(not(feature = "gpu"))]
            anyhow::bail!("--gpu requires GPU support. Rebuild with --features gpu or omit --gpu");
        }
        if args.trace > 0 {
            let mut bvh = Box::<Bvh>::default();
            if let Some(radius) = args.bevel {
                ensure!(
                    radius.is_finite() && radius > 0.,
                    "bevel radius must be finite and positive"
                );
                bvh.set_bevel(radius, 120f32.to_radians());
            }
            return Ok(Self::Cpu {
                bvh,
                adaptive: args.adaptive,
                guiding,
                tracer: PathTracer {
                    samples: args.trace,
                    bounces: args.bounces.unwrap_or(2),
                    seed: 0,
                },
            });
        }
        Ok(Self::Preview(Rasterizer::default()))
    }

    fn render(
        &mut self,
        scene: &Scene,
        cam: &Camera,
        target: &mut Frame,
        seed: u32,
        capture: &Capture,
        ShotOptions {
            transparent,
            caustics,
            denoise,
        }: ShotOptions,
    ) -> Result<Option<LightPasses>> {
        match self {
            Self::Cycles(renderer) => {
                renderer.settings.seed = seed;
                renderer.settings.denoise = denoise;
                renderer.settings.transparent = transparent;
                renderer.render_frame(scene, cam, target)?;
            }
            Self::Preview(renderer) if transparent => {
                renderer.render_transparent(scene, cam, target)
            }
            Self::Preview(renderer) => renderer.render_frame(scene, cam, target)?,
            #[cfg(feature = "gpu")]
            Self::Gpu(renderer) => {
                renderer.transparent = transparent;
                renderer.render_frame(scene, cam, target)?;
            }
            #[cfg(feature = "gpu")]
            Self::Compute(renderer) => {
                renderer.transparent = transparent;
                renderer.caustics = caustics;
                renderer.seed = seed;
                match capture {
                    Capture::Beauty => {}
                    Capture::Lighting => {
                        return Ok(Some(renderer.render_lighting(scene, cam, target, None)?));
                    }
                    Capture::Grouped(groups) => {
                        return Ok(Some(renderer.render_lighting(
                            scene,
                            cam,
                            target,
                            Some(groups),
                        )?));
                    }
                }
                // Bound the work of each submission on desktop GPUs.
                let requested = renderer.samples;
                renderer.reset();
                let batch = 128;
                while renderer.accumulated_samples() < requested {
                    renderer.samples = (requested - renderer.accumulated_samples()).min(batch);
                    renderer.render_progressive(scene, cam, target)?;
                }
                renderer.samples = requested;
            }
            Self::Cpu {
                tracer,
                bvh,
                adaptive,
                guiding,
            } => {
                tracer.seed = seed;
                let mut prepared = tracer.prepare_cached(scene, bvh);
                if transparent {
                    prepared = prepared.with_transparent_background();
                }
                if let Some(options) = caustics {
                    prepared = prepared.with_caustics(options);
                }
                if let Some(options) = *guiding {
                    prepared = prepared.with_guiding(cam, target.aspect(), options);
                }
                let settings = adaptive.then(AdaptiveSampling::default);
                match capture {
                    Capture::Lighting => {
                        return Ok(Some(prepared.render_lighting(cam, target, settings)?));
                    }
                    Capture::Grouped(groups) => {
                        return Ok(Some(
                            prepared.render_grouped(cam, target, settings, groups)?,
                        ));
                    }
                    Capture::Beauty => {}
                }
                if let Some(settings) = settings {
                    prepared.render_adaptive(cam, target, settings);
                } else {
                    prepared.render(cam, target);
                }
            }
        }
        Ok(None)
    }
}

struct Shot {
    rig: Option<VariantRig>,
    scene: Scene,
    base: Camera,
    receiver: Option<u32>,
    motion: Option<import::Motion>,
}

struct VariantRig {
    variants: Vec<ironshot::export::MaterialVariant>,
    cameras: Vec<import::GltfCamera>,
}

impl VariantRig {
    fn sample(&mut self, motion: Option<&import::Motion>, phase: f64) -> Result<()> {
        if let Some(motion) = motion {
            let seconds = clip_seconds(phase, motion.duration());
            for (i, lens) in self.cameras.iter_mut().enumerate() {
                lens.camera = motion.camera_at(i, seconds)?;
            }
        }
        Ok(())
    }
}

// Frame boundaries are floored to whole nanoseconds. Anchor to the exact
// frame number so the first frame of each loop cannot round down to its
// predecessor. Only the shutter offset depends on the timestamp.
fn loop_phase(rate: FrameRate, frames: u32, index: u64, time: Duration) -> f64 {
    let period = f64::from(frames);
    rate.sample_frame(index, time).rem_euclid(period) / period
}

// Rounding normalized time to f32 before scaling can move a STEP key one
// ULP into the previous pose. Round once in the clip's own time units.
fn clip_seconds(phase: f64, duration: f32) -> f32 {
    (phase * f64::from(duration)) as f32
}

fn setup(args: &Args, aspect: f32, demo: Option<project::Demo>) -> Result<Shot> {
    let planetary = matches!(demo, Some(project::Demo::Planetary));
    let celadon = matches!(demo, Some(project::Demo::Celadon));
    ensure!(
        args.trace > 0
            || !(args.adaptive
                || args.glossy_filter.is_some()
                || args.aperture.is_some()
                || args.shadow_catcher
                || args.bevel.is_some()),
        "glossy filtering, adaptive, aperture, shadow catcher and bevel need --trace N with N > 0"
    );
    ensure!(
        !(args.gpu && args.trace == 0 && args.hdri.is_some()),
        "HDRI requires --trace N on GPU"
    );
    ensure!(
        args.studio.is_some() || (args.light_shape.is_none() && args.spread.is_none()),
        "light_shape and spread require a studio"
    );
    let mut authored = None;
    let mut rig = None;
    let mut has_lighting = false;
    let step = args
        .input
        .as_deref()
        .and_then(std::path::Path::extension)
        .is_some_and(|e| e.eq_ignore_ascii_case("step") || e.eq_ignore_ascii_case("stp"));
    ensure!(
        step || (args.step_angle.is_none() && args.step_deflection.is_none() && !args.step_y_up),
        "STEP options require a .step or .stp input"
    );
    let (mut scene, mut motion) = match (&args.input, args.clip) {
        (Some(path), _) if step => {
            ensure!(
                args.clip.is_none()
                    && args.gltf_scene.is_none()
                    && args.gltf_camera.is_none()
                    && args.gltf_variant.is_none()
                    && !args.keep_variants,
                "STEP input does not contain glTF cameras, scenes, variants or clips"
            );
            let mut options = import::step::StepOptions::default();
            if let Some(mm) = args.step_deflection {
                options.linear_deflection_mm = mm;
            }
            if let Some(angle) = args.step_angle {
                options.angular_deflection_rad = angle.to_radians();
            }
            if args.step_y_up {
                options.space.up = ironshot::cad::UpAxis::Y;
            }
            (
                options
                    .load(path)
                    .with_context(|| format!("opening {}", path.display()))?
                    .scene,
                None,
            )
        }
        (Some(path), clip)
            if args.gltf_scene.is_some()
                || args.keep_variants
                || args.gltf_variant.is_some()
                || args.gltf_camera.is_some()
                || path.extension().is_some_and(|e| {
                    e.eq_ignore_ascii_case("glb") || e.eq_ignore_ascii_case("gltf")
                }) =>
        {
            let options = import::GltfOptions {
                scene: args.gltf_scene,
                clip,
            };
            let loaded = match args.gltf_variant {
                Some(index) => options.load_variant(path, index)?,
                None if args.keep_variants => {
                    let (loaded, variants) = options.load_variants(path)?;
                    rig = Some(VariantRig {
                        variants,
                        cameras: loaded.cameras.clone(),
                    });
                    loaded
                }
                None => options.load(path)?,
            };
            has_lighting = loaded.has_lighting;
            if let Some(index) = args.gltf_camera {
                let lens = loaded.cameras.get(index).with_context(|| {
                    format!(
                        "camera {index} unavailable ({} cameras in scene)",
                        loaded.cameras.len()
                    )
                })?;
                if let Some(ratio) = lens.aspect_ratio
                    && (ratio - aspect).abs() > 1e-4
                {
                    eprintln!(
                        "Using output aspect {aspect:.4} instead of glTF camera aspect {ratio:.4}"
                    );
                }
                authored = Some(lens.camera);
            }
            (loaded.scene, loaded.motion)
        }
        (Some(path), Some(clip)) => {
            let (scene, motion) = import::load_animated(path, clip)?;
            (scene, Some(motion))
        }
        (Some(path), None) => (
            import::load(path).with_context(|| format!("opening {}", path.display()))?,
            None,
        ),
        _ if celadon => (
            ironshot::celadon::Settings::default()
                .scene()
                .map_err(anyhow::Error::msg)?,
            None,
        ),
        _ if planetary => (
            ironshot::planetary::scene().map_err(anyhow::Error::msg)?,
            None,
        ),
        _ => (demo::scene()?, None),
    };
    if args.input.is_some() && !has_lighting {
        scene.lighting.studio = Some(ironshot::Studio {
            intensity: 0.35,
            rotation: 0.,
        });
    }
    if args.z_up && has_lighting {
        let transform = ironshot::cad::UpAxis::Z.matrix();
        for sun in &mut scene.lighting.lights {
            sun.direction = transform.transform_vector3(sun.direction);
        }
        for lamp in &mut scene.lighting.punctual {
            lamp.position = transform.transform_point3(lamp.position);
            if let Some(spot) = &mut lamp.spot {
                spot.direction = transform.transform_vector3(spot.direction);
            }
        }
    }
    if let Some(clip) = &mut motion {
        clip.set_materials_enabled(args.material.is_none());
        clip.set_abbe_override(args.abbe);
    }
    for part in &mut scene.instances {
        if args.z_up && !step {
            part.transform = ironshot::cad::UpAxis::Z.matrix() * part.transform;
        }
        if let Some(finish) = args.material {
            part.material = finish.material();
            part.textures = None;
        }
        if let Some(abbe) = args.abbe
            && part.material.transmission > 0.
        {
            part.material.abbe = abbe;
        }
    }
    if args.gpu
        && scene.instances.iter().any(|p| {
            args.trace == 0 && (p.material.anisotropy != 0. || p.material.subsurface != 0.)
        })
    {
        eprintln!("Omit --gpu for full CPU material shading.");
    }
    if args.trace == 0 && scene.instances.iter().any(|p| p.material.transmission > 0.) {
        eprintln!("Use --trace 32 --bounces 8 for refractive glass.");
    }

    let (lo, hi) = match &motion {
        Some(clip) => {
            let bounds = clip.sampled_bounds(&scene);
            clip.try_pose(&mut scene, 0.)?;
            bounds
        }
        None => scene.bounds(),
    }
    .context("no visible geometry")?;
    let mut camera = if let Some(lens) = authored {
        lens
    } else if celadon {
        ironshot::celadon::Settings::default().camera(0.)
    } else if planetary {
        ironshot::planetary::camera(aspect)
    } else if args.input.is_some() {
        Camera::fit(lo, hi, aspect)
    } else {
        demo::camera(aspect)
    };
    if args.ortho {
        camera = camera.orthographic();
    }
    ensure!(
        args.zoom.is_finite() && args.zoom > 0. && args.pitch.is_finite(),
        "zoom must be positive and camera angles must be finite"
    );
    if authored.is_none() {
        camera = camera.orbit(0., args.pitch.to_radians());
    }
    if args.zoom != 1. {
        camera.projection = camera.projection.zoomed(args.zoom);
    }
    if let Some(r) = args.aperture {
        camera.lens_radius = r;
        camera.focus_distance = args.focus;
    }
    ensure!(
        camera.is_valid(),
        "invalid camera, focus distance or lens radius"
    );
    if (args.hdri.is_some() || args.studio.is_some())
        && let Some(clip) = &mut motion
    {
        clip.unbind_lights();
    }
    if let Some(set) = args.studio {
        let rig = match set {
            Set::Focus => Rig::Focus,
            Set::Strip => Rig::Strip,
            Set::Catalog => Rig::Catalog,
            Set::Softbox => Rig::Softbox,
        };
        ensure!(
            rig.apply(&mut scene),
            "studio requires nondegenerate bounds"
        );
        ensure!(
            ironshot::product::override_panels(
                &mut scene.lighting,
                args.spread,
                args.light_shape.map(Into::into),
            ),
            "invalid studio lights, spread must be positive and at most 180 degrees"
        );
    }
    if let Some(path) = &args.hdri {
        let env = Hdri::load(path)?
            .with_rotation(args.rotation.unwrap_or(0.).to_radians())?
            .with_strength(args.strength.unwrap_or(1.))?;
        scene.lighting.hdri = Some(std::sync::Arc::new(env));
        scene.lighting.lights.clear();
        scene.lighting.punctual.clear();
        scene.lighting.studio = None;
        scene.lighting.ambient = Vec3::ZERO;
    }
    if let Some(ev) = args.exposure {
        scene.lighting.exposure = ev;
    }
    let receiver = if args.ground || args.shadow_catcher {
        let mut floor = Material::srgb(if matches!(args.studio, Some(Set::Catalog)) {
            [232, 232, 232]
        } else {
            [86, 91, 101]
        });
        floor.roughness = 0.75;
        let id = ground(&mut scene, floor).context("failed to position floor")?;
        args.shadow_catcher.then_some(id)
    } else {
        None
    };
    scene.validate()?;
    Ok(Shot {
        rig,
        scene,
        base: camera,
        receiver,
        motion,
    })
}

impl Args {
    fn rate(&self) -> Result<FrameRate> {
        Ok(self.edit_rate.unwrap_or(FrameRate::new(self.fps, 1)?))
    }
}

fn main() -> Result<()> {
    execute(Args::command().get_matches())
}

fn execute(matches: clap::ArgMatches) -> Result<()> {
    let mut args = Args::from_arg_matches(&matches)?;
    if let Some(command) = args.command.take() {
        return command.run();
    }
    if args
        .input
        .as_deref()
        .and_then(|p| p.extension())
        .is_some_and(|s| s.eq_ignore_ascii_case("blend"))
    {
        return blend::run(&args, &matches);
    }
    ensure!(
        args.guide.is_none() || (args.trace > 0 && args.bounces != Some(0)),
        "--guide requires positive --trace samples and at least one bounce"
    );
    let ext = args
        .output
        .extension()
        .and_then(|x| x.to_str())
        .unwrap_or_default();
    ensure!(
        !args.exr_sequence || args.output.extension().is_none(),
        "--exr-sequence requires a directory without an extension"
    );
    if let Some(value) = args.abbe {
        ensure!(
            value.is_finite() && value >= 0. && (args.trace > 0 || ext.eq_ignore_ascii_case("glb")),
            "--abbe requires a finite nonnegative value and native tracing or GLB output"
        );
    }
    ensure!(
        !args.ray_query || args.trace > 0,
        "--ray-query needs --gpu and positive --trace samples"
    );
    ensure!(
        !args.lighting_passes || args.trace > 0,
        "--lighting-passes needs a positive --trace sample count"
    );
    if args.multilayer {
        ensure!(
            ext.eq_ignore_ascii_case("exr") || args.exr_sequence,
            "--multilayer requires .exr or --exr-sequence"
        );
        ensure!(
            !args.cycles
                && args.project.is_none()
                && !args.bench
                && !args.shadow_catcher
                && args.title.is_none(),
            "native passes need one 3D shot without a title or shadow catcher. For authored Cycles passes supply a .blend file"
        );
        ensure!(
            args.width.saturating_mul(args.height) <= 16_777_216,
            "native passes support up to 16 megapixels"
        );
    }
    let checkpointed = args.resume || args.shard.is_some();
    ensure!(
        !checkpointed || args.output.extension().is_none(),
        "verified rendering requires a sequence directory"
    );
    ensure!(
        checkpointed || !args.output.join(batch::STORE).exists(),
        "use --resume or a new directory for a checkpointed sequence"
    );
    let save_blend = ext.eq_ignore_ascii_case("blend");
    let save_glb = ext.eq_ignore_ascii_case("glb");
    let wav = ext.eq_ignore_ascii_case("wav");
    if args.oidn {
        ensure!(
            !(save_blend || save_glb || wav),
            "--oidn requires rendered output"
        );
        ensure!(args.trace > 0, "--oidn requires positive --trace samples");
        args.denoise = true;
    }
    if args.shadow_caustics {
        ensure!(
            !(save_glb || wav),
            "--shadow-caustics requires rendered output or .blend output"
        );
        ensure!(
            args.cycles || save_blend,
            "--shadow-caustics requires --cycles or .blend output"
        );
    }
    ensure!(
        args.guide.is_none() || !(save_blend || save_glb || wav),
        "--guide requires rendered output"
    );
    if args.caustics.is_some() {
        ensure!(
            !(save_blend || save_glb || wav),
            "--caustics requires rendered output"
        );
        ensure!(
            args.trace > 0,
            "--caustics requires positive --trace samples"
        );
    }
    let options = ShotOptions::new(&args)?;
    ensure!(
        !args.keep_variants || save_glb,
        "--keep-variants requires GLB output"
    );
    ensure!(
        !args.bake_motion || save_glb || save_blend,
        "--bake-motion requires GLB or BLEND output"
    );
    if save_blend {
        args.cycles = true;
    }
    if args.cycles && args.trace == 0 {
        args.trace = 64;
    }
    ensure!(
        args.audio.is_empty()
            || (matches!(ext.to_ascii_lowercase().as_str(), "mp4" | "mov" | "wav") && !args.bench),
        "--audio requires MP4, MOV or WAV output"
    );
    ensure!(
        !(save_blend || save_glb) || (args.project.is_none() && args.title.is_none()),
        "projects and titles require rendered output"
    );
    ensure!(
        args.qa_report.is_none()
            || (!save_glb && !save_blend && args.qa_report.as_ref() != Some(&args.output)),
        "QA needs a separate report file and rendered output"
    );
    let document = args
        .project
        .as_deref()
        .map(|path| bloodshot::prepare(path, &args.overrides))
        .transpose()?;
    if let Some(doc) = &document {
        ensure!(
            doc.film.get("bin").is_none(),
            "project has no clips to render"
        );
        let explicit = |field: &str| {
            matches.value_source(field) == Some(clap::parser::ValueSource::CommandLine)
        };
        if let Some([width, height]) = doc.size {
            if !explicit("width") {
                args.width = width;
            }
            if !explicit("height") {
                args.height = height;
            }
        }
        if !explicit("shutter")
            && let Some((samples, _)) = doc.shutter
        {
            args.shutter = samples;
        }
    }
    let shutter_degrees = document
        .as_ref()
        .and_then(|d| d.shutter)
        .map_or(180, |s| s.1);
    let mut frame = Frame::new(args.width, args.height)?;
    let mut project = args
        .project
        .as_ref()
        .map(|path| {
            project::Edit::load(
                path,
                &args,
                frame.aspect(),
                matches.value_source("fps") == Some(clap::parser::ValueSource::CommandLine),
                document.context("missing project document")?.film,
            )
        })
        .transpose()?;
    if let Some(edit) = &mut project {
        args.edit_rate = Some(edit.rate);
        args.frames = (edit.end - args.at).min(args.limit.unwrap_or(u32::MAX));
        args.sound = std::mem::take(&mut edit.sound);
        args.sound_mix = edit.mix.take();
    }
    ensure!(
        args.sound.is_empty() || args.audio.is_empty(),
        "use project sound tracks or --audio"
    );
    if let Some(path) = args.mix.as_deref() {
        ensure!(
            args.sound_mix.is_none(),
            "specify project mix or --mix, not both"
        );
        ensure!(
            (!args.sound.is_empty() || !args.audio.is_empty())
                && (wav || ext.eq_ignore_ascii_case("mp4") || ext.eq_ignore_ascii_case("mov"))
                && !args.bench,
            "--mix requires supplied audio and WAV, MP4 or MOV output"
        );
        args.sound_mix = Some(sound::Mix::read(path, &args.output)?);
    }
    ensure!(
        args.sound_mix.is_none() || !args.sound.is_empty() || !args.audio.is_empty(),
        "mix requires sound tracks or --audio"
    );
    ensure!(
        args.composite.is_none() || !(save_blend || save_glb || wav),
        "a compositing graph requires rendered output"
    );
    let graph = args.composite.as_deref().map(composite::read).transpose()?;
    ensure!(
        args.lufs.is_none()
            || ((!args.sound.is_empty() || !args.audio.is_empty())
                && (wav || ext.eq_ignore_ascii_case("mp4") || ext.eq_ignore_ascii_case("mov"))
                && !args.bench),
        "--lufs requires a soundtrack and audio or video output"
    );
    if wav {
        ensure!(!args.bench && !args.hevc, "WAV only supports audio output");
        return audio::wave(&args);
    }
    let title = match (&args.title, &args.font) {
        (Some(text), Some(path)) => Some(ironshot::compositor::Title::new(
            &std::fs::read(path)?,
            text,
            args.width,
            args.height,
        )?),
        _ => None,
    };
    if let Some(p) = &args.pick {
        ensure!(
            p[0] < args.width && p[1] < args.height,
            "pick outside viewport"
        );
    }
    let rate = args.rate()?;
    let phase_at = |index, time| loop_phase(rate, args.frames, index, time);
    let shutter = Shutter::new(args.shutter, shutter_degrees, ShutterKernel::Box)?;
    let Shot {
        mut rig,
        mut scene,
        base,
        receiver,
        motion,
    } = setup(&args, frame.aspect(), None)?;
    let capture = Capture::new(&args, &scene)?;
    let materials = args
        .multilayer
        .then(|| ironshot::trace::passes::MaterialIds::from_scene(&scene));
    let pose = |scene: &mut Scene, phase: f64| -> Result<Camera> {
        if let Some(clip) = &motion {
            let seconds = clip_seconds(phase, clip.duration());
            clip.try_pose(scene, seconds)?;
            if let Some(index) = args.gltf_camera {
                let mut lens = clip.camera_at(index, seconds)?;
                lens.lens_radius = base.lens_radius;
                lens.focus_distance = base.focus_distance;
                return Ok(lens);
            }
            Ok(base)
        } else if args.gltf_camera.is_some() {
            Ok(base)
        } else if args.input.is_some() {
            Ok(base.orbit(TAU * phase as f32, 0.))
        } else {
            demo::animate(scene, phase as f32);
            Ok(base)
        }
    };
    if save_blend || save_glb {
        ensure!(
            !args.bench && !args.hevc && !args.shadow_catcher,
            "scene export does not support --bench, --hevc or --shadow-catcher"
        );
        if args.bake_motion {
            let orbit = args.input.is_some() && motion.is_none();
            ensure!(
                !orbit || args.frames >= 3,
                "a camera orbit needs at least three frames"
            );
            ensure!(
                args.frames >= 2
                    && (args.frames as usize).saturating_mul(scene.instances.len()) <= 8_000_000,
                "use at least two frames and at most eight million part poses"
            );
            let camera = pose(&mut scene, 0.)?;
            if orbit {
                let rig = rig.get_or_insert_with(|| VariantRig {
                    variants: Vec::new(),
                    cameras: Vec::new(),
                });
                rig.cameras.insert(
                    0,
                    import::GltfCamera {
                        camera,
                        aspect_ratio: Some(frame.aspect()),
                        name: Some("Ironshot orbit".into()),
                    },
                );
            }
            let mut clip = if let Some(rig) = &mut rig {
                rig.sample(motion.as_ref(), 0.)?;
                ironshot::export::TransformClip::new_with_cameras(&scene, &rig.cameras, args.fps)?
            } else {
                ironshot::export::TransformClip::new(&scene, args.fps)?
            };
            for i in 1..=args.frames {
                let t = f64::from(i) / f64::from(args.frames);
                if let Some(motion) = &motion {
                    motion.try_pose(&mut scene, clip_seconds(t, motion.duration()))?;
                } else if orbit {
                    // Write a duplicate of the first key to close the loop exactly.
                    if let Some(rig) = &mut rig {
                        rig.cameras[0].camera = camera.orbit(TAU * t.fract() as f32, 0.);
                    }
                } else {
                    // Keep the half-turn of the cage instead of jumping to
                    // the equivalent permutation of parts at the loop seam.
                    demo::animate(&mut scene, (t as f32).min(1f32.next_down()));
                }
                if let Some(rig) = &mut rig {
                    rig.sample(motion.as_ref(), t)?;
                    clip.push_with_cameras(&scene, &rig.cameras)?;
                } else {
                    clip.push(&scene)?;
                }
            }
            if save_blend {
                cycles_renderer(&args).save_animation(
                    &clip,
                    &camera,
                    [args.width, args.height],
                    &args.output,
                )?;
            } else {
                let variants = rig.as_ref().map_or(&[][..], |r| r.variants.as_slice());
                std::fs::write(&args.output, clip.glb_with_variants(variants)?)?;
            }
            return Ok(());
        }
        let index = u64::from(args.at);
        let phase = phase_at(index, rate.time(index));
        let camera = pose(&mut scene, phase)?;
        if save_blend {
            cycles_renderer(&args).save_blend(
                &scene,
                &camera,
                [args.width, args.height],
                &args.output,
            )?;
        } else {
            let bytes = if let Some(mut rig) = rig {
                rig.sample(motion.as_ref(), phase)?;
                ironshot::export::glb_with_variants(&scene, Some(&rig.cameras), &rig.variants)?
            } else {
                ironshot::export::glb(&scene)?
            };
            std::fs::write(&args.output, bytes)?;
        }
        return Ok(());
    }
    let lighting = project
        .as_ref()
        .map_or(&scene.lighting, |p| &p.lighting)
        .clone();
    let mut renderer = Backend::new(&args)?;
    let mut exposure = (args.shutter > 1 || args.scale > 1)
        .then(|| Exposure::new(&frame, args.scale))
        .transpose()?;
    let post = ironshot::post::PostProcess {
        bloom: args.bloom,
        grain: args.grain,
        vignette: args.vignette,
        lut: args
            .lut
            .as_ref()
            .map(|path| -> Result<_> {
                Ok(ironshot::post::Lut::parse(&std::fs::read_to_string(path)?)?)
            })
            .transpose()?,
    };
    ensure!(
        [args.bloom, args.grain, args.vignette]
            .into_iter()
            .all(|s| (0.0..=1.0).contains(&s)),
        "effect amounts must be between 0 and 1"
    );
    ensure!(
        (0.25..=4.).contains(&args.log_contrast),
        "log contrast must be in 0.25..4"
    );
    let grade = args.log_contrast != 1.
        || args.bloom > 0.
        || args.grain > 0.
        || args.vignette > 0.
        || post.lut.is_some();
    let mut denoiser = (args.temporal || (args.denoise && !args.cycles && project.is_none()))
        .then(|| filter::NativeFilter::new(&args))
        .transpose()?;
    let mut report = args
        .qa_report
        .as_deref()
        .map(inspect::Report::create)
        .transpose()?;
    let mut out = output::Output::new(&args)?;
    ensure!(
        !grade || (!args.exr_sequence && !matches!(out, output::Output::Exr(_))),
        "EXR stores scene-linear data, use PNG for display effects"
    );
    let count = if matches!(out, output::Output::Still(_) | output::Output::Exr(_)) {
        1
    } else {
        args.frames
    };
    if grade
        || graph.is_some()
        || title.is_some()
        || project.is_some()
        || args.denoise
        || args.temporal
        || args.shadow_catcher
        || args.exr_sequence
        || matches!(out, output::Output::Exr(_))
    {
        frame.enable_linear();
    }
    let mut clean = if let Some(id) = receiver {
        let mut stage = scene.clone();
        stage.instances.retain(|p| p.id == id);
        let mut plate = Frame::new(args.width * args.scale, args.height * args.scale)?;
        plate.enable_linear();
        Some((stage, plate, id))
    } else {
        None
    };

    let batch = checkpointed
        .then(|| batch::Batch::open(&args, &matches))
        .transpose()?;
    let mut rendered = 0u32;
    let mut elapsed = Duration::ZERO;
    for i in 0..count {
        let index = u64::from(args.at) + u64::from(i);
        if let Some(job) = &batch
            && (!job.assigned(i) || job.verified(index)?)
        {
            continue;
        }
        let start = Instant::now();
        let seed = if args.temporal { index as u32 } else { 0 };
        let mut lights = if exposure.is_some() {
            capture.accumulator([args.width, args.height])?
        } else {
            None
        };
        let mut draw = |(time, weight): (Duration, f32), target: &mut Frame| -> Result<()> {
            if let Some(edit) = &mut project {
                return edit.render(&mut renderer, time, index, target, seed);
            }
            let cam = pose(&mut scene, phase_at(index, time))?;
            if motion.is_some() {
                scene.validate()?;
            }
            let split = renderer.render(&scene, &cam, target, seed, &capture, options)?;
            if let Some((stage, plate, id)) = &mut clean {
                renderer.render(
                    stage,
                    &cam,
                    plate,
                    seed,
                    &Capture::Beauty,
                    ShotOptions {
                        transparent: false,
                        ..options
                    },
                )?;
                target.shadow_matte(*id, plate)?;
            }
            if let Some(sample) = split {
                if let Some(total) = &mut lights {
                    total.accumulate(&sample, target, weight)?;
                } else {
                    lights = Some(sample);
                }
            }
            Ok(())
        };
        if let Some(exposure) = &mut exposure {
            exposure.try_render(
                &mut frame,
                &lighting,
                shutter.samples(rate, index).map(|tap| (tap, tap.1)),
                &mut draw,
            )
        } else {
            draw((rate.time(index), 1.), &mut frame)
        }
        .with_context(|| format!("rendering frame {index}"))?;
        if let Some(denoiser) = &mut denoiser {
            let center = shutter
                .samples(rate, index)
                .nth(usize::from(args.shutter) / 2)
                .unwrap()
                .0;
            let cam = pose(&mut scene, phase_at(index, center))?;
            denoiser.apply(&mut frame, &scene, &cam, args.temporal)?;
        }
        if let Some(title) = &title {
            title.draw(&mut frame, &lighting, 1.)?;
        }
        if let Some(graph) = &graph {
            graph.apply(&mut frame, &lighting, rate.time(index))?;
        }
        if grade {
            post.apply_with_contrast(
                &mut frame,
                &lighting,
                if project.is_some() {
                    index as u32
                } else {
                    (index % u64::from(args.frames)) as u32
                },
                args.log_contrast,
            )?;
        }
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
        if let Some(qa) = &mut report {
            qa.push(&frame, index)?;
        }
        if let Some(materials) = &materials {
            use ironshot::trace::passes::View;
            let mut at = |index, time| -> Result<_> {
                let camera = pose(&mut scene, phase_at(index, time))?;
                Ok((scene.clone(), camera))
            };
            // The loop supplies both neighbors without reading earlier frames.
            let prev = index.checked_sub(1).unwrap_or(u64::from(args.frames - 1));
            let before = at(prev, rate.time(prev))?;
            let after = at(index + 1, rate.time(index + 1))?;
            let center = at(index, rate.time(index))?;
            let mut taps = Vec::new();
            if args.shutter > 1 {
                for (time, weight) in shutter.samples(rate, index) {
                    taps.push((at(index, time)?, weight));
                }
            }
            let views = taps
                .iter()
                .map(|((scene, camera), weight)| (View::new(scene, camera), *weight))
                .collect::<Vec<_>>();
            let passes = capture::surfaces(
                &renderer,
                [frame.width(), frame.height()],
                View::new(&center.0, &center.1),
                [
                    View::new(&before.0, &before.1),
                    View::new(&after.0, &after.1),
                ],
                &views,
                args.matte_samples.unwrap_or(8),
                materials,
            )?;
            out.layers(&frame, index, &passes, lights.as_ref())?;
        } else {
            out.write(&frame, index, rate)?;
        }
        if let Some(job) = &batch {
            job.record(index)?;
        }
        rendered += 1;
    }
    out.finish()?;
    if let Some(qa) = report {
        qa.finish()?;
    }
    if let Some(job) = batch {
        let assigned = job.len(count);
        eprintln!(
            "{} verified, {rendered} rendered, {assigned} assigned of {count}",
            assigned - rendered
        );
        if rendered == 0 {
            return Ok(());
        }
    }
    let count = rendered;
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

#[cfg(test)]
mod timing_tests {
    use super::*;

    #[test]
    fn loop_seam_preserves_the_exact_frame_and_subframe_offsets() {
        for rate in [
            FrameRate::new(24, 1).unwrap(),
            FrameRate::new(30_000, 1_001).unwrap(),
        ] {
            let shutter = Shutter::new(3, 360, ShutterKernel::Box).unwrap();
            for index in [100, 200, 4_000_000_000] {
                let phases: Vec<_> = shutter
                    .samples(rate, index)
                    .map(|(time, _)| loop_phase(rate, 100, index, time))
                    .collect();
                assert_eq!(phases[1], 0.);
                assert!((phases[0] - (1. - 1. / 300.)).abs() < 1e-8);
                assert!((phases[2] - 1. / 300.).abs() < 1e-8);
            }
        }
    }

    #[test]
    fn step_keys_at_24_fps_land_on_the_same_float_as_the_source() {
        let rate = FrameRate::new(24, 1).unwrap();
        for index in 0..288 {
            let phase = loop_phase(rate, 144, index, rate.time(index));
            let key = (index % 144) as f32 / 24.;
            assert_eq!(clip_seconds(phase, 6.), key);
        }
    }
}
