//! Independent islands can overlap in every original channel. Give each
//! face its own tile, including a one-texel gutter for bilinear filtering.
use super::{Budget, Coordinates, ImportError, Invalid, Kind, Maps, Mesh, Sources, TextureMap};
use crate::texture::{Filter, Texture, Wrap};
use glam::{Mat2, Vec2, Vec3, Vec4};
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::Arc,
};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(in crate::import) struct Layout {
    cols: usize,
    tile: usize,
    width: usize,
    height: usize,
}

// A color and a linear data map of the same image have different filtering.
// Key on every input to resampling. Maps retains the source images throughout
// the bake, so their byte addresses give stable identities without hashing pixels.
#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct Plane {
    image: *const u8,
    set: u32,
    kind: Kind,
    transform: [u32; 6],
    sampler: [u8; 3],
}

impl Plane {
    fn new(set: u32, map: &TextureMap, kind: Kind) -> Self {
        Self {
            image: map.texture.rgba().as_ptr(),
            set,
            kind,
            transform: map.transform.to_cols_array().map(f32::to_bits),
            sampler: [map.wrap_u as u8, map.wrap_v as u8, map.filter as u8],
        }
    }
}

pub(super) fn bake(
    mesh: &Mesh,
    sources: &mut Sources,
    coords: &Coordinates<'_>,
    colors: Option<&[Vec4]>,
    images: &mut Maps<'_>,
    budget: &mut Budget,
) -> Result<Layout, ImportError> {
    let faces = mesh.indices().len();
    budget.bytes(faces, 3 * 52)?;
    let cols = faces.isqrt() + usize::from(faces.isqrt().pow(2) < faces);
    let rows = faces.div_ceil(cols);
    let mut span = 16f32;
    let mut paint = false;
    let mut planes = HashMap::new();
    // Each textured tile needs at least 5 × 5 RGBA8 pixels. Fail before
    // scanning every face for an arbitrarily large number of alternatives.
    let max_planes = images.available() / (5 * 5 * 4 * cols as u64 * rows as u64);
    // Plan once across every selectable material. Use the largest transformed
    // footprint and charge the image budget for unique output planes only.
    for source in sources.iter() {
        let mut maps = source.maps.as_deref().cloned().unwrap_or_default();
        paint |= colors.is_some() && maps.base_color.is_none();
        for (set, map, kind) in source.channels.bindings(&mut maps) {
            let Entry::Vacant(slot) = planes.entry(Plane::new(set, map, kind)) else {
                continue;
            };
            budget.bytes(1, size_of::<TextureMap>() + size_of::<Plane>() + 128)?;
            slot.insert(None::<TextureMap>);
            if planes.len() as u64 > max_planes {
                return Err(Invalid("glTF texture atlas budget exceeded"));
            }
            let tex = &map.texture;
            let size = Vec2::new(tex.width() as f32, tex.height() as f32);
            let uv = &coords[&set];
            for tri in mesh.indices() {
                let [a, b, c] = tri.map(|i| map.transform.transform_point2(uv[i as usize]) * size);
                let extent = (b - a).length().max((c - a).length());
                if !extent.is_finite() {
                    return Err(Invalid("glTF UV footprint exceeds texture range"));
                }
                span = span.max(extent * 2.);
            }
        }
    }

    // Flat CAD face colors need only one texel per triangle.
    let flat = planes.is_empty()
        && colors.is_some_and(|colors| {
            mesh.indices().iter().all(|tri| {
                let [a, b, c] = tri.map(|i| colors[i as usize]);
                a == b && b == c
            })
        });
    let count = planes.len() as u64 + u64::from(paint);
    let available = images.available();
    let fit = (available / (count * 4 * cols as u64 * rows as u64)).isqrt() as usize;
    let edge = 4096;
    let requested = if flat {
        1
    } else {
        (span.ceil() as usize).saturating_add(3)
    };
    let tile = requested.min(edge / cols).min(fit);
    if tile < if flat { 1 } else { 5 } {
        return Err(Invalid("glTF texture atlas budget exceeded"));
    }
    let layout = Layout {
        cols,
        tile,
        width: cols * tile,
        height: rows * tile,
    };
    images.reserve((layout.width * layout.height * 4) as u64 * count)?;
    let tint_only = paint
        .then(|| layout.resample(mesh, None, Kind::Base, colors))
        .transpose()?;
    for source in sources.iter_mut() {
        if source.maps.is_none() && tint_only.is_none() {
            continue;
        }
        let mut maps = source.maps.as_deref().cloned().unwrap_or_default();
        for (set, map, kind) in source.channels.bindings(&mut maps) {
            let result = planes.get_mut(&Plane::new(set, map, kind)).unwrap();
            if let Some(baked) = result {
                *map = baked.clone();
            } else {
                let tint = if kind == Kind::Base { colors } else { None };
                *map = layout.resample(mesh, Some((map, &coords[&set])), kind, tint)?;
                *result = Some(map.clone());
            }
        }
        if maps.base_color.is_none() {
            maps.base_color = tint_only.clone();
        }
        source.maps = Some(Arc::new(maps));
    }
    Ok(layout)
}

