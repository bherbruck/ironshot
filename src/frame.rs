use thiserror::Error;

/// Reusable, tightly packed, top-left-origin viewport buffers.
#[derive(Debug, Clone)]
pub struct Frame {
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) rgba: Vec<u8>,
    pub(crate) depth: Vec<f32>,
    pub(crate) faces: Vec<u32>,
    pub(crate) ids: Vec<u32>,
    pub(crate) linear: Vec<glam::Vec3>,
}

#[derive(Debug, Error, PartialEq, Eq)]
#[error("invalid viewport {width}×{height} (each side must be 1..=8192)")]
pub struct SizeError {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pick {
    pub id: u32,
    /// CAD face label, or the zero-based triangle index if no labels were supplied.
    pub face: u32,
    pub depth: f32,
    pub rgba: [u8; 4],
}

impl Frame {
    pub fn new(width: u32, height: u32) -> Result<Self, SizeError> {
        if !(1..=8192).contains(&width) || !(1..=8192).contains(&height) {
            return Err(SizeError { width, height });
        }
        let (width, height) = (width as usize, height as usize);
        let count = width * height;
        Ok(Self {
            width,
            height,
            rgba: vec![0; count * 4],
            depth: vec![f32::INFINITY; count],
            faces: vec![0; count],
            ids: vec![0; count],
            linear: Vec::new(),
        })
    }
    pub fn width(&self) -> u32 {
        self.width as u32
    }
    pub fn height(&self) -> u32 {
        self.height as u32
    }
    pub fn aspect(&self) -> f32 {
        self.width as f32 / self.height as f32
    }
    /// Interleaved sRGB bytes in RGBA order. Row pitch is width * 4.
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }
    /// Projected NDC depth in `0..=1` or positive infinity for the background.
    pub fn depth(&self) -> &[f32] {
        &self.depth
    }
    /// Application picking keys in row-major order. Background is zero.
    pub fn ids(&self) -> &[u32] {
        &self.ids
    }
    /// Face labels are meaningful only on pixels with a nonzero instance ID.
    pub fn faces(&self) -> &[u32] {
        &self.faces
    }
    /// Reconstruct a point in renderer world coordinates using the original camera.
    pub fn world_at(&self, camera: &crate::Camera, x: u32, y: u32) -> Option<glam::Vec3> {
        let depth = self.pick(x, y)?.depth;
        let uv = glam::Vec2::new(
            (x as f32 + 0.5) / self.width as f32,
            (y as f32 + 0.5) / self.height as f32,
        );
        camera.unproject(uv, depth, self.aspect())
    }
    pub fn pick(&self, x: u32, y: u32) -> Option<Pick> {
        if x >= self.width() || y >= self.height() {
            return None;
        }
        let i = y as usize * self.width + x as usize;
        let id = self.ids[i];
        (id != 0).then(|| Pick {
            id,
            face: self.faces[i],
            depth: self.depth[i],
            rgba: self.rgba[4 * i..4 * i + 4].try_into().unwrap(),
        })
    }
    /// Highlight a visible part using its inner silhouette. Preserves depth and picking.
    pub fn outline(&mut self, id: u32, color: [u8; 4]) {
        if id == 0 {
            return;
        }
        let w = self.width;
        for (i, &part) in self.ids.iter().enumerate() {
            if part != id {
                continue;
            }
            if i < w
                || i + w >= self.ids.len()
                || i % w == 0
                || i % w == w - 1
                || [i - 1, i + 1, i - w, i + w]
                    .iter()
                    .any(|&n| self.ids[n] != id)
            {
                self.rgba[4 * i..4 * i + 4].copy_from_slice(&color);
            }
        }
    }
}

impl Frame {
    /// Enable an additional pre-grade linear RGB buffer on subsequent renders.
    pub fn enable_linear(&mut self) {
        self.linear.resize(self.ids.len(), glam::Vec3::ZERO)
    }
    pub fn linear(&self) -> Option<&[glam::Vec3]> {
        if self.linear.is_empty() {
            None
        } else {
            Some(&self.linear)
        }
    }
}
