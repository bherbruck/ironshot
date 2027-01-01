//! Two-sided CPU preview rendering with a deterministic depth and picking pass.
//!
//! Faces are clipped before perspective division. Each horizontal band owns
//! its rows. Translucent layers are depth-sorted at each pixel, with
//! scene order breaking ties independently of the Rayon pool size.
//!
//! The preview samples the pixel center and evaluates direct lighting and
//! ambient fill without tracing shadows. Use [`crate::PathTracer`] for
//! occlusion, indirect lighting or a finite aperture.

mod clip;
mod layers;

use crate::{AlphaMode, Camera, Frame, FramePlanes, Instance, Scene};
use clip::{Vertex, clip};
use glam::{I64Vec2, I64Vec3, Mat3, Mat4, Vec2, Vec3};
use layers::Layers;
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
    masks: Vec<usize>,
    blends: Vec<usize>,
    hits: Vec<Hit>,
}

struct Pass<'a> {
    scene: &'a Scene,
    triangles: &'a [Triangle],
    backdrop: Option<Vec3>,
    background: [u8; 4],
    resume: bool,
}

#[derive(Clone, Copy)]
struct Window {
    top: usize,
    width: usize,
    rows: usize,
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
    /// The nearest fragment with positive coverage supplies the depth and
    /// pick. Blended color includes the scene backdrop and has opaque alpha.
    /// Validate externally supplied data with [`Scene::validate`] and
    /// [`Camera::is_valid`] before rendering.
    pub fn render(&mut self, scene: &Scene, camera: &Camera, frame: &mut Frame) {
        self.draw(scene, camera, frame, Some(scene.lighting.background));
    }

    /// Render against transparent black. RGBA contains straight (unassociated)
    /// sRGB and linear coverage. [`Frame::linear`] contains straight scene-linear
    /// RGB when enabled. Empty pixels have zero color and alpha. Lighting,
    /// including reflections, uses the same environment as [`Self::render`].
    pub fn render_transparent(&mut self, scene: &Scene, camera: &Camera, frame: &mut Frame) {
        self.draw(scene, camera, frame, None);
    }

    fn draw(&mut self, scene: &Scene, camera: &Camera, frame: &mut Frame, backdrop: Option<Vec3>) {
        let (width, height) = (frame.width, frame.height);
        let size = Vec2::new(width as f32, height as f32);
        let vp = camera.view_projection(size.x / size.y);
        self.triangles.clear();
        self.bands.resize_with(height.div_ceil(ROWS), Band::default);
        for band in &mut self.bands {
            band.indices.clear();
            band.masks.clear();
            band.blends.clear();
        }
        // Opaque depth is associative in submission order. Resolve large
        // draws in bounded batches, retaining the winning pixels and picks.
        // Alpha layers require all their fragments for the final sort.
        let opaque = scene
            .instances
            .iter()
            .all(|i| !i.visible || matches!(i.material.alpha_mode, AlphaMode::Opaque));
        let mut resume = false;
        let mut flush = |raster: &mut Self| {
            raster.resolve(scene, frame, backdrop, resume);
            resume = true;
            raster.triangles.clear();
            for band in &mut raster.bands {
                band.indices.clear();
            }
        };
        for (index, instance) in scene.instances.iter().enumerate() {
            if instance.visible {
                self.submit(index, instance, vp, camera, size, |raster| {
                    if opaque && raster.triangles.len() >= 131_072 {
                        flush(raster);
                    }
                });
            }
        }
        if !resume || !self.triangles.is_empty() {
            self.resolve(scene, frame, backdrop, resume);
        }
    }

    fn resolve(&mut self, scene: &Scene, frame: &mut Frame, backdrop: Option<Vec3>, resume: bool) {
        let width = frame.width;
        // Establish opaque visibility before allocating blended fragments.
        let stride = width * ROWS;
        let background = backdrop.map_or([0; 4], |rgb| scene.lighting.rgba(rgb));
        let pass = Pass {
            scene,
            triangles: &self.triangles,
            backdrop,
            background,
            resume,
        };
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
            .for_each_init(
                Layers::default,
                |layers, (i, (band, depth, ids, faces, rgba, linear))| {
                    let frame = FramePlanes {
                        depth,
                        ids,
                        faces,
                        rgba,
                        linear: (!linear.is_empty()).then_some(linear),
                    };
                    let window = Window {
                        top: i * ROWS,
                        width,
                        rows: ROWS,
                    };
                    band.render(&pass, window, frame, layers);
                },
            );
    }