impl Layout {
    fn origin(self, face: usize) -> (usize, usize) {
        (face % self.cols * self.tile, face / self.cols * self.tile)
    }

    /// Reapply the fixed corner layout to the result of skinning/morphing.
    /// Deformation itself always runs in the original glTF vertex order.
    pub(in crate::import) fn expand(self, mesh: &Mesh) -> Result<Mesh, ImportError> {
        let faces = mesh.indices().len();
        let mut indices = Vec::with_capacity(faces);
        let mut points = Vec::with_capacity(faces * 3);
        let mut uvs = Vec::with_capacity(faces * 3);
        let mut normals = Vec::with_capacity(faces * 3);
        let mut tangents = Vec::with_capacity(faces * 3);
        let size = Vec2::new(self.width as f32, self.height as f32);
        for (face, tri) in mesh.indices().iter().enumerate() {
            let first = points.len() as u32;
            indices.push([first, first + 1, first + 2]);
            let (x, y) = self.origin(face);
            let inset = if self.tile == 1 { 0.5 } else { 1.5 };
            let origin = Vec2::new(x as f32 + inset, y as f32 + inset);
            let span = self.tile.saturating_sub(3) as f32;
            // glTF permits TANGENT only alongside NORMAL. Each atlas corner
            // already has a unique vertex, so explicit face normals keep flat
            // shading and allow the original tangent frame to survive export.
            normals.extend(
                mesh.normals()
                    .map(|ns| tri.map(|i| ns[i as usize]))
                    .unwrap_or_else(|| {
                        let [a, b, c] = tri.map(|i| mesh.positions()[i as usize]);
                        [(b - a).cross(c - a).try_normalize().unwrap_or(Vec3::Z); 3]
                    }),
            );
            tangents.extend(
                mesh.tangents()
                    .map(|ts| tri.map(|i| ts[i as usize]))
                    .unwrap_or_else(|| [atlas_tangent(mesh, *tri); 3]),
            );
            for (&index, corner) in tri.iter().zip([Vec2::ZERO, Vec2::X, Vec2::Y]) {
                let i = index as usize;
                points.push(mesh.positions()[i]);
                uvs.push((origin + span * corner) / size);
            }
        }
        Ok(Mesh::new(points, indices)?
            .with_uvs(uvs)?
            .with_tangents(tangents)?
            .with_normals(normals)?)
    }

