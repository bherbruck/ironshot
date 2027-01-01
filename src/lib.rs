//! A Rust port of Bloodshot's deterministic 3D preview and animation workflow.
//!
//! Build immutable [Mesh] assets once, place them with [Scene::push], and
//! update [Instance::transform] from an absolute time for each frame.
//!
//! ```
//! use bloodshot::{Camera, Frame, Instance, Material, Rasterizer, Scene, geometry};
//! use bloodshot::glam::Vec3;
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
pub mod animation;
pub mod cad;
pub mod camera;
pub mod demo;
mod exposure;
mod frame;
pub mod geometry;
#[cfg(feature = "gpu")]
pub mod gpu;
#[cfg(feature = "import")]
pub mod import;
pub mod raster;
mod renderer;
mod scene;
pub mod shading;
pub mod trace;

pub use camera::{Camera, Projection};
pub use exposure::Exposure;
pub use frame::{Frame, Pick, SizeError};
pub use glam;
pub use raster::Rasterizer;
pub use renderer::{FramePlanes, RenderError, Renderer};
pub use scene::{Instance, Mesh, MeshError, Scene, SceneError, Transform};
pub use shading::{DirectionalLight, Lighting, Material, Studio, ToneMap};
pub use trace::PathTracer;

#[cfg(all(feature = "browser", any(target_arch = "wasm32", test)))]
mod browser;
