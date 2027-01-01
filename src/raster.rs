//! Two-sided CPU preview rendering with a deterministic depth and picking pass.
//!
//! Faces are clipped before perspective division. Each horizontal band owns
//! its rows and visits faces in scene order, so a depth tie always preserves
//! the first fragment, independent of the Rayon pool size.
//!
//! The preview samples the pixel center and evaluates direct lighting and
//! ambient fill without tracing shadows. Use [`crate::PathTracer`] for
//! occlusion, indirect lighting or a finite aperture.

mod clip;

use crate::{Camera, Frame, Instance, Scene};
use clip::{Vertex, clip};
use glam::{I64Vec2, I64Vec3, Mat3, Mat4, Vec2, Vec3};
use rayon::prelude::*;

const ROWS: usize = 16;
const SUBPIXEL: i64 = 256;

/// Reusable CPU rasterizer. Keep one per viewport to reuse scratch space
/// between frames, even when the scene or the camera changes.
#[derive(Default)]
pub struct Rasterizer {
    vertices: Vec<Vertex>,
    triangles: Vec<Triangle>,
    bands: Vec<Band>,
}

#[derive(Default)]
struct Band {
    indices: Vec<usize>,
    hits: Vec<Hit>,
}

#[derive(Clone, Copy, Default)]
struct Hit {
    triangle: usize,
    u: f32,
    v: f32,
}

struct Triangle {
    source: usize,
    barycentric: Mat3,
    instance: usize,
    begin: [usize; 2],
    end: [usize; 2],
    origin: I64Vec3,
    step_x: I64Vec3,
    step_y: I64Vec3,
    bias: I64Vec3,
    inv_area: f32,
    z: Vec3,
    geometric: Vec3,
    normals: Mat3,
    views: Mat3,
}

impl Rasterizer {
    /// Replace every color, depth and object ID in `frame`. The frame's
    /// aspect ratio controls the camera projection. Both windings are visible.
    /// Validate externally supplied data with [`Scene::validate`] and
    /// [`Camera::is_valid`] before rendering.
    pub fn render(&mut self, scene: &Scene, camera: &Camera, frame: &mut Frame) {
        let (width, height) = (frame.width, frame.height);
        let size = Vec2::new(width as f32, height as f32);
        let vp = camera.view_projection(size.x / size.y);
        self.triangles.clear();
        self.bands.resize_with(height.div_ceil(ROWS), Band::default);
        for band in &mut self.bands {
            band.indices.clear();
        }
        for (index, instance) in scene.instances.iter().enumerate() {
            if instance.visible {
                self.submit(index, instance, vp, camera, size);
            }
        }

        // Visibility first: nested parts cost depth tests, but only the
        // nearest surface at each pixel pays for material evaluation.
        let stride = width * ROWS;
        let background = scene.lighting.rgba(scene.lighting.background);
        // The optional linear buffer is empty for normal viewport renders.
        // Supply an empty slice per band in that case, without allocating.
        let padding = if frame.linear.is_empty() {
            self.bands.len()
        } else {
            0
        };
        let linear = frame
            .linear
            .par_chunks_mut(stride)
            .chain((0..padding).into_par_iter().map(|_| &mut [][..]));
        (
            &mut self.bands,
            frame.depth.par_chunks_mut(stride),
            frame.ids.par_chunks_mut(stride),
            frame.faces.par_chunks_mut(stride),
            frame.rgba.par_chunks_mut(stride * 4),
            linear,
        )
            .into_par_iter()
            .enumerate()
            .for_each(|(i, (band, depth, ids, faces, rgba, linear))| {
                depth.fill(f32::INFINITY);
                band.hits.resize(depth.len(), Hit::default());
                for &index in &band.indices {
                    self.triangles[index].cover(index, i * ROWS, width, depth, &mut band.hits);
                }
                let (colors, _) = rgba.as_chunks_mut::<4>();
                for (pixel, color) in colors.iter_mut().enumerate() {
                    let rgb = if depth[pixel].is_infinite() {
                        ids[pixel] = 0;
                        faces[pixel] = 0;
                        *color = background;
                        scene.lighting.background
                    } else {
                        let hit = band.hits[pixel];
                        let tri = &self.triangles[hit.triangle];
                        let instance = &scene.instances[tri.instance];
                        let (normal, view) = tri.surface(hit.u, hit.v);
                        let lighting = &scene.lighting;
                        let distant = lighting.areas.is_empty() && lighting.punctual.is_empty();
                        let rgb = if instance.textures.is_none() && distant {
                            lighting.shade(&instance.material, normal, view)
                        } else {
                            let w = tri.barycentric * Vec3::new(1. - hit.u - hit.v, hit.u, hit.v);
                            let w = w / w.element_sum();
                            let (mat, n) = instance.surface(tri.source, w, normal);
                            if distant {
                                lighting.shade(&mat, n, view)
                            } else {
                                let points = instance.mesh.indices()[tri.source]
                                    .map(|j| instance.mesh.positions()[j as usize]);
                                let p = instance.transform.transform_point3(
                                    Mat3::from_cols(points[0], points[1], points[2]) * w,
                                );
                                lighting.shade_at(&mat, p, n, view)
                            }
                        };
                        *color = scene.lighting.rgba(rgb);
                        ids[pixel] = instance.id;
                        faces[pixel] = instance.mesh.face(tri.source);
                        rgb
                    };
                    if let Some(output) = linear.get_mut(pixel) {
                        *output = rgb;
                    }
                }
            });
    }

