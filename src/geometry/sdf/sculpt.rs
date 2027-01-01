//! Ordered, non-destructive brush strokes on analytic distance fields.
use super::{GeometryError, Invalid, Sdf, Vec3, finite, positive, smooth_min};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrushMode {
    Add,
    Carve,
}

/// A spherical brush swept continuously through each stroke's points.
#[derive(Debug, Clone, Copy)]
pub struct Brush {
    pub mode: BrushMode,
    pub radius: f32,
    /// Width of the cubic smooth CSG blend. Zero makes a hard edge.
    pub blend: f32,
}

#[derive(Clone)]
struct Segment {
    start: Vec3,
    delta: Vec3,
    inv_length2: f32,
}

#[derive(Clone)]
struct Stroke {
    brush: Brush,
    lo: Vec3,
    hi: Vec3,
    segments: Arc<[Segment]>,
}

impl Stroke {
    fn new(brush: Brush, points: &[Vec3]) -> Result<Self, GeometryError> {
        positive(&[brush.radius])?;
        finite(points)?;
        if !brush.blend.is_finite() || brush.blend < 0. {
            return Err(Invalid("brush blend must be nonnegative and finite"));
        }
        let &first = points
            .first()
            .ok_or(Invalid("a stroke needs at least one point"))?;
        let (mut lo, mut hi) = (first, first);
        let mut segments = Vec::new();
        for pair in points.windows(2) {
            let start = pair[0];
            let delta = pair[1] - start;
            lo = lo.min(pair[1]);
            hi = hi.max(pair[1]);
            if delta != Vec3::ZERO {
                let inv_length2 = delta.length_squared().recip();
                positive(&[inv_length2])?;
                segments.push(Segment {
                    start,
                    delta,
                    inv_length2,
                });
            }
        }
        Ok(Self {
            brush,
            lo,
            hi,
            segments: segments.into(),
        })
    }

    fn apply(&self, p: Vec3, d: f32) -> f32 {
        let Brush {
            mode,
            radius,
            blend,
        } = self.brush;
        let sign = match mode {
            BrushMode::Add => 1.,
            BrushMode::Carve => -1.,
        };
        let original = sign * d;
        // A lower bound on the distance to the whole swept path. Skip
        // its segments whenever the CSG result cannot change, blend included.
        let limit = original + radius + blend;
        if limit <= 0. || p.distance_squared(p.clamp(self.lo, self.hi)) > limit * limit {
            return d;
        }
        let mut nearest = if self.segments.is_empty() {
            p.distance_squared(self.lo)
        } else {
            f32::INFINITY
        };
        for segment in self.segments.iter() {
            let v = p - segment.start;
            let t = (v.dot(segment.delta) * segment.inv_length2).clamp(0., 1.);
            nearest = nearest.min((v - segment.delta * t).length_squared());
        }
        let brush = nearest.sqrt() - radius;
        let result = if blend == 0. {
            original.min(brush)
        } else {
            smooth_min(original, brush, blend)
        };
        sign * result
    }
}

/// Editable CSG history. A fixed-radius polyline is one undoable operation.
/// Strokes store analytic paths, so resolution can change between previews
/// and final output. Snapshots share the paths and keep their previous state.
#[derive(Clone)]
pub struct Sculpt {
    base: Sdf,
    strokes: Vec<Stroke>,
    cursor: usize,
}

impl Sculpt {
    pub fn new(base: Sdf) -> Self {
        Self {
            base,
            strokes: Vec::new(),
            cursor: 0,
        }
    }

    /// Add a continuous stroke or a single dab. A valid new stroke discards
    /// any redo history. Invalid input leaves the entire history intact.
    pub fn stroke(&mut self, brush: Brush, points: &[Vec3]) -> Result<(), GeometryError> {
        let stroke = Stroke::new(brush, points)?;
        self.strokes.truncate(self.cursor);
        self.strokes.push(stroke);
        self.cursor += 1;
        Ok(())
    }

    pub fn undo(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        self.cursor -= 1;
        true
    }

    pub fn redo(&mut self) -> bool {
        if self.cursor == self.strokes.len() {
            return false;
        }
        self.cursor += 1;
        true
    }

    pub fn stroke_count(&self) -> usize {
        self.cursor
    }

    /// Freeze the active edits for meshing or further field operations.
    pub fn snapshot(&self) -> Sdf {
        let base = self.base.clone();
        let strokes = self.strokes[..self.cursor].to_vec();
        Sdf::new(move |p| strokes.iter().fold(base.distance(p), |d, s| s.apply(p, d)))
    }
}