    fn resample(
        self,
        mesh: &Mesh,
        source: Option<(&TextureMap, &[Vec2])>,
        kind: Kind,
        colors: Option<&[Vec4]>,
    ) -> Result<TextureMap, ImportError> {
        let mut pixels = vec![0u8; self.width * self.height * 4];
        let step = if self.tile == 1 {
            0.
        } else {
            1. / (self.tile - 3) as f32
        };
        for (face, tri) in mesh.indices().iter().enumerate() {
            let (x0, y0) = self.origin(face);
            let [a, b, c] = source.map_or([Vec2::ZERO; 3], |(_, uv)| tri.map(|i| uv[i as usize]));
            let tint = colors.map(|colors| tri.map(|i| colors[i as usize]));
            let normal_frame = if kind == Kind::Normal && mesh.tangents().is_none() {
                source.and_then(|(_, uv)| normal_frame(mesh, *tri, uv))
            } else {
                Some(Mat2::IDENTITY)
            };
            for y in 0..self.tile {
                let v = (y as f32 - 1.) * step;
                let row = ((y0 + y) * self.width + x0) * 4;
                for x in 0..self.tile {
                    let u = (x as f32 - 1.) * step;
                    // Extend the same affine interpolation into the gutter.
                    // The original map applies the per-use transform and wrap.
                    let p = a + (b - a) * u + (c - a) * v;
                    let srgb = matches!(kind, Kind::Base | Kind::Color);
                    let mut pixel = if let Some((map, _)) = source {
                        let color = if srgb {
                            map.sample_color(p)
                        } else if let Some(frame) = normal_frame {
                            let data = map.sample_data(p);
                            if frame == Mat2::IDENTITY {
                                data
                            } else {
                                let bias = Vec2::splat(0.5);
                                (frame * (data.truncate() - bias) + bias).extend(data.z)
                            }
                        } else {
                            Vec3::new(0.5, 0.5, 1.)
                        };
                        color.extend(map.sample_alpha(p))
                    } else {
                        Vec4::ONE
                    };
                    if let Some([s, t, r]) = tint {
                        pixel *= (s + (t - s) * u + (r - s) * v).clamp(Vec4::ZERO, Vec4::ONE);
                    }
                    if srgb {
                        pixel = pixel.truncate().map(encode).extend(pixel.w);
                    }
                    let out = pixel.to_array().map(|s| (255. * s + 0.5) as u8);
                    pixels[row + 4 * x..row + 4 * x + 4].copy_from_slice(&out);
                }
            }
        }
        let texture = Texture::from_rgba8(self.width as u32, self.height as u32, pixels)
            .map_err(|_| Invalid("invalid glTF atlas size"))?;
        Ok(TextureMap {
            filter: if self.tile == 1 {
                Filter::Nearest
            } else {
                source.map_or(Filter::Linear, |(m, _)| m.filter)
            },
            wrap_u: Wrap::Clamp,
            wrap_v: Wrap::Clamp,
            ..TextureMap::new(texture)
        })
    }
}

// The atlas UV axes are unrelated to the original tangent space. Retain a
// derivative-based tangent before replacing the normal map's UV stream.
fn basis(mesh: &Mesh, tri: [u32; 3], uv: &[Vec2]) -> Option<Vec4> {
    let [a, b, c] = tri.map(|i| uv[i as usize]);
    let x = b - a;
    let y = c - a;
    let det = x.perp_dot(y);
    if !det.is_finite() || det == 0. {
        return None;
    }
    let [p, q, r] = tri.map(|i| mesh.positions()[i as usize]);
    let t = ((q - p) * y.y - (r - p) * x.y) * det.signum();
    Some(t.try_normalize()?.extend(det.signum()))
}

fn atlas_tangent(mesh: &Mesh, tri: [u32; 3]) -> Vec4 {
    mesh.uvs()
        .and_then(|uv| basis(mesh, tri, uv))
        .unwrap_or_else(|| {
            let [a, b, _] = tri.map(|i| mesh.positions()[i as usize]);
            (b - a).try_normalize().unwrap_or(Vec3::X).extend(1.)
        })
}

// Without authored tangents glTF derives the tangent frame from the normal
// map's own UV channel. Rotate or reflect each alternative's XY components
// into the shared mesh tangent frame before quantizing the resampled texels.
fn normal_frame(mesh: &Mesh, tri: [u32; 3], uv: &[Vec2]) -> Option<Mat2> {
    let source = basis(mesh, tri, uv)?;
    let target = atlas_tangent(mesh, tri);
    if source == target {
        return Some(Mat2::IDENTITY);
    }
    let [a, b, c] = tri.map(|i| mesh.positions()[i as usize]);
    let n = (b - a).cross(c - a).try_normalize()?;
    let t = target.truncate();
    let b = n.cross(t) * target.w;
    let project = |axis: Vec3| Vec2::new(axis.dot(t), axis.dot(b));
    Some(Mat2::from_cols(
        project(source.truncate()),
        project(n.cross(source.truncate()) * source.w),
    ))
}

fn encode(x: f32) -> f32 {
    if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * crate::math::powf(x, 1. / 2.4) - 0.055
    }
}
