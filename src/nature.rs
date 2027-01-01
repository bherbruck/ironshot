//! Seeded, seekable plants and electrical discharges. Coordinates are
//! right-handed, Y up. All meshes use normal Ironshot materials and can be
//! instanced, picked, exported or used for ray tracing.
//!
//! ```
//! use ironshot::{Scene, nature::{TreeSpec, TreeSpecies, TreeWind}};
//! use std::time::Duration;
//!
//! let tree = TreeSpec::new(TreeSpecies::Maple, 6., 41).grow()?;
//! let mut scene = Scene::default();
//! let pose = tree.pose(Duration::from_millis(200), TreeWind::default())?;
//! for part in pose.instances(tree.palette()) {
//!     scene.push(part);
//! }
//! scene.validate()?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod discharge;
mod foliage;
mod growth;
#[cfg(test)]
mod tests;
mod tree;

pub use discharge::{ArcChannel, ArcEnvelope, ArcFlash, Discharge};
pub use tree::{Tree, TreeNode, TreePalette, TreePose, TreeSpec, TreeSpecies, TreeWind};

use crate::{
    Mesh,
    geometry::{self, GeometryError, StrandOptions, StrandPoint, StrandProfile},
};
use glam::Vec3;
use std::f32::consts::TAU;

struct Random(u64);

impl Random {
    // SplitMix64. Keeping only the high 24 bits gives an exact [0,1) float.
    fn unit(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((x ^ (x >> 31)) >> 40) as f32 / 16777216.
    }
    fn range(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.unit()
    }
    fn sphere(&mut self) -> Vec3 {
        let y = self.range(-1., 1.);
        let r = (1. - y * y).sqrt();
        let (s, c) = (TAU * self.unit()).sin_cos();
        Vec3::new(c * r, y, s * r)
    }
}

fn tubes(paths: &[Vec<StrandPoint>], sides: u32, steps: u32) -> Result<Mesh, GeometryError> {
    let views: Vec<_> = paths.iter().map(Vec::as_slice).collect();
    geometry::strands(
        &views,
        StrandOptions {
            profile: StrandProfile::Tube { sides },
            steps,
            wide: Vec3::X,
        },
    )
}
