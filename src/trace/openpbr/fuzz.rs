//! Zeltner, Burley and Chiang's volumetric sheen fit, as in
//! Bloodshot's linux/trace/fuzz.h. The transformed cosine integrates to
//! one, so its fitted directional reflectance also budgets the substrate.
use super::table::LTC;
use glam::{Vec2, Vec3, vec3};
use std::f32::consts::FRAC_1_PI;

#[derive(Clone, Copy, Debug)]
pub(super) struct Fuzz {
    axis: Vec2,
    stretch: f32,
    shear: f32,
    pub coverage: f32,
}

impl Fuzz {
    pub fn new(view: Vec3, roughness: f32, weight: f32) -> Self {
        let axis = view.truncate().try_normalize().unwrap_or(Vec2::X);
        let x = view.z.clamp(0., 1.) * 31.;
        let y = roughness.clamp(0.01, 1.) * 31.;
        let i = (x as usize).min(30);
        let j = (y as usize).min(30);
        let texel = |k: usize| Vec3::from_array(LTC[k]);
        let row = |k: usize| texel(k).lerp(texel(k + 1), x - i as f32);
        let params = row(j * 32 + i).lerp(row((j + 1) * 32 + i), y - j as f32);
        Self {
            axis,
            stretch: params.x,
            shear: params.y,
            coverage: if params.x < 1e-5 {
                0.
            } else {
                weight * params.z
            },
        }
    }

    pub fn pdf(self, light: Vec3) -> f32 {
        if self.coverage == 0. {
            return 0.;
        }
        let xy = light.truncate() * self.stretch + self.axis * (light.z * self.shear);
        let factor = self.stretch / xy.extend(light.z).length_squared();
        light.z * FRAC_1_PI * factor * factor
    }

    pub fn sample(self, cosine: Vec3) -> Vec3 {
        let p = cosine.truncate() - self.axis * (cosine.z * self.shear);
        vec3(p.x, p.y, cosine.z * self.stretch).normalize()
    }
}