    fn submit(&mut self, index: usize, instance: &Instance, vp: Mat4, camera: &Camera, size: Vec2) {
        let mesh = &instance.mesh;
        let transform = instance.transform;
        if mesh.positions().len() > 8 && clip::outside(mesh.bounds(), transform, vp) {
            return;
        }
        let normals = mesh.normals();
        let normal_matrix = normals.map(|_| Mat3::from_mat4(transform).inverse().transpose());
        self.vertices.clear();
        self.vertices
            .extend(mesh.positions().iter().enumerate().map(|(i, &p)| {
                let world = transform.transform_point3(p);
                let normal = match (normals, normal_matrix) {
                    // Normalize after interpolation. Per-vertex normalization
                    // would bias the blend under a nonuniform instance scale.
                    (Some(ns), Some(matrix)) => matrix * ns[i],
                    _ => Vec3::ZERO,
                };
                Vertex {
                    world,
                    normal,
                    barycentric: Vec3::ZERO,
                    clip: vp * world.extend(1.),
                }
            }));
        for (source, indices) in mesh.indices().iter().enumerate() {
            let mut face = indices.map(|i| self.vertices[i as usize]);
            for (vertex, weight) in face.iter_mut().zip([Vec3::X, Vec3::Y, Vec3::Z]) {
                vertex.barycentric = weight;
            }
            if !face.iter().all(|v| v.clip.is_finite()) {
                continue;
            }
            clip(face, |vertices| {
                if let Some(triangle) = Triangle::project(vertices, index, source, camera, size) {
                    let first = triangle.begin[1] / ROWS;
                    let last = (triangle.end[1] - 1) / ROWS;
                    for band in &mut self.bands[first..=last] {
                        band.indices.push(self.triangles.len());
                    }
                    self.triangles.push(triangle);
                }
            });
        }
    }
}

