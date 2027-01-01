//! Keep the CPU split-sum quadrature and LTC fit authoritative. The atlas
//! stores just the slices reachable by the bound materials. Project the
//! coating basis onto its fixed optical profile before uploading it.
use super::{GpuError, GpuPathTracer, atlas::Atlas};
use crate::{
    Material, Scene,
    trace::{
        OpenPbr, OpenPbrError,
        openpbr::{
            Binding,
            ggx::{self, Energy, HEADINGS, NODES, SIDE},
            table::LTC,
        },
    },
};
use glam::{Vec3, Vec4, vec3, vec4};
use std::collections::BTreeMap;

pub(super) type Finishes = BTreeMap<usize, OpenPbr>;

impl GpuPathTracer {
    /// Attach the opaque OpenPBR layers used by
    /// [crate::trace::PreparedScene::with_openpbr] to a zero-based index
    /// in [Scene::instances]. A fibre binding takes priority at that index.
    /// Replacing a finish restarts progressive sampling.
    pub fn set_openpbr(
        &mut self,
        scene: &Scene,
        index: usize,
        finish: OpenPbr,
    ) -> Result<(), OpenPbrError> {
        let part = scene.instances.get(index).ok_or(OpenPbrError::Instance)?;
        finish.check(&part.material)?;
        if self.bindings.openpbr.insert(index, finish) != Some(finish) {
            self.reset();
        }
        Ok(())
    }

    /// Drop all OpenPBR finishes. Call before changing instance order.
    pub fn clear_openpbr(&mut self) {
        if !self.bindings.openpbr.is_empty() {
            self.bindings.openpbr.clear();
            self.reset();
        }
    }
}

// Use the bit patterns as exact cache keys. Opposite stretch signs
// share a table, with the shader swapping the local lookup axes.
#[derive(Default)]
pub(super) struct Tables {
    ltc: Option<u32>,
    base: BTreeMap<(u32, Option<u32>), u32>,
    coats: BTreeMap<[u32; 7], u32>,
}

fn append(atlas: &mut Atlas, v: Vec4) {
    atlas.data.extend(v.to_array().map(f32::to_bits));
}

fn table(
    atlas: &mut Atlas,
    anisotropy: f32,
    roughness: Option<f32>,
    project: impl Fn(Energy) -> Vec4,
) -> Result<u32, GpuError> {
    // The shader interpolates sqrt(view.z), roughness, then squared
    // azimuth cosine. Aspect is invariant across the whole instance.
    const {
        assert!(SIDE == 32 && HEADINGS == 5);
    }
    let aspect = (1. - 0.92 * anisotropy.abs()).sqrt();
    let headings = if anisotropy == 0. { 1 } else { HEADINGS };
    let rows = if roughness.is_some() { 1 } else { SIDE };
    let offset = atlas.offset(4 * SIDE * rows * headings)?;
    for h in 0..headings {
        let x2 = h as f32 / (HEADINGS - 1) as f32;
        for r in 0..rows {
            let rough = roughness.unwrap_or(r as f32 / (SIDE - 1) as f32);
            for i in 0..SIDE {
                let z = (i as f32 / (SIDE - 1) as f32).powi(2);
                // lookup uses only the ratio of the two azimuth components.
                let v = vec3(x2.sqrt(), (1. - x2).sqrt(), z);
                append(atlas, project(ggx::lookup(v, rough, aspect)));
            }
        }
    }
    Ok(offset)
}

