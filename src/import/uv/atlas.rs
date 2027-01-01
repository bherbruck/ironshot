//! Independent islands can overlap in every original channel. Give each
//! face its own tile, including a one-texel gutter for bilinear filtering.
use super::{
    Binding, Budget, Channels, Coordinates, ImportError, Invalid, Kind, Maps, Mesh, TextureMap,
    TextureSet,
};
use crate::texture::{Filter, Texture, Wrap};
use glam::{Vec2, Vec3, Vec4};
use std::sync::Arc;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(in crate::import) struct Layout {
    cols: usize,
    tile: usize,
    width: usize,
    height: usize,
}

pub(super) fn bake(
    mesh: &Mesh,
    channels: Channels,
    mut maps: TextureSet,
    coords: &Coordinates<'_>,
    colors: Option<&[Vec4]>,
    images: &mut Maps<'_>,
    budget: &mut Budget,
) -> Result<Binding, ImportError> {
    let faces = mesh.indices().len();
    budget.bytes(faces, 3 * 52)?;
    let cols = faces.isqrt() + usize::from(faces.isqrt().pow(2) < faces);
    let rows = faces.div_ceil(cols);
    let mut span = 16f32;
    let paint = colors.is_some() && maps.base_color.is_none();
    let mut count = u64::from(paint);
    for (set, map, _) in channels.bindings(&mut maps) {
        count += 1;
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

    // Bound both dimensions and total decoded bytes before allocating.
    // Flat CAD face colors need only one texel per triangle.
    let flat = maps.is_empty()
        && colors.is_some_and(|colors| {
            mesh.indices().iter().all(|tri| {
                let [a, b, c] = tri.map(|i| colors[i as usize]);
                a == b && b == c
            })
        });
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
    for (set, map, kind) in channels.bindings(&mut maps) {
        let tint = if kind == Kind::Base { colors } else { None };
        *map = layout.resample(mesh, Some((map, &coords[&set])), kind, tint)?;
    }
    if paint {
        maps.base_color = Some(layout.resample(mesh, None, Kind::Base, colors)?);
    }
    Ok(Binding {
        mesh: Arc::new(layout.expand(mesh)?),
        maps: Some(Arc::new(maps)),
        factor: Vec4::ONE,
        layout: Some(layout),
    })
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
        let mut normals = mesh.normals().map(|_| Vec::with_capacity(faces * 3));
        let mut tangents = Vec::with_capacity(faces * 3);
        let size = Vec2::new(self.width as f32, self.height as f32);
        for (face, tri) in mesh.indices().iter().enumerate() {
            let first = points.len() as u32;
            indices.push([first, first + 1, first + 2]);
            let (x, y) = self.origin(face);
            let inset = if self.tile == 1 { 0.5 } else { 1.5 };
            let origin = Vec2::new(x as f32 + inset, y as f32 + inset);
            let span = self.tile.saturating_sub(3) as f32;
            let tangent = if mesh.tangents().is_none() {
                basis(mesh, *tri)
            } else {
                None
            };
            for (&index, corner) in tri.iter().zip([Vec2::ZERO, Vec2::X, Vec2::Y]) {
                let i = index as usize;
                points.push(mesh.positions()[i]);
                uvs.push((origin + span * corner) / size);
                if let (Some(src), Some(dst)) = (mesh.normals(), &mut normals) {
                    dst.push(src[i]);
                }
                tangents.push(
                    mesh.tangents()
                        .map(|ts| ts[i])
                        .or(tangent)
                        .unwrap_or(Vec4::new(1., 0., 0., 1.)),
                );
            }
        }
        let mut result = Mesh::new(points, indices)?
            .with_uvs(uvs)?
            .with_tangents(tangents)?;
        if let Some(ns) = normals {
            result = result.with_normals(ns)?;
        }
        Ok(result)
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
            let neutral =
                kind == Kind::Normal && mesh.tangents().is_none() && basis(mesh, *tri).is_none();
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
                        let color = if neutral {
                            Vec3::new(0.5, 0.5, 1.)
                        } else if srgb {
                            map.sample_color(p)
                        } else {
                            map.sample_data(p)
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
fn basis(mesh: &Mesh, tri: [u32; 3]) -> Option<Vec4> {
    let uv = mesh.uvs()?;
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

fn encode(x: f32) -> f32 {
    if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * crate::math::powf(x, 1. / 2.4) - 0.055
    }
}
