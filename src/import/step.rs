//! Native STEP interchange through an isolated Open CASCADE process.
//!
//! Install the Python package `cadquery-ocp` in a dedicated environment,
//! then set `IRONSHOT_PYTHON` to its interpreter. No Python runtime or
//! Open CASCADE library is linked into the renderer.
//!
//! ```no_run
//! use ironshot::import::step::StepOptions;
//! let assembly = StepOptions::default().load("motor.step")?;
//! for part in &assembly.parts {
//!     println!("{} {}",part.id,part.path.join(" / "));
//! }
//! # Ok::<(),Box<dyn std::error::Error>>(())
//! ```
mod wire;

use crate::{
    Scene,
    cad::{CadSpace, UpAxis},
};
use glam::{DMat4, DVec3};
use std::{
    fs::File,
    io::{self, BufReader, Read, Seek},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use thiserror::Error;

const MAX_INPUT: u64 = 128 << 20;
const MAX_OUTPUT: u64 = 512 << 20;

#[derive(Debug, Error)]
pub enum StepError {
    #[error("invalid STEP input: {0}")]
    Invalid(&'static str),
    #[error("cannot read STEP file or tessellator stream: {0}")]
    Io(#[from] io::Error),
    #[error(
        "cannot run {0:?} for STEP import, set IRONSHOT_PYTHON to a Python interpreter with cadquery-ocp: {1}"
    )]
    Interpreter(PathBuf, #[source] io::Error),
    #[error("STEP import failed: {0}")]
    Worker(String),
    #[error("STEP tessellation exceeded its time limit")]
    Timeout,
    #[error(transparent)]
    Mesh(#[from] crate::MeshError),
    #[error(transparent)]
    Scene(#[from] crate::SceneError),
}

#[derive(Clone, Debug)]
pub struct StepOptions {
    /// Absolute chordal deflection requested from OCCT, in millimetres.
    pub linear_deflection_mm: f64,
    /// Angular deflection requested from OCCT, in radians.
    pub angular_deflection_rad: f64,
    /// Assembly origin in source millimetres and the source up axis.
    pub space: CadSpace,
    /// Python interpreter with cadquery-ocp installed.
    pub python: PathBuf,
    /// Overall deadline for the isolated worker.
    pub timeout: Duration,
}

impl Default for StepOptions {
    fn default() -> Self {
        Self {
            linear_deflection_mm: 0.1,
            angular_deflection_rad: 0.35,
            space: CadSpace {
                origin: DVec3::ZERO,
                up: UpAxis::Z,
            },
            python: std::env::var_os("IRONSHOT_PYTHON")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    if cfg!(windows) {
                        "python".into()
                    } else {
                        "python3".into()
                    }
                }),
            timeout: Duration::from_secs(120),
        }
    }
}

/// One pickable surface group. A multicolored occurrence can have several
/// groups sharing the same path and CAD placement.
#[derive(Clone, Debug)]
pub struct StepPart {
    pub id: u32,
    /// Zero-based index of the shared mesh definition in this import.
    pub definition: u32,
    /// UTF-8 name of the leaf product.
    pub name: String,
    /// Root assembly through leaf occurrence, inclusive.
    pub path: Vec<String>,
    /// Original world placement before rebasing and up-axis conversion.
    pub placement: DMat4,
    /// Product origin in mesh coordinates, in the configured render basis.
    /// Use a nearby pivot if the CAD definition is far from its own origin.
    pub product_origin: DVec3,
    /// Optional authored linear RGBA. Unstyled groups use the default material.
    pub color: Option<[f32; 4]>,
}

#[derive(Clone, Debug)]
pub struct StepModel {
    pub scene: Scene,
    /// Same order as the returned scene's instances. Use IDs after edits.
    pub parts: Vec<StepPart>,
}

/// Load a single-file ISO 10303-21 model in millimetres, converting Z-up to Y-up.
pub fn load(path: impl AsRef<Path>) -> Result<Scene, StepError> {
    Ok(StepOptions::default().load(path)?.scene)
}

impl StepOptions {
    /// Tessellate all visible occurrences, keeping color and product metadata.
    /// Only use trusted STEP files and a trusted Python environment.
    pub fn load(&self, path: impl AsRef<Path>) -> Result<StepModel, StepError> {
        if !(1e-6..=1e6).contains(&self.linear_deflection_mm)
            || !(1e-4..=std::f64::consts::PI).contains(&self.angular_deflection_rad)
            || !self.space.origin.is_finite()
            || self.timeout.is_zero()
            || self.python.as_os_str().is_empty()
        {
            return Err(StepError::Invalid("invalid tessellation settings"));
        }
        let mut file = File::open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.len() > MAX_INPUT {
            return Err(StepError::Invalid(
                "expected a regular file of at most 128 MiB",
            ));
        }
        let mut header = [0; 256];
        let n = file.read(&mut header)?;
        let header = header[..n]
            .strip_prefix(&[0xef, 0xbb, 0xbf])
            .unwrap_or(&header[..n]);
        if !header.trim_ascii_start().starts_with(b"ISO-10303-21;") {
            return Err(StepError::Invalid("missing ISO-10303-21 header"));
        }
        file.rewind()?;
        self.tessellate(file)
    }

    fn tessellate(&self, file: File) -> Result<StepModel, StepError> {
        let start = Instant::now();
        let mut child = Command::new(&self.python)
            .args([
                "-I",
                "-B",
                "-X",
                "utf8",
                "-c",
                include_str!("step/worker.py"),
            ])
            .arg(self.linear_deflection_mm.to_string())
            .arg(self.angular_deflection_rad.to_string())
            .stdin(Stdio::from(file))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| StepError::Interpreter(self.python.clone(), e))?;
        let output = child.stdout.take().unwrap();
        let mut errors = child.stderr.take().unwrap();
        thread::scope(|scope| {
            // Decode incrementally and drain diagnostics concurrently. A pipe
            // filling up must never stop the parent enforcing the deadline.
            let decoder =
                scope.spawn(|| wire::decode(BufReader::new(output.take(MAX_OUTPUT)), self.space));
            let diagnostics = scope.spawn(|| {
                let mut bytes = Vec::new();
                let _ = errors.by_ref().take(8192).read_to_end(&mut bytes);
                let _ = io::copy(&mut errors, &mut io::sink());
                String::from_utf8_lossy(&bytes).trim().to_owned()
            });
            let status = loop {
                match child.try_wait() {
                    Ok(Some(status)) => break status,
                    Ok(None) if start.elapsed() < self.timeout => {
                        thread::sleep(Duration::from_millis(10))
                    }
                    result => {
                        let _ = child.kill();
                        let _ = child.wait();
                        result?;
                        return Err(StepError::Timeout);
                    }
                }
            };
            let decoded = decoder
                .join()
                .map_err(|_| StepError::Worker("stream decoder failed".into()))?;
            let message = diagnostics.join().unwrap_or_default();
            if !status.success() {
                if matches!(
                    decoded,
                    Err(StepError::Invalid(_) | StepError::Mesh(_) | StepError::Scene(_))
                ) {
                    return decoded;
                }
                return Err(StepError::Worker(if message.is_empty() {
                    format!("Open CASCADE worker exited with {status}")
                } else {
                    message
                }));
            }
            decoded
        })
    }
}
