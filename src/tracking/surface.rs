//! Tracking and compositing on locally deforming material.
mod fit;
mod mesh;
mod patch;

use super::features::{Feature, Gray, mutual_matches};
use crate::Frame;
use glam::{Vec2, vec2};
pub use mesh::SurfaceMesh;
use patch::Patch;
use rayon::prelude::*;
use thiserror::Error;

#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum SurfaceError {
    #[error("invalid surface rectangle or grid resolution")]
    InvalidRegion,
    #[error("invalid grid, inverted triangle or overlapping boundary")]
    InvalidMesh,
    #[error("insufficient distributed texture in the reference")]
    NoTexture,
    #[error("plate dimensions differ from the reference")]
    SizeMismatch,
    #[error("expected one visibility byte per plate pixel")]
    InvalidMask,
    #[error("surface lost; reference and last verified mesh retained")]
    Lost,
    #[error("expected opacity in 0..=1 and one visibility byte per plate pixel")]
    InvalidComposite,
}

/// Observation of one fixed reference patch, retained even while hidden.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceMatch {
    /// Stable index in this tracker's original set of patches.
    pub id: usize,
    pub reference: Vec2,
    /// Only verified matches are reported, never predictions.
    pub observed: Option<Vec2>,
    /// Normalized patch correlation, or zero when absent.
    pub correlation: f32,
    /// On reappearance, number of preceding frames with no observation.
    pub recovered_after: u32,
}

/// A verified surface for a single frame.
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceTrack {
    pub mesh: SurfaceMesh,
    /// Per-vertex support in 0..=1. Zero means motion was inferred locally.
    pub confidence: Vec<f32>,
    pub matches: Vec<SurfaceMatch>,
    pub inliers: usize,
    /// RMS distance between accepted observations and the mesh, in pixels.
    pub rms: f32,
    /// Number of preceding frames on which the entire surface was lost.
    pub recovered_after: u32,
}

/// Track a rectangular piece of flexible material through unmodified frames.
/// Templates stay fixed at the reference frame; no hidden region is reseeded
/// from a passing foreground object. Call [Self::track] again after a loss.
pub struct SurfaceTracker {
    size: [usize; 2],
    lo: Vec2,
    extent: Vec2,
    reference: SurfaceMesh,
    features: Vec<Feature>,
    patches: Vec<Patch>,
    last: SurfaceMesh,
    velocity: Vec<Vec2>,
    missed: u32,
    absent: Vec<u32>,
}

impl SurfaceTracker {
    /// Select an axis-aligned rectangle in top-left pixel coordinates.
    /// Use e.g. a `[5, 5]` vertex grid for a gently bending label. Each cell
    /// must cover at least 12 pixels along each axis.
    pub fn new(
        reference: &Frame,
        lo: Vec2,
        hi: Vec2,
        grid: [usize; 2],
    ) -> Result<Self, SurfaceError> {
        let [w, h] = grid;
        let extent = hi - lo;
        if !grid.iter().all(|v| (2..=9).contains(v))
            || !lo.is_finite()
            || !hi.is_finite()
            || lo.min_element() < 0.
            || hi.x > reference.width as f32
            || hi.y > reference.height as f32
            || extent.x < 12. * (w - 1) as f32
            || extent.y < 12. * (h - 1) as f32
        {
            return Err(SurfaceError::InvalidRegion);
        }
        let vertices = (0..w * h)
            .map(|i| {
                lo + extent
                    * vec2(
                        (i % w) as f32 / (w - 1) as f32,
                        (i / w) as f32 / (h - 1) as f32,
                    )
            })
            .collect();
        let mesh = SurfaceMesh::new(grid, vertices)?;
        let image = Gray::new(reference);
        let bounds = [lo, vec2(hi.x, lo.y), hi, vec2(lo.x, hi.y)];
        let mut features = image.corners(bounds, 768);
        // Limit the share of features taken by a single high-contrast motif.
        let mut occupied = [0u8; 64];
        features.retain(|f| {
            let tile = ((f.center - lo) / extent * 8.).as_uvec2();
            let count = &mut occupied[(tile.x + 8 * tile.y) as usize];
            if *count >= 5 {
                return false;
            }
            *count += 1;
            true
        });
        let mut min = hi;
        let mut max = lo;
        for f in &features {
            min = min.min(f.center);
            max = max.max(f.center);
        }
        if features.len() < 12
            || occupied.iter().filter(|&&n| n > 0).count() < 8
            || ((max - min) / extent).min_element() < 0.43
        {
            return Err(SurfaceError::NoTexture);
        }
        let patches = features
            .iter()
            .map(|f| Patch::new(f, grid, lo, extent))
            .collect();
        Ok(Self {
            size: [image.width, image.height],
            lo,
            extent,
            reference: mesh.clone(),
            last: mesh,
            velocity: vec![Vec2::ZERO; w * h],
            missed: 0,
            absent: vec![0; features.len()],
            features,
            patches,
        })
    }