impl Tables {
    pub(super) fn pack(
        &mut self,
        atlas: &mut Atlas,
        index: usize,
        mat: &Material,
        finish: OpenPbr,
        textured: bool,
    ) -> Result<u32, GpuError> {
        finish
            .check(mat)
            .map_err(|error| GpuError::Validation(format!("OpenPBR instance {index}: {error}")))?;
        let ltc = if finish.fuzz_weight == 0. {
            0
        } else if let Some(offset) = self.ltc {
            offset
        } else {
            let offset = atlas.offset(4 * LTC.len())?;
            for &v in &LTC {
                append(atlas, Vec3::from_array(v).extend(0.));
            }
            self.ltc = Some(offset);
            offset
        };
        // A metallic-roughness map changes the effective base roughness
        // per hit. Otherwise interpolate it once, here on the host.
        let roughness = (!textured).then(|| {
            (mat.roughness.powi(4) + 2. * mat.clearcoat * mat.coat_roughness.powi(4))
                .min(1.)
                .sqrt()
                .sqrt()
        });
        let key = (mat.anisotropy.abs().to_bits(), roughness.map(f32::to_bits));
        let base = if let Some(&offset) = self.base.get(&key) {
            offset
        } else {
            let offset = table(atlas, mat.anisotropy, roughness, |e| e.moments.extend(0.))?;
            self.base.insert(key, offset);
            offset
        };
        let film = finish.thin_film;
        let binding = Binding::new(index, finish, mat);
        let (coat, internal, normal) = if let Some(profile) = binding.coat {
            let key = [
                mat.coat_roughness,
                mat.coat_ior,
                finish.coat_anisotropy.abs(),
                film.weight,
                film.thickness_nm,
                film.variation_nm,
                film.ior,
            ]
            .map(f32::to_bits);
            let offset = if let Some(&offset) = self.coats.get(&key) {
                offset
            } else {
                let offset = table(
                    atlas,
                    finish.coat_anisotropy,
                    Some(mat.coat_roughness),
                    |e| e.project(&profile.curve).extend(e.moments.x),
                )?;
                self.coats.insert(key, offset);
                offset
            };
            (offset, profile.internal, profile.curve[NODES - 1])
        } else {
            (0, Vec3::ZERO, Vec3::ZERO)
        };
        // The opaque finish reuses the optics address. Its first words
        // select absent transmission and thickness samplers. Base color,
        // metallic-roughness, emission, masks and normal maps stay intact.
        let offset = atlas.offset(2 + 32)?;
        atlas.data.extend([0, 0]);
        append(
            atlas,
            vec4(
                finish.base_weight,
                finish.base_diffuse_roughness,
                finish.specular_weight,
                finish.coat_anisotropy,
            ),
        );
        append(atlas, finish.specular_color.extend(finish.coat_darkening));
        append(atlas, finish.coat_color.extend(finish.fuzz_weight));
        append(atlas, finish.fuzz_color.extend(finish.fuzz_roughness));
        append(
            atlas,
            vec4(film.weight, film.thickness_nm, film.variation_nm, film.ior),
        );
        append(atlas, internal.extend(0.));
        atlas
            .data
            .extend([base, coat, ltc, if textured { SIDE as u32 } else { 1 }]);
        append(atlas, normal.extend(0.));
        Ok(offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texel(atlas: &Atlas, offset: u32, k: usize) -> Vec4 {
        let start = offset as usize + 4 * k;
        Vec4::from_array(std::array::from_fn(|i| {
            f32::from_bits(atlas.data[start + i])
        }))
    }

    #[test]
    fn packed_tables_share_fixed_dimensions_and_match_cpu_quadrature() {
        let mut tables = Tables::default();
        let mut atlas = Atlas::new(1 << 20);
        let mut mat = Material {
            anisotropy: 0.4,
            roughness: 0.42,
            clearcoat: 0.8,
            coat_roughness: 0.31,
            ..Default::default()
        };
        let finish = OpenPbr::default();
        let a = tables.pack(&mut atlas, 0, &mat, finish, false).unwrap() as usize + 2;
        assert_eq!(atlas.data[a + 26], 0);
        assert_eq!(atlas.data[a + 27], 1);
        let size = atlas.data.len();
        mat.anisotropy = -mat.anisotropy;
        let b = tables.pack(&mut atlas, 1, &mat, finish, false).unwrap() as usize + 2;
        assert_eq!(atlas.data.len(), size + 34);
        assert_eq!(atlas.data[a + 24..a + 26], atlas.data[b + 24..b + 26]);

        let roughness = (mat.roughness.powi(4) + 2. * mat.clearcoat * mat.coat_roughness.powi(4))
            .sqrt()
            .sqrt();
        let aspect = (1. - 0.92 * mat.anisotropy.abs()).sqrt();
        let z = (11_f32 / 31.).powi(2);
        let view = vec3(0.5, 0.75_f32.sqrt(), z);
        let expected = ggx::lookup(view, roughness, aspect);
        let packed = texel(&atlas, atlas.data[a + 24], SIDE + 11);
        assert!(packed.truncate().abs_diff_eq(expected.moments, 1e-6));
        let profile = Binding::new(0, finish, &mat).coat.unwrap();
        let coat = ggx::lookup(view, mat.coat_roughness, 1.);
        let packed = texel(&atlas, atlas.data[a + 25], 11);
        assert!(packed.abs_diff_eq(coat.project(&profile.curve).extend(coat.moments.x), 1e-6));

        let velvet = OpenPbr {
            fuzz_weight: 1.,
            ..finish
        };
        let c = tables.pack(&mut atlas, 2, &mat, velvet, true).unwrap() as usize + 2;
        assert_ne!(atlas.data[a + 24], atlas.data[c + 24]);
        assert_eq!(atlas.data[a + 25], atlas.data[c + 25]);
        assert_eq!(atlas.data[c + 27], 32);
        assert_eq!(
            texel(&atlas, atlas.data[c + 26], 848).truncate().to_array(),
            LTC[848]
        );
        assert!(
            Tables::default()
                .pack(&mut Atlas::new(64), 0, &mat, finish, true)
                .is_err()
        );
    }
}
