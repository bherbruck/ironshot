//! Native still filters share working memory across a shot or project.
use super::Args;
use anyhow::{Context, Result, bail, ensure};
use ironshot::{
    Camera, Frame, Scene,
    denoise::{Denoiser, Oidn, OidnDevice},
};
use std::path::PathBuf;

pub(super) enum NativeFilter {
    Guided(Box<Denoiser>),
    Neural(Box<Oidn>),
}

impl NativeFilter {
    pub(super) fn new(args: &Args) -> Result<Self> {
        if args.oidn {
            let path = runtime()?;
            let device = args.oidn_device.unwrap_or(OidnDevice::Cpu);
            let filter = Oidn::new(&path, device).with_context(|| {
                format!("initializing OIDN on {device:?} from {}", path.display())
            })?;
            Ok(Self::Neural(Box::new(filter)))
        } else {
            let mut filter = Denoiser::default();
            // With early termination, a sample cap can overstate actual
            // quality by orders of magnitude. Use the conservative mode.
            if !args.adaptive {
                filter.set_samples(args.trace);
            }
            Ok(Self::Guided(Box::new(filter)))
        }
    }

    pub(super) fn apply(
        &mut self,
        frame: &mut Frame,
        scene: &Scene,
        camera: &Camera,
        temporal: bool,
    ) -> Result<()> {
        match self {
            Self::Guided(d) if temporal => d.temporal(frame, scene, camera)?,
            Self::Guided(d) => d.spatial(frame, scene, camera)?,
            Self::Neural(d) => d
                .spatial(frame, scene, camera)
                .context("denoising with OIDN")?,
        }
        Ok(())
    }
}

// Only the host selects executable code. Never resolve a shared library
// from the scene, project directory, current directory or an asset bundle.
pub(super) fn runtime() -> Result<PathBuf> {
    if let Some(value) = std::env::var_os("IRONSHOT_OIDN") {
        let path = PathBuf::from(value);
        ensure!(
            path.is_absolute(),
            "IRONSHOT_OIDN must be an absolute library path"
        );
        return path
            .canonicalize()
            .with_context(|| format!("cannot locate IRONSHOT_OIDN library {}", path.display()));
    }
    if let Some(value) = std::env::var_os("IRONSHOT_BLENDER") {
        let blender = PathBuf::from(value);
        if blender.is_absolute()
            && blender.is_file()
            && let Some(root) = blender.parent()
        {
            let candidates: &[&str] = if cfg!(windows) {
                &[
                    "blender.shared/OpenImageDenoise.dll",
                    "OpenImageDenoise.dll",
                ]
            } else if cfg!(target_os = "macos") {
                &[
                    "../Resources/lib/libOpenImageDenoise.2.dylib",
                    "../Frameworks/libOpenImageDenoise.2.dylib",
                ]
            } else {
                &["lib/libOpenImageDenoise.so.2", "lib/libOpenImageDenoise.so"]
            };
            for name in candidates {
                let path = root.join(name);
                if path.is_file() {
                    return Ok(path.canonicalize()?);
                }
            }
        }
    }
    bail!(
        "OIDN requires the absolute path to a trusted Open Image Denoise 2 library in IRONSHOT_OIDN or a Blender installation in IRONSHOT_BLENDER"
    )
}