    /// Start again from the original plate, retaining its patch identities.
    pub fn reset(&mut self) {
        self.last.clone_from(&self.reference);
        self.velocity.fill(Vec2::ZERO);
        self.absent.fill(0);
        self.missed = 0;
    }
    pub fn last_mesh(&self) -> &SurfaceMesh {
        &self.last
    }
    pub fn missed_frames(&self) -> u32 {
        self.missed
    }

    /// Advance one frame. A lost frame increments the gap counters without
    /// overwriting the last good geometry. A size mismatch makes no change.
    pub fn track(&mut self, frame: &Frame) -> Result<SurfaceTrack, SurfaceError> {
        self.advance(frame, None)
    }

    /// Exclude patch centers under known foreground objects, including
    /// repeated patterns or a second copy of the same product. Values below
    /// 128 in the full-size plate matte exclude a candidate from matching.
    pub fn track_masked(
        &mut self,
        frame: &Frame,
        visibility: &[u8],
    ) -> Result<SurfaceTrack, SurfaceError> {
        if visibility.len() != frame.width * frame.height {
            return Err(SurfaceError::InvalidMask);
        }
        self.advance(frame, Some(visibility))
    }

    fn advance(
        &mut self,
        frame: &Frame,
        visibility: Option<&[u8]>,
    ) -> Result<SurfaceTrack, SurfaceError> {
        if [frame.width, frame.height] != self.size {
            return Err(SurfaceError::SizeMismatch);
        }
        let image = Gray::new(frame);
        let dt = self.missed.min(3) as f32 + 1.;
        let predicted: Vec<_> = self
            .last
            .vertices
            .iter()
            .zip(&self.velocity)
            .map(|(&p, &v)| p + dt * v)
            .collect();
        let radius = if self.missed == 0 { 12 } else { 18 };
        let result = self
            .search(&image, &predicted, radius, visibility)
            .or_else(|| {
                let seed = self.relocate(&image, visibility)?;
                self.search(&image, &seed, 16, visibility)
            });
        let Some(track) = result else {
            self.missed = self.missed.saturating_add(1);
            for age in &mut self.absent {
                *age = age.saturating_add(1);
            }
            return Err(SurfaceError::Lost);
        };
        for m in &track.matches {
            let age = &mut self.absent[m.id];
            *age = if m.observed.is_some() {
                0
            } else {
                age.saturating_add(1)
            };
        }
        for (i, v) in self.velocity.iter_mut().enumerate() {
            let delta = track.mesh.vertices[i] - self.last.vertices[i];
            let speed = delta / (self.missed as f32 + 1.);
            *v = v.lerp(speed, 0.8).clamp_length_max(12.) * (0.45 + 0.55 * track.confidence[i]);
        }
        self.missed = 0;
        self.last.clone_from(&track.mesh);
        Ok(track)
    }

    fn search(
        &self,
        image: &Gray,
        seed: &[Vec2],
        radius: i32,
        visibility: Option<&[u8]>,
    ) -> Option<SurfaceTrack> {
        let pass = |prediction: &[Vec2], r| {
            let hits: Vec<_> = self
                .patches
                .par_iter()
                .zip(&self.features)
                .map(|(p, f)| p.search(f, image, prediction, r, visibility))
                .collect();
            self.fit(prediction, &hits)
        };
        let first = pass(seed, radius)?;
        // Repeat after bending the patches into the observed shape.
        if let Some(refined) = pass(&first.mesh.vertices, 3)
            && refined.inliers * 10 >= first.inliers * 9
            && refined.rms <= first.rms + 0.15
        {
            return Some(refined);
        }
        Some(first)
    }

    // A frame-wide descriptor search supplies a new translation seed only.
    // Local patch and mesh verification are still required before acceptance.
    fn relocate(&self, image: &Gray, visibility: Option<&[u8]>) -> Option<Vec<Vec2>> {
        let size = vec2(image.width as f32, image.height as f32);
        let mut target = image.corners([Vec2::ZERO, vec2(size.x, 0.), size, vec2(0., size.y)], 768);
        if let Some(mask) = visibility {
            target
                .retain(|f| mask[(f.center.y as usize) * image.width + f.center.x as usize] >= 128);
        }
        let offsets: Vec<_> = mutual_matches(&self.features, &target)
            .into_iter()
            .map(|(i, j)| target[j].center - self.patches[i].center.at(&self.last.vertices))
            .collect();
        let count = |p: Vec2| {
            offsets
                .iter()
                .filter(|q| p.distance_squared(**q) < 144.)
                .count()
        };
        let mode = *offsets.iter().max_by_key(|&&p| count(p))?;
        let group: Vec<_> = offsets
            .into_iter()
            .filter(|p| mode.distance_squared(*p) < 144.)
            .collect();
        if group.len() < 5 {
            return None;
        }
        let shift = fit::median(&group);
        Some(self.last.vertices.iter().map(|&p| p + shift).collect())
    }
}
