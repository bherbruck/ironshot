//! Chained particle-cell hash following Bloodshot's surface_kernel.blood.
//! Every bucket hit checks the full cell key. Pair order is deterministic.

use super::{FluidError, Particle};
use glam::IVec3;

#[derive(Default)]
pub(super) struct Neighbors {
    heads: Vec<usize>,
    next: Vec<usize>,
    keys: Vec<IVec3>,
    pub(super) pairs: Vec<[usize; 2]>,
}

fn bucket(cell: IVec3, mask: usize) -> usize {
    let hash = (cell.x as u32).wrapping_mul(0x9e37_79b9)
        ^ (cell.y as u32).wrapping_mul(0x85eb_ca6b)
        ^ (cell.z as u32).wrapping_mul(0xc2b2_ae35);
    (hash ^ (hash >> 16)) as usize & mask
}

impl Neighbors {
    pub(super) fn build(&mut self, particles: &[Particle], radius: f32) -> Result<(), FluidError> {
        let n = particles.len();
        let capacity = (n * 2).next_power_of_two().max(64);
        let mask = capacity - 1;
        self.heads.resize(capacity, n);
        self.heads.fill(n);
        self.next.clear();
        self.keys.clear();
        self.pairs.clear();
        for (i, particle) in particles.iter().enumerate() {
            let key = (particle.position / radius).floor().as_ivec3();
            for z in -1..=1 {
                for y in -1..=1 {
                    for x in -1..=1 {
                        let query = key.wrapping_add(IVec3::new(x, y, z));
                        let mut j = self.heads[bucket(query, mask)];
                        while j < n {
                            if self.keys[j] == query
                                && particles[j].position.distance_squared(particle.position)
                                    < radius * radius
                            {
                                // Bound storage even if an entire burst starts
                                // on top of itself and all pairs would qualify.
                                if self.pairs.len() >= n.saturating_mul(64) {
                                    return Err(FluidError::Crowded);
                                }
                                self.pairs.push([j, i]);
                            }
                            j = self.next[j];
                        }
                    }
                }
            }
            let head = &mut self.heads[bucket(key, mask)];
            self.next.push(*head);
            *head = i;
            self.keys.push(key);
        }
        Ok(())
    }
}