    fn submit(
        &mut self,
        index: usize,
        instance: &Instance,
        vp: Mat4,
        camera: &Camera,
        size: Vec2,
        mut checkpoint: impl FnMut(&mut Self),
    ) {
        let mut mode = instance.material.alpha_mode;
        if !matches!(mode, AlphaMode::Opaque) {
            let maximum = instance.material.coverage(1.);
            if maximum == 0. {
                return;
            }
            if maximum == 1.
                && instance
                    .textures
                    .as_ref()
                    .is_none_or(|t| t.base_color.is_none())
            {
                mode = AlphaMode::Opaque;
            }
        }
        let mesh = &instance.mesh;
        let transform = instance.transform;
        if mesh.positions().len() > 8 && clip::outside(mesh.bounds(), transform, vp) {
            return;
        }
        let normals = mesh.normals();
        let normal_matrix = normals.map(|_| Mat3::from_mat4(transform).inverse().transpose());
        self.vertices.clear();
        let project = |i: usize| {
            let p = mesh.positions()[i];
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
        };
        // Large STL soups have no vertex reuse. Transform on demand to
        // avoid a second mesh-sized temporary allocation.
        if mesh.positions().len() <= 524_288 {
            self.vertices
                .extend((0..mesh.positions().len()).map(project));
        }
        for (source, indices) in mesh.indices().iter().enumerate() {
            let mut face = if self.vertices.is_empty() {
                indices.map(|i| project(i as usize))
            } else {
                indices.map(|i| self.vertices[i as usize])
            };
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
                        let list = match mode {
                            AlphaMode::Opaque => &mut band.indices,
                            AlphaMode::Mask { .. } => &mut band.masks,
                            AlphaMode::Blend => &mut band.blends,
                        };
                        list.push(self.triangles.len());
                    }
                    self.triangles.push(triangle);
                }
            });
            checkpoint(self);
        }
    }
}

impl Band {
    fn render(
        &mut self,
        pass: &Pass<'_>,
        window: Window,
        mut frame: FramePlanes<'_>,
        layers: &mut Layers,
    ) {
        self.hits.resize(frame.depth.len(), Hit::default());
        if pass.resume {
            self.hits.fill(Hit {
                triangle: usize::MAX,
                ..Hit::default()
            });
        } else {
            frame.depth.fill(f32::INFINITY);
        }
        for &index in &self.indices {
            pass.triangles[index].cover::<false>(
                index,
                window,
                frame.depth,
                &mut self.hits,
                |_, _, _| true,
            );
        }
        for &index in &self.masks {
            let tri = &pass.triangles[index];
            let instance = &pass.scene.instances[tri.instance];
            tri.cover::<true>(index, window, frame.depth, &mut self.hits, |_, _, hit| {
                instance.coverage(tri.source, tri.weights(hit)) > 0.
            });
        }
        if self.blends.is_empty() {
            pass.write(frame, &self.hits, None);
            return;
        }

        // Reduce the strip height when many surfaces overlap. Every strip
        // sees every layer, and the scratch storage is reused immediately.
        let rows = layers::strip_rows(&self.blends, pass.triangles);
        let stride = rows * window.width;
        for start in (0..frame.depth.len()).step_by(stride) {
            let end = (start + stride).min(frame.depth.len());
            let window = Window {
                top: window.top + start / window.width,
                rows: (end - start) / window.width,
                ..window
            };
            let strip = FramePlanes {
                depth: &mut frame.depth[start..end],
                ids: &mut frame.ids[start..end],
                faces: &mut frame.faces[start..end],
                rgba: &mut frame.rgba[start * 4..end * 4],
                linear: frame.linear.as_deref_mut().map(|m| &mut m[start..end]),
            };
            let hits = &mut self.hits[start..end];
            layers.gather(&self.blends, pass, window, strip.depth, hits);
            pass.write(strip, hits, Some(layers));
        }
    }
}

