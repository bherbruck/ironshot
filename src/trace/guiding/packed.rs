//! Frozen guide for GPU lookup. Addresses are word offsets from the start
//! of this block, independent of its location in the GPU atlas.

use super::{BINS, Key, PreparedScene};

const HEADER: usize = 4;
const SLOT: usize = 8;
const CDF: usize = 4;

fn hash(Key(p, side): Key) -> u32 {
    (p.x as u32).wrapping_mul(73_856_093)
        ^ (p.y as u32).wrapping_mul(19_349_663)
        ^ (p.z as u32).wrapping_mul(83_492_791)
        ^ u32::from(side).wrapping_mul(2_654_435_761)
}

impl PreparedScene<'_> {
    /// Pack the CPU proposals without resampling their CDFs. Empty slots
    /// have offset zero. The longest successful lookup bounds shader work
    /// even for a missing key in a run of occupied slots.
    pub(crate) fn packed_guiding(&self) -> Option<Vec<u32>> {
        let guide = self.guide.as_ref().filter(|g| !g.cells.is_empty())?;
        // A stable insertion order fixes probe chains and CDF addresses
        // across independently seeded HashMaps. Sort references, not bins.
        let mut cells: Vec<_> = guide.cells.iter().collect();
        cells.sort_unstable_by_key(|(Key(p, side), _)| (p.to_array(), *side));

        // The CPU trainer caps this at 8192 cells, well within u32 offsets.
        let slots = (2 * cells.len()).next_power_of_two();
        let mask = (slots - 1) as u32;
        let start = HEADER + SLOT * slots;
        let mut words = Vec::with_capacity(start + BINS * cells.len());
        words.extend([guide.width.to_bits(), mask, 0, 0]);
        words.resize(start, 0);
        for (&key, cell) in cells {
            let mut index = hash(key) & mask;
            let mut probes = 1;
            let mut slot = HEADER + SLOT * index as usize;
            while words[slot + CDF] != 0 {
                index = (index + 1) & mask;
                slot = HEADER + SLOT * index as usize;
                probes += 1;
            }
            words[2] = words[2].max(probes);
            let Key(p, side) = key;
            let offset = words.len() as u32;
            words[slot..slot + SLOT].copy_from_slice(&[
                p.x as u32,
                p.y as u32,
                p.z as u32,
                u32::from(side),
                offset,
                cell.strength.to_bits(),
                0,
                0,
            ]);
            words.extend(cell.cdf.iter().map(|x| x.to_bits()));
        }
        Some(words)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Camera, Instance, Material, PathTracer, Projection, Scene, geometry,
        trace::guiding::{Guide, Guiding, Hemisphere, Histogram},
    };
    use glam::{Vec2, Vec3, vec3};
    use std::f32::consts::TAU;

    #[test]
    fn trained_proposal_matches_packed_probabilities_and_directions() {
        let mut scene = Scene::default();
        scene.lighting.ambient = Vec3::ONE;
        scene.lighting.lights.clear();
        scene.push(Instance::new(
            geometry::cuboid(Vec3::splat(2.)).unwrap(),
            Material::default(),
        ));
        let camera = Camera {
            eye: 3. * Vec3::Z,
            target: Vec3::ZERO,
            projection: Projection::Orthographic { height: 0.1 },
            ..Default::default()
        };
        let prepared = PathTracer::default().prepare(&scene);
        assert!(prepared.packed_guiding().is_none());
        let trained = prepared.with_guiding(
            &camera,
            1.,
            Guiding {
                paths: 128,
                cell_size: 4.,
                strength: 0.73,
            },
        );
        let cpu = trained
            .guide
            .as_ref()
            .unwrap()
            .proposal(Vec3::Z, Vec3::Z)
            .unwrap();
        let words = trained.packed_guiding().unwrap();
        // The sole key is (0, 0, 0, +Z), whose home slot is zero.
        assert_eq!(&words[..4], &[4f32.to_bits(), 1, 1, 0]);
        assert_eq!(
            &words[4..12],
            &[0, 0, 0, 4, 20, cpu.strength.to_bits(), 0, 0]
        );
        assert_eq!(words.len(), 20 + BINS);
        let strength = f32::from_bits(words[9]);
        let mut previous = 0.;
        for (bin, &bits) in words[20..].iter().enumerate() {
            let current = f32::from_bits(bits);
            let jitter = Vec2::splat(0.5);
            let dir = Hemisphere::new(Vec3::Z).direction(bin, jitter);
            let density = (current - previous) * (BINS as f32 / TAU);
            assert_eq!(
                cpu.mixture_pdf(dir, 0.25),
                (1. - strength) * 0.25 + strength * density
            );
            if current > previous {
                assert_eq!(cpu.direction(previous, jitter), dir);
            }
            previous = current;
        }
        assert_eq!(previous, 1.);
    }

    #[test]
    fn sparse_collisions_wrap_without_changing_cdf_order() {
        let scene = Scene::default();
        let mut prepared = PathTracer::default().prepare(&scene);
        // All four signed keys map to slot seven in an eight-slot table.
        let xs = [-9, -1, 7, 15];
        let position = |x| vec3(x as f32, -2., 3.) * 0.5;
        let pack = |order: [usize; 4]| {
            let cells = order
                .into_iter()
                .map(|i| {
                    let key = Key::new(position(xs[i]), -Vec3::Y, 0.5);
                    let mut bins = [0.; BINS];
                    bins[i + 3] = 1.;
                    bins[240 + i] = 3.;
                    (
                        key,
                        Histogram {
                            bins,
                            count: 8 * (i + 1),
                        }
                        .freeze(0.8)
                        .unwrap(),
                    )
                })
                .collect();
            Box::new(Guide { width: 0.5, cells })
        };
        prepared.guide = Some(pack([1, 2, 0, 3]));
        let words = prepared.packed_guiding().unwrap();
        prepared.guide = Some(pack([3, 2, 1, 0]));
        assert_eq!(prepared.packed_guiding().unwrap(), words);
        assert_eq!(&words[..4], &[0.5f32.to_bits(), 7, 4, 0]);
        assert_eq!(words.len(), 68 + 4 * BINS);
        let guide = prepared.guide.as_ref().unwrap();
        for (i, slot) in [7, 0, 1, 2].into_iter().enumerate() {
            let entry = &words[4 + 8 * slot..][..8];
            assert_eq!(&entry[..4], &[xs[i] as u32, (-2i32) as u32, 3, 3]);
            let cpu = guide.proposal(position(xs[i]), -Vec3::Y).unwrap();
            let offset = entry[4] as usize;
            assert_eq!(offset, 68 + i * BINS);
            assert_eq!(entry[5], cpu.strength.to_bits());
            assert_eq!(&words[offset..offset + BINS], &cpu.cdf.map(f32::to_bits));
        }
        assert!(words[4 + 3 * 8..4 + 7 * 8].iter().all(|&x| x == 0));
    }
}
