//! Sample the UV graph in horizontal strips. Adjacent strips share their two
//! boundary rows, so a bump never needs a second evaluation of the graph.
use super::{Graph, Op, Sample, ShaderError};
use crate::{
    AlphaMode, Material,
    texture::{Texture, TextureMap, TextureSet},
};
use glam::{Vec2, Vec3, Vec4};
#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;

impl Graph {
    /// Bake Blender UVs into a material and its glTF-style texture bindings.
    ///
    /// Assign both results to the same instance. Uniform inputs stay in the
    /// material at full precision. Varying emission uses a per-channel peak
    /// radiance factor so highlights above one survive the 8-bit sRGB map.
    /// Bump distance is measured on a unit UV square.
    pub fn bake(&self) -> Result<(Material, TextureSet), ShaderError> {
        // UV is the only varying input. A graph of constants, even one
        // containing expensive math or noise, needs just one evaluation.
        let size = if self.nodes.iter().any(|op| matches!(op, Op::Uv)) {
            self.size
        } else {
            [1, 1]
        };
        bake(size, self.material, |uv, scratch| {
            self.sample_into(uv, scratch)
        })
    }
}

// Delay allocating each plane until a second distinct value appears. This
// also preserves constant channels in a packed map (e.g. varying alpha
// over a uniform base color) by encoding white in their texture lanes.
#[derive(Default)]
struct Plane<T> {
    first: T,
    pixels: Vec<T>,
}

impl<T: Copy + PartialEq> Plane<T> {
    fn push(&mut self, i: usize, count: usize, value: T) {
        if i == 0 {
            self.first = value;
            return;
        }
        if self.pixels.is_empty() {
            if value == self.first {
                return;
            }
            self.pixels.reserve_exact(count);
            self.pixels.resize(i, self.first);
        }
        self.pixels.push(value);
    }

    fn varies(&self) -> bool {
        !self.pixels.is_empty()
    }

    fn factor(&self, neutral: T) -> T {
        if self.varies() { neutral } else { self.first }
    }

    fn texel(&self, i: usize, neutral: T) -> T {
        self.pixels.get(i).copied().unwrap_or(neutral)
    }
}

fn byte(x: f32) -> u8 {
    (255.0 * x + 0.5) as u8
}

fn color(rgb: Vec3, alpha: f32) -> [u8; 4] {
    let [r, g, b] = rgb.to_array().map(|v| {
        byte(if v <= 0.0031308 {
            12.92 * v
        } else {
            1.055 * crate::math::powf(v, 1.0 / 2.4) - 0.055
        })
    });
    [r, g, b, byte(alpha)]
}

fn normal_texel(n: Vec3) -> [u8; 4] {
    let [x, y, z] = n.to_array().map(|v| byte(0.5 * v + 0.5));
    [x, y, z, 255]
}

fn normal_at(samples: &[Sample], i: usize, w: usize, h: usize) -> Vec3 {
    let n = samples[i].normal;
    let Some([height, strength, distance]) = samples[i].bump else {
        return n;
    };
    if strength == 0.0 || distance == 0.0 {
        return n;
    }

    // Centered differences in the interior, one-sided at the image edges.
    // The top row is the largest Blender V, hence up minus down.
    let (x, y) = (i % w, i / w);
    let left = x.saturating_sub(1);
    let right = (x + 1).min(w - 1);
    let up = y.saturating_sub(1);
    let down = (y + 1).min(samples.len() / w - 1);
    let z = |x: usize, y: usize| samples[y * w + x].bump.map_or(height, |b| b[0]);
    let du = (z(right, y) - z(left, y)) * w as f32 / (right - left).max(1) as f32;
    let dv = (z(x, up) - z(x, down)) * h as f32 / (down - up).max(1) as f32;

    // Blender's surface-gradient perturbation on the unit UV plane.
    // Cross with the input normal to project the gradient onto its tangent plane.
    let gradient = du * Vec3::Y.cross(n) + dv * n.cross(Vec3::X);
    let perturbed = (n.z.abs() * n - distance * n.z.signum() * gradient)
        .try_normalize()
        .unwrap_or(n);
    n.lerp(perturbed, strength.clamp(0.0, 1.0))
        .try_normalize()
        .unwrap_or(n)
}

