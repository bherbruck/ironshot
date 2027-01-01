//! CPU PBR texture sampling. Image rows run from top to bottom, as in glTF.
//! Each map can use a different sampler and UV transform on the same image.
//! Base color and emission are decoded from sRGB **before** filtering.
//! Other maps and base-color alpha contain linear data.
//!
//! Assign a repeating color map using a planar projection of mesh coordinates.
//!
//! ```
//! use ironshot::{Instance, Material, Mesh};
//! use ironshot::glam::{Vec2, Vec3};
//! use ironshot::texture::{Texture, TextureMap, TextureSet};
//!
//! let mesh = Mesh::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![[0, 1, 2]])?;
//! let uv = mesh.positions().iter().map(|p| Vec2::new(p.x, 1.0 - p.y)).collect();
//! let stripes = Texture::from_rgba8(2, 1, vec![230, 115, 25, 255, 40, 55, 70, 255])?;
//! let maps = TextureSet {
//!     base_color: Some(TextureMap::new(stripes)),
//!     ..Default::default()
//! };
//! let part = Instance::new(mesh.with_uvs(uv)?, Material::default()).with_textures(maps);
//! # assert!(part.textures.is_some());
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::{Instance, Material};
use glam::{Affine2, Vec2, Vec3};
use std::{
    fmt,
    sync::{Arc, LazyLock},
};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
#[error("texture needs nonzero dimensions and exactly four bytes per texel")]
pub struct TextureError;

/// Shared, immutable, tightly packed RGBA8 texels. Cloning shares the storage.
#[derive(Clone)]
pub struct Texture {
    width: u32,
    height: u32,
    bytes: Arc<Vec<u8>>,
    // Keep optional optical samplers together without invalidating existing
    // TextureSet struct literals. Only read on the transmission binding.
    optics: Option<Arc<Optics>>,
}

