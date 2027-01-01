//! A Rust port of Bloodshot's deterministic 3D preview and animation workflow.
//!
//! Build immutable [Mesh] assets once, place them with [Scene::push], and
//! update [Instance::transform] from an absolute time for each frame.
//!
//! ```
//! use ironshot::{Camera, Frame, Instance, Material, Rasterizer, Scene, geometry};
//! use ironshot::glam::Vec3;
//!
//! let mut scene = Scene::default();
//! let mesh = geometry::cuboid(Vec3::ONE)?;
//! let id = scene.push(Instance::new(mesh, Material::default()));
//! scene.validate()?;
//! let mut frame = Frame::new(161, 101)?;
//! let (lo, hi) = scene.bounds().unwrap();
//! let camera = Camera::fit(lo, hi, frame.aspect());
//! Rasterizer::default().render(&scene, &camera, &mut frame);
//! assert_eq!(frame.pick(80, 50).unwrap().id, id);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
// Default to platform intrinsics. Film workers may trade throughput for
// reproducibility by agreeing on one implementation of each operation.
#[cfg(not(feature = "portable-math"))]
use std::primitive::f32 as math;
#[cfg(feature = "portable-math")]
mod math {
    pub(super) use libm::{
        acosf as acos, asinf as asin, atan2f as atan2, atanf as atan, cosf as cos, hypotf as hypot,
        log2f as log2, powf, sincosf as sin_cos, sinf as sin, tanf as tan,
    };
}

pub mod animation;
pub mod cad;
pub mod camera;
pub mod clearance;
#[cfg(feature = "graphics")]
pub mod compositor;
#[cfg(all(feature = "cycles", not(target_arch = "wasm32")))]
pub mod cycles;
pub mod demo;
pub mod denoise;
pub mod edit;
#[cfg(feature = "import")]
pub mod events;
mod exposure;
mod film;
pub use film::FilmError;
pub mod celadon;
#[cfg(feature = "import")]
pub mod export;
pub mod fluid;
pub mod fracture;
mod frame;
pub mod geometry;
#[cfg(feature = "gpu")]
pub mod gpu;
pub mod hair;
#[cfg(feature = "import")]
pub mod import;
pub mod master;
pub mod nature;
pub mod nodes;
pub mod planetary;
pub mod post;
pub mod product;
#[cfg(feature = "cli")]
pub mod qa;
pub mod raster;
mod renderer;
pub mod rigid;
mod scene;
#[cfg(feature = "import")]
pub mod shader;
pub mod shading;
pub mod simulation;
pub mod smoke;
pub mod texture;
pub mod trace;
pub mod tracking;
pub mod water;

pub use camera::{Camera, Projection};
pub use exposure::Exposure;
pub use frame::{Frame, Pick, SizeError};
pub use glam;
pub use raster::Rasterizer;
pub use renderer::{FramePlanes, RenderError, Renderer};
pub use scene::{Instance, Mesh, MeshError, Scene, SceneError, Transform};
pub use shading::{AlphaMode, DirectionalLight, Lighting, Material, Studio, ToneMap};
pub use trace::PathTracer;

#[cfg(all(feature = "browser", any(target_arch = "wasm32", test)))]
mod browser;

// The CLI and WASM binding use the same plate renderer.
#[cfg(all(feature = "browser", target_arch = "wasm32"))]
extern crate self as ironshot;
#[cfg(all(feature = "browser", target_arch = "wasm32"))]
mod plate;