impl Triangle {
    fn project(
        mut face: [Vertex; 3],
        instance: usize,
        source: usize,
        camera: &Camera,
        size: Vec2,
    ) -> Option<Self> {
        if face.iter().any(|v| v.clip.w <= 0.) {
            return None;
        }
        let mut points = face.map(|v| {
            let ndc = v.clip.truncate().truncate() / v.clip.w;
            let screen = Vec2::new(1. + ndc.x, 1. - ndc.y) * 0.5 * size;
            (screen.clamp(Vec2::ZERO, size) * SUBPIXEL as f32)
                .round()
                .as_i64vec2()
        });
        let [a, b, c] = points;
        let signed_area = (b - a).perp_dot(c - a);
        if signed_area == 0 {
            return None;
        }
        if signed_area < 0 {
            points.swap(1, 2);
            face.swap(1, 2);
        }

        // Coverage uses exact integer edge tests on an 8-bit subpixel
        // grid. Only the top or left edge owns an on-edge pixel center.
        // Reject subpixel triangles when their box contains no pixel center.
        let begin = ((a.min(b).min(c) + I64Vec2::splat(SUBPIXEL / 2 - 1)) / SUBPIXEL)
            .to_array()
            .map(|i| i as usize);
        let end = ((a.max(b).max(c) + I64Vec2::splat(SUBPIXEL / 2)) / SUBPIXEL)
            .to_array()
            .map(|i| i as usize);
        if begin[0] >= end[0] || begin[1] >= end[1] {
            return None;
        }
        let [p, q, r] = points;
        let edges = [r - q, p - r, q - p];
        let step_x = I64Vec3::from_array(edges.map(|d| -d.y * SUBPIXEL));
        let step_y = I64Vec3::from_array(edges.map(|d| d.x * SUBPIXEL));
        let bias = I64Vec3::from_array(edges.map(|d| {
            if d.y < 0 || (d.y == 0 && d.x > 0) {
                0
            } else {
                -1
            }
        }));
        let center = I64Vec2::splat(SUBPIXEL / 2);
        let origin = I64Vec3::new(
            edges[0].perp_dot(center - q),
            edges[1].perp_dot(center - r),
            edges[2].perp_dot(center - p),
        );

        let z = Vec3::from_array(face.map(|v| v.clip.z / v.clip.w));
        let [n0, n1, n2] = face.map(|v| v.normal / v.clip.w);
        let [v0, v1, v2] = if camera.is_orthographic() {
            [-camera.forward(); 3]
        } else {
            face.map(|v| (camera.eye - v.world) / v.clip.w)
        };
        let [a, b, c] = face.map(|v| v.world);
        let mut geometric = (b - a).cross(c - a).normalize_or_zero();
        if geometric.dot(v0) < 0. {
            geometric = -geometric;
        }

        Some(Self {
            source,
            barycentric: Mat3::from_cols(
                face[0].barycentric / face[0].clip.w,
                face[1].barycentric / face[1].clip.w,
                face[2].barycentric / face[2].clip.w,
            ),
            instance,
            begin,
            end,
            origin,
            step_x,
            step_y,
            bias,
            inv_area: 1. / signed_area.abs() as f32,
            z,
            geometric,
            normals: Mat3::from_cols(n0, n1, n2),
            views: Mat3::from_cols(v0, v1, v2),
        })
    }

    fn cover(&self, index: usize, top: usize, width: usize, depth: &mut [f32], hits: &mut [Hit]) {
        let [left, first] = self.begin;
        let [right, last] = self.end;
        let dz_u = self.z.y - self.z.x;
        let dz_v = self.z.z - self.z.x;
        let start = self.origin + self.step_x * left as i64;
        for y in first.max(top)..last.min(top + ROWS) {
            let row = (y - top) * width;
            let range = row + left..row + right;
            let mut edge = start + self.step_y * y as i64;
            for (z, hit) in depth[range.clone()].iter_mut().zip(&mut hits[range]) {
                let inside = edge + self.bias;
                if inside.x | inside.y | inside.z >= 0 {
                    let u = edge.y as f32 * self.inv_area;
                    let v = edge.z as f32 * self.inv_area;
                    // z/w is affine in screen space. Difference form keeps
                    // coplanar, constant-depth spans exactly constant.
                    let candidate = (self.z.x + u * dz_u + v * dz_v).clamp(0., 1.);
                    if candidate < *z {
                        *z = candidate;
                        *hit = Hit {
                            triangle: index,
                            u,
                            v,
                        };
                    }
                }
                edge += self.step_x;
            }
        }
    }

    fn surface(&self, u: f32, v: f32) -> (Vec3, Vec3) {
        // Interpolate attributes divided by w. The common 1/w scale
        // cancels when normalizing each direction.
        let weights = Vec3::new(1. - u - v, u, v);
        let mut normal = (self.normals * weights).normalize_or_zero();
        let view = (self.views * weights).normalize_or_zero();
        if normal.dot(self.geometric) < 0. {
            normal = -normal;
        }
        // Flat-shaded meshes carry zero vertex normals. Use the same face
        // normal fallback as the path tracer at smooth silhouettes.
        if normal.dot(view) <= 0. {
            normal = self.geometric;
        }
        (normal, view)
    }
}

#[cfg(test)]
mod tests;