fn map(
    [width, height]: [u32; 2],
    encode: impl Fn(usize) -> [u8; 4] + Sync + Send,
) -> Result<TextureMap, ShaderError> {
    let range = 0..width as usize * height as usize;
    #[cfg(not(target_arch = "wasm32"))]
    let range = range.into_par_iter();
    let pixels: Vec<_> = range.map(encode).collect();
    Ok(TextureMap::new(Texture::from_rgba8(
        width,
        height,
        pixels.into_flattened(),
    )?))
}

fn bake(
    size: [u32; 2],
    mut material: Material,
    shade: impl Fn(Vec2, &mut Vec<Vec4>) -> Result<Sample, ShaderError> + Sync,
) -> Result<(Material, TextureSet), ShaderError> {
    if !size.into_iter().all(|n| (1..=2048).contains(&n)) {
        return Err(ShaderError::new("bake dimensions must be 1..=2048"));
    }
    let [w, h] = size.map(|n| n as usize);
    let count = w * h;
    let mut base = Plane::default();
    let mut alpha = Plane::default();
    let mut roughness = Plane::default();
    let mut metallic = Plane::default();
    let mut emission = Plane::default();
    let mut transmission = Plane::default();
    let mut normal = Plane::default();
    let mut peak = Vec3::ZERO;

    let evaluate = |scratch: &mut Vec<Vec4>, i: usize| {
        let u = ((i % w) as f32 + 0.5) / w as f32;
        let v = 1.0 - ((i / w) as f32 + 0.5) / h as f32;
        shade(Vec2::new(u, v), scratch)
    };
    const ROWS: usize = 64;
    let mut strip = Vec::with_capacity((ROWS + 2).min(h) * w);
    for y in (0..h).step_by(ROWS) {
        let end = (y + ROWS).min(h);
        let origin = y.saturating_sub(1) * w;
        let pending = origin + strip.len()..(end + 1).min(h) * w;
        #[cfg(not(target_arch = "wasm32"))]
        {
            let rows = pending
                .into_par_iter()
                .with_min_len(w)
                .map_init(Vec::new, evaluate)
                .collect::<Result<Vec<_>, _>>()?;
            strip.extend(rows);
        }
        #[cfg(target_arch = "wasm32")]
        {
            let mut scratch = Vec::new();
            for i in pending {
                strip.push(evaluate(&mut scratch, i)?);
            }
        }
        for i in y * w..end * w {
            let s = strip[i - origin];
            base.push(i, count, s.base_color);
            alpha.push(i, count, s.alpha);
            roughness.push(i, count, s.roughness);
            metallic.push(i, count, s.metallic);
            transmission.push(i, count, s.transmission);
            emission.push(i, count, s.emission);
            peak = peak.max(s.emission);
            let n = normal_at(&strip, i - origin, w, h);
            normal.push(i, count, normal_texel(n));
        }
        if end < h {
            strip.drain(..strip.len() - 2 * w);
        }
    }
    drop(strip);

    material.albedo = base.factor(Vec3::ONE);
    material.opacity = alpha.factor(1.0);
    material.roughness = roughness.factor(1.0);
    material.metallic = metallic.factor(1.0);
    material.transmission = transmission.factor(1.0);
    material.emission = peak;
    if (alpha.varies() || material.opacity < 1.0) && material.alpha_mode == AlphaMode::Opaque {
        material.alpha_mode = AlphaMode::Blend;
    }
    if !material.is_valid() {
        return Err(ShaderError::new("invalid baked material factors"));
    }

    let mut maps = TextureSet::default();
    if base.varies() || alpha.varies() {
        maps.base_color = Some(map(size, move |i| {
            color(base.texel(i, Vec3::ONE), alpha.texel(i, 1.0))
        })?);
    }
    if emission.varies() {
        let divisor = peak.map(|v| if v == 0.0 { 1.0 } else { v });
        maps.emission = Some(map(size, move |i| {
            color(emission.pixels[i] / divisor, 1.0)
        })?);
    }
    if metallic.varies() || roughness.varies() {
        maps.metallic_roughness = Some(map(size, move |i| {
            [
                255,
                byte(roughness.texel(i, 1.0)),
                byte(metallic.texel(i, 1.0)),
                255,
            ]
        })?);
    }
    if transmission.varies() {
        maps.transmission = Some(map(size, move |i| {
            [byte(transmission.pixels[i]), 0, 0, 255]
        })?);
    }
    if normal.varies() {
        maps.normal = Some(TextureMap::new(Texture::from_rgba8(
            size[0],
            size[1],
            normal.pixels.into_flattened(),
        )?));
    } else if normal.first != normal_texel(Vec3::Z) {
        // Material has no tangent-space normal factor.
        maps.normal = Some(map([1, 1], |_| normal.first)?);
    }
    Ok((material, maps))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn flat() -> Sample {
        Sample {
            base_color: Vec3::new(0.07, 0.18, 0.32),
            alpha: 1.0,
            metallic: 0.237,
            roughness: 0.643,
            emission: Vec3::new(80.0, 0.0, 0.003),
            transmission: 0.4,
            normal: Vec3::Z,
            bump: None,
        }
    }

    #[test]
    fn uniform_factors_stay_exact_and_do_not_allocate_maps() {
        let source = Material {
            clearcoat: 0.75,
            base_ior: 1.33,
            anisotropy: 0.4,
            ..Material::default()
        };
        let sample = Sample {
            alpha: 0.333,
            ..flat()
        };
        let (material, maps) = bake([5, 7], source, |_, _| Ok(sample)).unwrap();
        assert!(maps.is_empty());
        assert_eq!(
            material,
            Material {
                albedo: sample.base_color,
                opacity: sample.alpha,
                alpha_mode: AlphaMode::Blend,
                metallic: sample.metallic,
                roughness: sample.roughness,
                emission: sample.emission,
                transmission: sample.transmission,
                ..source
            }
        );
    }

    #[test]
    fn texel_centers_flip_v_and_pack_straight_alpha_and_linear_data() {
        let (m, maps) = bake([2, 2], Material::default(), |uv, _| {
            Ok(Sample {
                base_color: uv.extend(0.5),
                alpha: uv.x,
                metallic: uv.y,
                roughness: uv.x,
                transmission: 1.0 - uv.y,
                ..flat()
            })
        })
        .unwrap();
        assert_eq!(m.albedo, Vec3::ONE);
        assert_eq!(m.alpha_mode, AlphaMode::Blend);
        assert_eq!(
            [m.opacity, m.metallic, m.roughness, m.transmission],
            [1.0; 4]
        );
        let base = maps.base_color.as_ref().unwrap();
        assert_eq!(&base.texture.rgba()[..4], &[137, 225, 188, 64]);
        assert_eq!(&base.texture.rgba()[12..], &[225, 137, 188, 191]);
        let uv = Vec2::splat(0.25);
        assert_eq!(m.coverage(maps.alpha(uv)), 64.0 / 255.0);
        let mr = maps.metallic_roughness.unwrap();
        assert_eq!(&mr.texture.rgba()[..4], &[255, 64, 191, 255]);
        assert_eq!(maps.transmission.unwrap().texture.rgba()[0], 64);
    }

    #[test]
    fn hdr_emission_keeps_dim_channels_and_packed_uniforms_stay_neutral() {
        let (m, maps) = bake([2, 1], Material::default(), |uv, _| {
            Ok(Sample {
                alpha: uv.x,
                roughness: uv.x,
                emission: Vec3::new(400.0, 0.0, 0.004) * uv.x,
                ..flat()
            })
        })
        .unwrap();
        assert_eq!(m.albedo, flat().base_color);
        assert_eq!(m.metallic, flat().metallic);
        assert_eq!(
            &maps.base_color.unwrap().texture.rgba()[..4],
            &[255, 255, 255, 64]
        );
        assert_eq!(maps.metallic_roughness.unwrap().texture.rgba()[2], 255);
        let map = maps.emission.unwrap();
        for x in [0.25, 0.75] {
            let light = m.emission * map.sample_color(Vec2::new(x, 0.5));
            assert!((light.x / (400.0 * x) - 1.0).abs() < 0.01);
            assert_eq!(light.y, 0.0);
            assert!((light.z / (0.004 * x) - 1.0).abs() < 0.01);
        }
    }

    fn decode(map: &TextureMap, uv: Vec2) -> Vec3 {
        (map.sample_data(uv) * 2.0 - Vec3::ONE).normalize()
    }

    #[test]
    fn graph_links_bake_to_the_same_material_seen_by_the_renderer() {
        use crate::{Instance, Mesh};
        let graph = Graph::from_json(&serde_json::json!({
            "version": 1, "size": [4, 4],
            "nodes": [
                {"op": "uv"},
                {"op": "separate", "value": {"node": 0}, "channel": 1},
                {"op": "bump", "height": {"node": 1}, "distance": 0.5}
            ],
            "outputs": {
                "base_color": {"node": 0}, "alpha": {"node": 1},
                "normal": {"node": 2}, "transmission": {"node": 1},
                "emission": {"node": 0}, "emission_strength": 12, "coat": 0.3
            }
        }))
        .unwrap();
        let (material, maps) = graph.bake().unwrap();
        let mesh = Mesh::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![[0, 1, 2]])
            .unwrap()
            .with_uvs(vec![Vec2::ZERO, Vec2::X, Vec2::Y])
            .unwrap();
        let instance = Instance::new(mesh, material).with_textures(maps);
        let weights = Vec3::new(0.5, 0.375, 0.125);
        let sample = graph.sample(Vec2::new(0.375, 0.875)).unwrap();
        let (m, n) = instance.surface(0, weights, Vec3::Z);
        assert!((instance.coverage(0, weights) - sample.alpha).abs() < 0.002);
        assert!((m.transmission - sample.transmission).abs() < 0.002);
        assert!(m.albedo.abs_diff_eq(sample.base_color, 0.005));
        assert!(m.emission.abs_diff_eq(sample.emission, 0.05));
        assert_eq!(m.clearcoat, 0.3);
        assert!(n.abs_diff_eq(Vec3::new(0.0, -0.5, 1.0).normalize(), 0.006));
    }

    #[test]
    fn bump_uses_blender_v_and_one_sided_edges_even_on_a_single_column() {
        for distance in [0.5, -0.5] {
            let (_, maps) = bake([1, 8], Material::default(), |uv, _| {
                Ok(Sample {
                    bump: Some([uv.y, 1.0, distance]),
                    ..flat()
                })
            })
            .unwrap();
            let map = maps.normal.unwrap();
            assert_eq!(map.texture.height(), 1);
            let expected = Vec3::new(0.0, -distance, 1.0).normalize();
            assert!(decode(&map, Vec2::ZERO).abs_diff_eq(expected, 0.006));
        }
    }

    #[test]
    fn strip_halo_preserves_derivatives_without_repeated_graph_evaluation() {
        let calls = AtomicUsize::new(0);
        let (_, maps) = bake([4, 129], Material::default(), |uv, _| {
            calls.fetch_add(1, Ordering::Relaxed);
            Ok(Sample {
                bump: Some([uv.x + uv.y * uv.y, 1.0, 0.5]),
                ..flat()
            })
        })
        .unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 4 * 129);
        let map = maps.normal.unwrap();
        for y in [62, 63, 64, 65, 126, 127] {
            let v = (y as f32 + 0.5) / 129.0;
            let expected = Vec3::new(-0.5, -(1.0 - v), 1.0).normalize();
            assert!(decode(&map, Vec2::new(0.375, v)).abs_diff_eq(expected, 0.008));
        }
    }

    #[test]
    fn zero_bump_strength_retains_a_connected_signed_normal() {
        let n = Vec3::new(-0.25, 0.5, 1.0).normalize();
        let (_, maps) = bake([4, 1], Material::default(), |uv, _| {
            Ok(Sample {
                normal: n,
                bump: Some([uv.x, 0.0, 0.5]),
                ..flat()
            })
        })
        .unwrap();
        let map = maps.normal.unwrap();
        assert_eq!(map.texture.width(), 1);
        assert!(decode(&map, Vec2::ZERO).abs_diff_eq(n, 0.006));
    }

    #[test]
    fn sampling_failure_aborts_the_bake() {
        let result = bake([3, 4], Material::default(), |uv, _| {
            if uv.x > 0.75 {
                return Err(ShaderError::new("failed evaluation"));
            }
            Ok(flat())
        });
        assert_eq!(result.unwrap_err().to_string(), "failed evaluation");
    }
}
