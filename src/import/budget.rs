//! Aggregate allocation limits. The source buffer budget alone is insufficient:
//! many nodes, samplers or targets can reference the same accessor.
use super::ImportError::{self, Invalid};

const WEB: bool = cfg!(target_arch = "wasm32");
pub(super) const SOURCE_LIMIT: usize = if WEB { 128 << 20 } else { 512 << 20 };
const EXCEEDED: ImportError = Invalid("glTF exceeds geometry or decoded animation budget");

pub(super) struct Budget {
    remaining: usize,
    parts: usize,
    vertices: usize,
    indices: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            remaining: if WEB { 384 << 20 } else { 512 << 20 },
            parts: if WEB { 65_536 } else { 262_144 },
            // Draw work counts placements, including instances. Decoded bytes
            // are charged separately on cache misses in scene::assemble.
            vertices: 32_000_000,
            indices: 48_000_000,
        }
    }
}

impl Budget {
    pub fn bytes(&mut self, count: usize, width: usize) -> Result<(), ImportError> {
        let bytes = count.checked_mul(width).ok_or(EXCEEDED)?;
        self.remaining = self.remaining.checked_sub(bytes).ok_or(EXCEEDED)?;
        Ok(())
    }

    pub fn instance(&mut self, vertices: usize, indices: usize) -> Result<(), ImportError> {
        self.parts = self.parts.checked_sub(1).ok_or(EXCEEDED)?;
        self.vertices = self.vertices.checked_sub(vertices).ok_or(EXCEEDED)?;
        self.indices = self.indices.checked_sub(indices).ok_or(EXCEEDED)?;
        self.bytes(1, 512)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overlapping_accessors_cannot_amplify_decoded_storage_without_limit() {
        let mut budget = Budget::default();
        assert!(budget.bytes(usize::MAX, 2).is_err());
        for _ in 0..8 {
            budget.bytes(1 << 20, 16).unwrap();
        }
        assert!(budget.bytes(32 << 20, 16).is_err());
        assert!(budget.instance(3, usize::MAX).is_err());
    }
}