impl Pass<'_> {
    fn write(&self, frame: FramePlanes<'_>, hits: &[Hit], mut layers: Option<&mut Layers>) {
        let FramePlanes {
            depth,
            ids,
            faces,
            rgba,
            linear,
        } = frame;
        let linear = linear.unwrap_or_default();
        let (colors, _) = rgba.as_chunks_mut::<4>();
        for (pixel, color) in colors.iter_mut().enumerate() {
            if self.resume && hits[pixel].triangle == usize::MAX {
                continue;
            }
            let (hit, rgb, alpha) =
                if let Some(stack) = layers.as_deref_mut().filter(|s| s.has(pixel)) {
                    let base = depth[pixel].is_finite().then_some(hits[pixel]);
                    let result = stack.resolve(pixel, self, base);
                    depth[pixel] = result.depth;
                    (result.hit, result.rgb, result.alpha)
                } else if depth[pixel].is_finite() {
                    let hit = hits[pixel];
                    (hit, hit.shade(self), 255)
                } else {
                    ids[pixel] = 0;
                    faces[pixel] = 0;
                    *color = self.background;
                    if let Some(output) = linear.get_mut(pixel) {
                        *output = self.backdrop.unwrap_or(Vec3::ZERO);
                    }
                    continue;
                };
            let tri = &self.triangles[hit.triangle];
            let instance = &self.scene.instances[tri.instance];
            *color = self.scene.lighting.rgba(rgb);
            color[3] = alpha;
            ids[pixel] = instance.id;
            faces[pixel] = instance.mesh.face(tri.source);
            if let Some(output) = linear.get_mut(pixel) {
                *output = rgb;
            }
        }
    }
}

impl Hit {
    fn shade(self, pass: &Pass<'_>) -> Vec3 {
        let scene = pass.scene;
        let tri = &pass.triangles[self.triangle];
        let instance = &scene.instances[tri.instance];
        let (normal, view) = tri.surface(self.u, self.v);
        let lighting = &scene.lighting;
        let distant = lighting.areas.is_empty() && lighting.punctual.is_empty();
        if instance.textures.is_none() && distant {
            return lighting.shade(&instance.material, normal, view);
        }
        let w = tri.weights(self);
        let (mat, n) = instance.surface(tri.source, w, normal);
        if distant {
            lighting.shade(&mat, n, view)
        } else {
            let points =
                instance.mesh.indices()[tri.source].map(|j| instance.mesh.positions()[j as usize]);
            let p = instance
                .transform
                .transform_point3(Mat3::from_cols(points[0], points[1], points[2]) * w);
            lighting.shade_at(&mat, p, n, view)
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

    // Later passes can encounter an earlier triangle at equal depth. The
    // opaque pass is already ordered, so its inner loop only needs a strict
    // depth test. A false return leaves the depth buffer untouched.
    fn cover<const TIES: bool>(
        &self,
        index: usize,
        window: Window,
        depth: &mut [f32],
        hits: &mut [Hit],
        mut write: impl FnMut(usize, f32, Hit) -> bool,
    ) {
        let [left, first] = self.begin;
        let [right, last] = self.end;
        let dz_u = self.z.y - self.z.x;
        let dz_v = self.z.z - self.z.x;
        let start = self.origin + self.step_x * left as i64;
        let Window { top, width, rows } = window;
        for y in first.max(top)..last.min(top + rows) {
            let row = (y - top) * width;
            let range = row + left..row + right;
            let mut edge = start + self.step_y * y as i64;
            for (x, (z, hit)) in depth[range.clone()]
                .iter_mut()
                .zip(&mut hits[range])
                .enumerate()
            {
                let inside = edge + self.bias;
                if inside.x | inside.y | inside.z >= 0 {
                    let u = edge.y as f32 * self.inv_area;
                    let v = edge.z as f32 * self.inv_area;
                    // z/w is affine in screen space. Difference form keeps
                    // coplanar, constant-depth spans exactly constant.
                    let candidate = (self.z.x + u * dz_u + v * dz_v).clamp(0., 1.);
                    if candidate < *z || (TIES && candidate == *z && index < hit.triangle) {
                        let next = Hit {
                            triangle: index,
                            u,
                            v,
                        };
                        if write(row + left + x, candidate, next) {
                            *z = candidate;
                            *hit = next;
                        }
                    }
                }
                edge += self.step_x;
            }
        }
    }

    fn weights(&self, hit: Hit) -> Vec3 {
        let w = self.barycentric * Vec3::new(1. - hit.u - hit.v, hit.u, hit.v);
        w / w.element_sum()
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