impl fmt::Debug for Texture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Texture")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl Texture {
    pub fn from_rgba8(width: u32, height: u32, bytes: Vec<u8>) -> Result<Self, TextureError> {
        let size = (width as usize)
            .checked_mul(height as usize)
            .and_then(|count| count.checked_mul(4));
        if bytes.is_empty() || size != Some(bytes.len()) {
            return Err(TextureError);
        }
        Ok(Self {
            width,
            height,
            bytes: Arc::new(bytes),
            optics: None,
        })
    }
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn rgba(&self) -> &[u8] {
        &self.bytes
    }

    #[inline]
    fn read(&self, x: usize, y: usize, srgb: bool) -> Vec3 {
        let i = 4 * (x + y * self.width as usize);
        let [r, g, b] = [self.bytes[i], self.bytes[i + 1], self.bytes[i + 2]];
        if srgb {
            static LINEAR: LazyLock<[f32; 256]> =
                LazyLock::new(|| std::array::from_fn(|i| crate::shading::srgb([i as u8; 3]).x));
            let table = &*LINEAR;
            Vec3::new(table[r as usize], table[g as usize], table[b as usize])
        } else {
            Vec3::new(r as f32, g as f32, b as f32) / 255.0
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Wrap {
    #[default]
    Repeat,
    Mirror,
    Clamp,
}

impl Wrap {
    // Fold into [0,1] before scaling to avoid integer overflow for large tiled UVs.
    #[inline]
    fn fold(self, t: f32) -> f32 {
        match self {
            Self::Repeat => t - t.floor(),
            Self::Mirror => 1.0 - (t.rem_euclid(2.) - 1.0).abs(),
            Self::Clamp => t.clamp(0., 1.),
        }
    }
    #[inline]
    fn taps(self, t: f32, size: u32) -> (usize, usize, f32) {
        let x = self.fold(t) * size as f32 - 0.5;
        let lo = x.floor();
        let end = size as usize - 1;
        let first = if lo < 0.0 && self == Self::Repeat {
            end
        } else {
            (lo as usize).min(end)
        };
        let second = if lo >= end as f32 && self == Self::Repeat {
            0
        } else {
            ((lo + 1.0) as usize).min(end)
        };
        (first, second, x - lo)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    Nearest,
    #[default]
    Linear,
}

/// Per-use sampling state. UV coordinates are transformed before wrapping.
#[derive(Debug, Clone)]
pub struct TextureMap {
    pub texture: Texture,
    pub wrap_u: Wrap,
    pub wrap_v: Wrap,
    pub filter: Filter,
    pub transform: Affine2,
}

impl TextureMap {
    pub fn new(texture: Texture) -> Self {
        Self {
            texture,
            wrap_u: Wrap::Repeat,
            wrap_v: Wrap::Repeat,
            filter: Filter::Linear,
            transform: Affine2::IDENTITY,
        }
    }

    /// Sample normalized RGB without color conversion.
    pub fn sample_data(&self, uv: Vec2) -> Vec3 {
        self.sample(uv, false)
    }
    /// Sample sRGB as linear light.
    pub fn sample_color(&self, uv: Vec2) -> Vec3 {
        self.sample(uv, true)
    }

    /// Sample straight alpha with the same transform, addressing and
    /// filter as the color channels. Alpha is always linear.
    #[inline]
    pub fn sample_alpha(&self, uv: Vec2) -> f32 {
        let tex = &self.texture;
        self.filtered(
            uv,
            |x, y| f32::from(tex.bytes[4 * (x + y * tex.width as usize) + 3]) / 255.,
            |a, b, t| a + (b - a) * t,
        )
    }

    fn sample(&self, uv: Vec2, srgb: bool) -> Vec3 {
        self.filtered(uv, |x, y| self.texture.read(x, y, srgb), Vec3::lerp)
    }

    #[inline]
    fn filtered<T>(
        &self,
        uv: Vec2,
        read: impl Fn(usize, usize) -> T,
        lerp: impl Fn(T, T, f32) -> T,
    ) -> T {
        let uv = self.transform.transform_point2(uv);
        let tex = &self.texture;
        if !uv.is_finite() {
            return read(0, 0);
        }
        let (x0, x1, u) = self.wrap_u.taps(uv.x, tex.width);
        let (y0, y1, v) = self.wrap_v.taps(uv.y, tex.height);
        if self.filter == Filter::Nearest {
            let x = if u < 0.5 { x0 } else { x1 };
            let y = if v < 0.5 { y0 } else { y1 };
            return read(x, y);
        }
        let row = |y| lerp(read(x0, y), read(x1, y), u);
        lerp(row(y0), row(y1), v)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Thickness {
    pub map: TextureMap,
    pub factor: f32,
    #[cfg(feature = "import")]
    pub source: Option<Attenuation>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Optics {
    pub thickness: Option<Thickness>,
    pub intensity: Option<TextureMap>,
    pub film: Option<TextureMap>,
    // A missing transmission map uses a neutral red multiplier internally.
    implicit_transmission: bool,
}

// Preserve authored distance and color (including exact black) across a GLB
// round trip unless the caller has edited the material's absorption.
#[cfg(feature = "import")]
#[derive(Debug, Clone, Copy)]
pub(crate) struct Attenuation {
    pub distance: f32,
    pub color: [f32; 3],
    pub absorption: Vec3,
}

/// Bind textures to an instance. Factors in [Material] multiply map values.
#[derive(Debug, Clone)]
pub struct TextureSet {
    pub base_color: Option<TextureMap>,
    /// Roughness in the green channel and metallic in blue.
    pub metallic_roughness: Option<TextureMap>,
    pub emission: Option<TextureMap>,
    /// Red-channel strength for dielectric transmission. When using volume
    /// thickness or iridescence maps, set this first. [Self::transmission_texture]
    /// excludes any neutral placeholder for those bindings.
    pub transmission: Option<TextureMap>,
    /// Tangent-space normal in the glTF (+Y) convention.
    pub normal: Option<TextureMap>,
    /// Multiplier on the tangent-space X and Y components.
    pub normal_scale: f32,
}

impl Default for TextureSet {
    fn default() -> Self {
        Self {
            base_color: None,
            metallic_roughness: None,
            emission: None,
            normal: None,
            transmission: None,
            normal_scale: 1.0,
        }
    }
}

impl TextureSet {
    /// Attach a linear green-channel volume thickness map. The nonnegative
    /// factor is the source maximum thickness in mesh units. Zero disables
    /// attenuation. For positive factors both path tracers use the actual
    /// segment length and modulate absorption by the sampled green value.
    /// Set any transmission map first, as replacing it resets both samplers.
    #[must_use]
    pub fn with_thickness_texture(mut self, mut map: TextureMap, factor: f32) -> Self {
        // Never propagate a nested optical binding from a reused image.
        map.texture.optics = None;
        self.attach_thickness(Thickness {
            map,
            factor,
            #[cfg(feature = "import")]
            source: None,
        });
        self
    }

    fn optics_mut(&mut self) -> &mut Optics {
        static WHITE: LazyLock<Texture> =
            LazyLock::new(|| Texture::from_rgba8(1, 1, vec![255; 4]).unwrap());
        let implicit_transmission = self.transmission.is_none();
        let slot = &mut self
            .transmission
            .get_or_insert_with(|| TextureMap::new(WHITE.clone()))
            .texture
            .optics;
        Arc::make_mut(slot.get_or_insert_with(|| {
            Arc::new(Optics {
                implicit_transmission,
                ..Default::default()
            })
        }))
    }

    pub(crate) fn attach_thickness(&mut self, thickness: Thickness) {
        self.optics_mut().thickness = Some(thickness);
    }

    fn optics(&self) -> Option<&Optics> {
        self.transmission.as_ref()?.texture.optics.as_deref()
    }

    pub(crate) fn thickness(&self) -> Option<&Thickness> {
        self.optics()?.thickness.as_ref()
    }

    #[cfg(feature = "import")]
    pub(crate) fn take_optics(&mut self) -> Option<Optics> {
        self.transmission
            .as_mut()?
            .texture
            .optics
            .take()
            .map(Arc::unwrap_or_clone)
    }

    #[cfg(feature = "import")]
    pub(crate) fn attach_optics(&mut self, optics: Optics) {
        *self.optics_mut() = optics;
    }

    /// Set an iridescence strength map (red), film thickness map (green),
    /// or both. Set any transmission map first. A material's iridescence
    /// factors control the strength and thickness range of the two maps.
    #[must_use]
    pub fn with_iridescence_textures(
        mut self,
        mut intensity: Option<TextureMap>,
        mut film: Option<TextureMap>,
    ) -> Self {
        if intensity.is_none() && film.is_none() && self.optics().is_none() {
            return self;
        }
        for map in intensity.iter_mut().chain(film.iter_mut()) {
            map.texture.optics = None;
        }
        let optics = self.optics_mut();
        optics.intensity = intensity;
        optics.film = film;
        if optics.implicit_transmission
            && optics.thickness.is_none()
            && optics.intensity.is_none()
            && optics.film.is_none()
        {
            self.transmission = None;
        }
        self
    }

    /// Linear red-channel multiplier for the iridescence factor.
    pub fn iridescence_texture(&self) -> Option<&TextureMap> {
        self.optics()?.intensity.as_ref()
    }

    /// Linear green-channel interpolator between the film's two endpoints.
    pub fn iridescence_thickness_texture(&self) -> Option<&TextureMap> {
        self.optics()?.film.as_ref()
    }

    /// The authored dielectric transmission sampler, when present.
    pub fn transmission_texture(&self) -> Option<&TextureMap> {
        self.transmission.as_ref().filter(|m| {
            !m.texture
                .optics
                .as_ref()
                .is_some_and(|t| t.implicit_transmission)
        })
    }

    /// The volume thickness sampler, independent of the transmission sampler.
    pub fn thickness_texture(&self) -> Option<&TextureMap> {
        self.thickness().map(|t| &t.map)
    }

    /// Maximum authored thickness in mesh units for a textured volume.
    pub fn thickness_factor(&self) -> Option<f32> {
        self.thickness().map(|t| t.factor)
    }

    /// Sample the authored thickness in mesh units, including its factor.
    /// This value is useful for a preview without an actual exit intersection.
    pub fn sample_thickness(&self, uv: Vec2) -> Option<f32> {
        self.thickness().map(|t| t.factor * t.map.sample_data(uv).y)
    }

    #[inline]
    pub fn alpha(&self, uv: Vec2) -> f32 {
        self.base_color.as_ref().map_or(1., |m| m.sample_alpha(uv))
    }

    fn maps(&self) -> impl Iterator<Item = &TextureMap> {
        [
            &self.base_color,
            &self.metallic_roughness,
            &self.emission,
            &self.transmission,
            &self.normal,
        ]
        .into_iter()
        .flatten()
        .chain(self.thickness_texture())
        .chain(self.iridescence_texture())
        .chain(self.iridescence_thickness_texture())
    }
    pub fn is_empty(&self) -> bool {
        self.maps().next().is_none()
    }
    pub(crate) fn is_valid(&self) -> bool {
        self.normal_scale.is_finite()
            && self
                .thickness_factor()
                .is_none_or(|f| f.is_finite() && f >= 0.)
            && self.maps().all(|m| m.transform.is_finite())
    }
}

impl Instance {
    /// Coverage at barycentric coordinates on an indexed triangle.
    #[inline]
    pub fn coverage(&self, face: usize, weights: Vec3) -> f32 {
        if self.material.alpha_mode == crate::AlphaMode::Opaque {
            return 1.;
        }
        let alpha = match (
            self.textures.as_deref(),
            self.mesh.uvs(),
            self.mesh.indices().get(face),
        ) {
            (Some(maps), Some(uvs), Some(indices)) => {
                let [a, b, c] = indices.map(|i| uvs[i as usize]);
                maps.alpha(a * weights.x + b * weights.y + c * weights.z)
            }
            _ => 1.,
        };
        self.material.coverage(alpha)
    }

    /// Evaluate a triangle at barycentric weights in index order. `face` is
    /// the triangle index, independent of its CAD label. Supply a unit shading
    /// normal in world space. Returns the modulated material and world normal.
    #[inline]
    pub fn surface(&self, face: usize, barycentric: Vec3, n: Vec3) -> (Material, Vec3) {
        let Some(maps) = self.textures.as_deref() else {
            return (self.material, n);
        };
        let (Some(uvs), Some(indices)) = (self.mesh.uvs(), self.mesh.indices().get(face)) else {
            return (self.material, n);
        };
        let vertex = indices.map(|i| i as usize);
        let [a, b, c] = vertex.map(|i| uvs[i]);
        let w = barycentric;
        let uv = a * w.x + b * w.y + c * w.z;
        let mut m = self.material;
        if let Some(map) = &maps.base_color {
            m.albedo *= map.sample_color(uv)
        }
        if let Some(map) = &maps.emission {
            m.emission *= map.sample_color(uv)
        }
        if let Some(map) = &maps.metallic_roughness {
            let data = map.sample_data(uv);
            m.roughness *= data.y;
            m.metallic *= data.z;
        }
        if let Some(map) = maps.transmission_texture() {
            m.transmission *= map.sample_data(uv).x
        }
        if let Some(thickness) = maps.thickness() {
            // Evaluate at the entry UV. Media::enter retains this coefficient
            // until the ray exits, including internal reflections.
            m.absorption *= if thickness.factor == 0. {
                0.
            } else {
                thickness.map.sample_data(uv).y
            };
        }
        if let Some(film) = &mut m.iridescence {
            if let Some(map) = maps.iridescence_texture() {
                film.factor *= map.sample_data(uv).x;
            }
            if let Some(map) = maps.iridescence_thickness_texture() {
                let g = map.sample_data(uv).y;
                film.maximum_nm = film.minimum_nm * (1. - g) + film.maximum_nm * g;
            }
        }
        let Some(map) = &maps.normal else {
            return (m, n);
        };
        let Some((tangent, bitangent)) = self.tangent_basis(vertex, w, n, [a, b, c]) else {
            return (m, n);
        };
        let normal = map.sample_data(uv) * 2.0 - Vec3::ONE;
        let world = (tangent * normal.x + bitangent * normal.y) * maps.normal_scale + n * normal.z;
        (m, world.try_normalize().unwrap_or(n))
    }

    fn tangent_basis(
        &self,
        vertices: [usize; 3],
        w: Vec3,
        n: Vec3,
        uvs: [Vec2; 3],
    ) -> Option<(Vec3, Vec3)> {
        let orthogonalize = |t: Vec3| (t - n * t.dot(n)).try_normalize();
        if let Some(tangents) = self.mesh.tangents() {
            let [a, b, c] = vertices.map(|i| tangents[i]);
            let local = a * w.x + b * w.y + c * w.z;
            let t = orthogonalize(self.transform.transform_vector3(local.truncate()))?;
            let sign = local.w.signum() * self.transform.determinant().signum();
            return Some((t, n.cross(t) * sign));
        }
        // Solve dP/du and dP/dv in world space, retaining mirrored UV islands.
        let [a, b, c] = vertices.map(|i| self.mesh.positions()[i]);
        let ab = self.transform.transform_vector3(b - a);
        let ac = self.transform.transform_vector3(c - a);
        let uv_ab = uvs[1] - uvs[0];
        let uv_ac = uvs[2] - uvs[0];
        let det = uv_ab.perp_dot(uv_ac);
        if det == 0. || !det.is_finite() {
            return None;
        }
        let t = orthogonalize((ab * uv_ac.y - ac * uv_ab.y) * det.signum())?;
        let b = (ac * uv_ab.x - ab * uv_ac.x) * det.signum();
        let unit_b = n.cross(t);
        Some((t, unit_b * unit_b.dot(b).signum()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Mesh, MeshError, Scene, SceneError};
    use glam::{Mat4, Vec4};

    fn solid(rgb: [u8; 3]) -> TextureMap {
        TextureMap::new(Texture::from_rgba8(1, 1, vec![rgb[0], rgb[1], rgb[2], 255]).unwrap())
    }

    fn triangle() -> Mesh {
        Mesh::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![[0, 1, 2]]).unwrap()
    }

    #[test]
    fn byte_count_and_vertex_attributes_are_checked() {
        assert!(Texture::from_rgba8(0, 1, vec![]).is_err());
        assert!(Texture::from_rgba8(1, 2, vec![0; 7]).is_err());
        assert!(Texture::from_rgba8(u32::MAX, u32::MAX, vec![0; 4]).is_err());
        assert_eq!(
            triangle().with_uvs(vec![Vec2::NAN; 3]).unwrap_err(),
            MeshError::Uvs
        );
        assert_eq!(
            triangle().with_uvs(vec![Vec2::ZERO; 2]).unwrap_err(),
            MeshError::Uvs
        );
        assert_eq!(
            triangle().with_tangents(vec![Vec4::X; 3]).unwrap_err(),
            MeshError::Tangents
        );
        let mut scene = Scene::default();
        let id = scene.push(
            Instance::new(triangle(), Material::default()).with_textures(TextureSet {
                base_color: Some(solid([0; 3])),
                ..Default::default()
            }),
        );
        assert_eq!(scene.validate(), Err(SceneError::Textures(id)));
    }

    #[test]
    fn alpha_uses_linear_filtering_and_mask_thresholds_after_sampling() {
        use crate::AlphaMode;
        let tex = Texture::from_rgba8(2, 1, vec![0, 0, 0, 0, 255, 255, 255, 255]).unwrap();
        let mut map = TextureMap::new(tex);
        assert_eq!(map.sample_alpha(Vec2::splat(0.5)), 0.5);
        assert_eq!(map.sample_alpha(Vec2::new(-0.25, 0.)), 1.);
        map.filter = Filter::Nearest;
        assert_eq!(map.sample_alpha(Vec2::new(0.49, 0.)), 0.);
        assert_eq!(map.sample_alpha(Vec2::new(0.50, 0.)), 1.);
        map.transform = Affine2::from_translation(Vec2::X * 0.5);
        assert_eq!(map.sample_alpha(Vec2::new(0.49, 0.)), 1.);
        let mut m = Material {
            opacity: 0.5,
            ..Default::default()
        };
        assert_eq!(m.coverage(0.), 1.);
        m.alpha_mode = AlphaMode::Mask { cutoff: 0.25 };
        assert_eq!(m.coverage(0.5), 1.);
        assert_eq!(m.coverage(0.49), 0.);
        m.alpha_mode = AlphaMode::Mask { cutoff: 1.1 };
        assert!(m.is_valid());
        assert_eq!(m.coverage(1.), 0.);
        m.alpha_mode = AlphaMode::Mask { cutoff: f32::NAN };
        assert!(!m.is_valid());
        m.alpha_mode = AlphaMode::Blend;
        assert_eq!(m.coverage(0.5), 0.25);
        m.opacity = 1.01;
        assert!(!m.is_valid());
    }

    #[test]
    fn filtering_decodes_color_before_interpolation_and_wraps_negative_uvs() {
        let image = Texture::from_rgba8(2, 1, vec![0, 0, 0, 255, 128, 128, 128, 255]).unwrap();
        let mut map = TextureMap::new(image);
        let gray = Vec3::splat(0.2158605);
        for u in [-0.5, 0., 0.5, 1.0, 1.5] {
            assert!(
                map.sample_color(Vec2::new(u, 0.5))
                    .abs_diff_eq(gray * 0.5, 1e-6)
            );
            assert!(
                map.sample_data(Vec2::new(u, 0.5))
                    .abs_diff_eq(Vec3::splat(64. / 255.), 1e-6)
            );
        }
        assert!(
            map.sample_color(Vec2::new(-0.25, 0.))
                .abs_diff_eq(gray, 1e-6)
        );
        map.wrap_u = Wrap::Mirror;
        assert_eq!(map.sample_color(Vec2::new(-0.25, 0.)), Vec3::ZERO);
        assert!(
            map.sample_color(Vec2::new(1.25, 0.))
                .abs_diff_eq(gray, 1e-6)
        );
        map.wrap_u = Wrap::Clamp;
        assert!(
            map.sample_color(Vec2::new(2.25, 0.))
                .abs_diff_eq(gray, 1e-6)
        );
        map.filter = Filter::Nearest;
        assert_eq!(map.sample_color(Vec2::new(0.49, 0.)), Vec3::ZERO);
        map.transform = Affine2::from_translation(Vec2::new(0.1, 0.));
        assert!(
            map.sample_color(Vec2::new(0.49, 0.))
                .abs_diff_eq(gray, 1e-6)
        );
    }

    #[test]
    fn interpolate_uvs_in_triangle_index_order() {
        let mesh = triangle()
            .with_uvs(vec![Vec2::ZERO, Vec2::X, Vec2::Y])
            .unwrap();
        let colors = Texture::from_rgba8(
            2,
            2,
            vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ],
        )
        .unwrap();
        let maps = TextureSet {
            base_color: Some(TextureMap::new(colors)),
            emission: Some(solid([255, 128, 0])),
            metallic_roughness: Some(solid([1, 64, 128])),
            transmission: Some(solid([25, 110, 210])),
            ..Default::default()
        };
        let material = Material {
            metallic: 0.8,
            roughness: 0.3,
            transmission: 0.4,
            emission: Vec3::splat(2.),
            ..Default::default()
        };
        let item = Instance::new(mesh, material).with_textures(maps);
        for (weights, color) in [
            (Vec3::new(0.5, 0.25, 0.25), Vec3::X),
            (Vec3::new(0., 0.75, 0.25), Vec3::Y),
            (Vec3::new(0., 0.25, 0.75), Vec3::Z),
        ] {
            let (m, n) = item.surface(0, weights, Vec3::Z);
            assert_eq!(m.albedo, color * material.albedo);
            assert!(m.emission.abs_diff_eq(Vec3::new(2., 0.431721, 0.), 1e-6));
            assert!((m.roughness - 0.3 * 64. / 255.).abs() < 1e-6);
            assert!((m.metallic - 0.8 * 128. / 255.).abs() < 1e-6);
            assert!((m.transmission - 0.4 * 25. / 255.).abs() < 1e-6);
            assert_eq!(n, Vec3::Z);
        }
    }

    #[test]
    fn clipped_perspective_triangle_has_same_uv_in_both_cpu_passes() {
        use crate::{Camera, Frame, PathTracer, Rasterizer};
        // The first vertex crosses the near plane. The center ray intersects
        // the original face at weights (1/4, 1/4, 1/2) and UV (1/4, 1/2).
        let mesh = Mesh::new(
            vec![
                Vec3::new(-1., -1., -0.5),
                Vec3::new(1., -1., -3.),
                Vec3::new(0., 1., -3.),
            ],
            vec![[0, 1, 2]],
        )
        .unwrap()
        .with_uvs(vec![Vec2::ZERO, Vec2::X, Vec2::Y])
        .unwrap();
        let tex = Texture::from_rgba8(
            2,
            2,
            vec![
                0, 0, 0, 255, 255, 0, 0, 255, 0, 255, 0, 255, 255, 255, 0, 255,
            ],
        )
        .unwrap();
        let material = Material {
            emission: Vec3::ONE,
            ..Default::default()
        };
        let maps = TextureSet {
            emission: Some(TextureMap::new(tex)),
            ..Default::default()
        };
        let mut scene = Scene::default();
        scene.lighting.lights.clear();
        scene.lighting.ambient = Vec3::ZERO;
        scene.push(Instance::new(mesh, material).with_textures(maps));
        let camera = Camera {
            eye: Vec3::ZERO,
            target: Vec3::NEG_Z,
            near: 1.,
            ..Default::default()
        };
        let mut frame = Frame::new(33, 33).unwrap();
        frame.enable_linear();
        Rasterizer::default().render(&scene, &camera, &mut frame);
        let center = 16 * 33 + 16;
        let expected = Vec3::Y * 0.5;
        assert!(frame.linear().unwrap()[center].abs_diff_eq(expected, 5e-4));
        PathTracer {
            samples: 1,
            bounces: 0,
            seed: 0,
        }
        .render(&scene, &camera, &mut frame);
        assert!(frame.linear().unwrap()[center].abs_diff_eq(expected, 1e-5));
    }

    #[test]
    fn normal_maps_use_world_tangents_and_mirrored_handedness() {
        let sample = |mesh: Mesh, transform: Mat4, scale: f32| {
            Instance::new(mesh, Material::default())
                .with_transform(transform)
                .with_textures(TextureSet {
                    normal: Some(solid([128, 255, 255])),
                    normal_scale: scale,
                    ..Default::default()
                })
                .surface(0, Vec3::X, Vec3::Z)
                .1
        };
        let mirrored = triangle()
            .with_uvs(vec![Vec2::ZERO, Vec2::X, -Vec2::Y])
            .unwrap();
        let authored = mirrored
            .clone()
            .with_tangents(vec![Vec4::new(1., 0., 0., -1.); 3])
            .unwrap();
        let transform = Mat4::from_scale(Vec3::new(-1., 2., 1.));
        let expected = Vec3::new(-1. / 255., -1., 1.).normalize();
        assert!(sample(mirrored, transform, 1.).abs_diff_eq(expected, 1e-6));
        assert!(sample(authored.clone(), transform, 1.).abs_diff_eq(expected, 1e-6));
        assert_eq!(sample(authored, transform, 0.), Vec3::Z);
        let collapsed = triangle().with_uvs(vec![Vec2::ZERO; 3]).unwrap();
        assert_eq!(sample(collapsed, transform, 1.), Vec3::Z);
    }
}
