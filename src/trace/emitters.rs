//! Two-sided mesh lights. A single power distribution spans all visible
//! emitting triangles. Texture estimates affect variance only: both MIS
//! strategies query exactly the same piecewise-constant area density.

use super::bvh::Hit;
use crate::{Instance, Scene};
use glam::{Vec2, Vec3};

#[derive(Default)]
pub(super) struct Emitters {
    // Both the key and first cell increase monotonically.
    faces: Vec<Face>,
    cdf: Vec<f64>,
}

struct Face {
    key: (usize, usize),
    first: usize,
    side: usize,
    area: f32,
}

pub(super) struct LightSample {
    pub key: (usize, usize),
    pub direction: Vec3,
    pub distance: f32,
    pub radiance: Vec3,
    pub pdf: f32,
}

/// A radiance sample on a world-space triangle, before a direction
/// has been chosen. Forward photon transport needs an area density.
pub(super) struct Point {
    pub key: (usize, usize),
    pub position: Vec3,
    pub normal: Vec3,
    pub radiance: Vec3,
    pub area_pdf: f64,
}

// Split the square on its diagonal, mapping each half affinely to
// half of the triangle. The Jacobian is constant on both sides.
fn barycentric(uv: Vec2) -> Vec3 {
    let (b, c) = if uv.x < uv.y {
        (0.5 * uv.x, uv.y - 0.5 * uv.x)
    } else {
        (uv.x - 0.5 * uv.y, 0.5 * uv.y)
    };
    Vec3::new(1.0 - uv.max_element(), b, c)
}

impl Face {
    fn weights(&self, cell: usize, jitter: Vec2) -> Vec3 {
        let i = cell - self.first;
        let corner = Vec2::new((i % self.side) as f32, (i / self.side) as f32);
        barycentric((corner + jitter) / self.side as f32)
    }

    fn index(&self, w: Vec3) -> usize {
        if self.side == 1 {
            return self.first;
        }
        let bin = |u: f32| ((u * self.side as f32) as usize).min(self.side - 1);
        let (b, c) = (w.y, w.z);
        let (u, v) = if b < c {
            (2.0 * b, b + c)
        } else {
            (b + c, 2.0 * c)
        };
        self.first + bin(v) * self.side + bin(u)
    }
}

pub(super) fn luminance(rgb: Vec3) -> f64 {
    f64::from(rgb.x) * 0.2126 + f64::from(rgb.y) * 0.7152 + f64::from(rgb.z) * 0.0722
}

fn emission(instance: &Instance, face: usize, weights: Vec3) -> Vec3 {
    // Explicit light and photon samples represent a patch of area.
    // A path hitting that patch instead selects coverage stochastically,
    // so its accepted hit still uses the unmodified surface radiance.
    let base = instance.material.emission * instance.coverage(face, weights);
    let Some(map) = instance
        .textures
        .as_ref()
        .and_then(|set| set.emission.as_ref())
    else {
        return base;
    };
    let Some(uvs) = instance.mesh.uvs() else {
        return base;
    };
    let [a, b, c] = instance.mesh.indices()[face].map(|i| uvs[i as usize]);
    base * map.sample_color(a * weights.x + b * weights.y + c * weights.z)
}

// Transform the edges as vectors. Subtracting two translated world-space
// positions can erase small emitters far from the assembly origin.
fn triangle(instance: &Instance, face: usize) -> (Vec3, Vec3, Vec3) {
    let [a, b, c] = instance.mesh.indices()[face].map(|i| instance.mesh.positions()[i as usize]);
    let transform = instance.transform;
    (
        transform.transform_point3(a),
        transform.transform_vector3(b - a),
        transform.transform_vector3(c - a),
    )
}

impl Emitters {
    pub fn new(scene: &Scene) -> Self {
        let mut result = Self::default();
        let emitting = scene.instances.iter().enumerate().filter(|(_, i)| {
            i.visible && i.material.emission.max_element() > 0.0 && i.material.coverage(1.0) > 0.0
        });
        let textured = |i: &Instance| {
            i.mesh.uvs().is_some()
                && i.textures.as_ref().is_some_and(|t| {
                    t.emission.is_some()
                        || (i.material.alpha_mode != crate::AlphaMode::Opaque
                            && t.base_color.is_some())
                })
        };
        // Limit the extra CDF storage for maps to roughly 2 MiB per scene.
        // Very dense meshes fall back to a single estimate per triangle.
        let mapped_faces: usize = emitting
            .clone()
            .filter(|(_, i)| textured(i))
            .map(|(_, i)| i.mesh.indices().len())
            .sum();
        let side = (262_144 / mapped_faces.max(1)).isqrt().clamp(1, 32);
        let mut total = 0.0;
        for (index, instance) in emitting {
            let mapped = textured(instance);
            let side = if mapped { side } else { 1 };
            let base =
                luminance(instance.material.emission) * f64::from(instance.material.coverage(1.0));
            for face in 0..instance.mesh.indices().len() {
                let (_, ab, ac) = triangle(instance, face);
                let area = ab.cross(ac).length() * 0.5;
                if !area.is_normal() {
                    continue;
                }
                let first = result.cdf.len();
                let light = Face {
                    key: (index, face),
                    first,
                    side,
                    area,
                };
                let cells = side * side;
                let cell_area = f64::from(area) / cells as f64;
                for cell in first..first + cells {
                    let power = if mapped {
                        let w = light.weights(cell, Vec2::splat(0.5));
                        // A dark cell center must not exclude a bright subpixel.
                        luminance(emission(instance, face, w)).max(0.001 * base)
                    } else {
                        base
                    };
                    total += cell_area * power;
                    result.cdf.push(total);
                }
                result.faces.push(light);
            }
        }
        result
    }

    pub fn is_empty(&self) -> bool {
        self.faces.is_empty()
    }

    pub fn power(&self) -> f64 {
        self.cdf.last().copied().unwrap_or_default()
    }

    fn area_pdf(&self, face: &Face, cell: usize) -> f64 {
        let lo = if cell == 0 { 0.0 } else { self.cdf[cell - 1] };
        let probability = (self.cdf[cell] - lo) / self.power();
        probability * (face.side * face.side) as f64 / f64::from(face.area)
    }

    /// Evaluate the light proposal for a path that arrived via BSDF sampling.
    pub fn pdf(&self, hit: &Hit, dir: Vec3) -> f32 {
        let Ok(index) = self
            .faces
            .binary_search_by_key(&(hit.instance, hit.face), |light| light.key)
        else {
            return 0.0;
        };
        let face = &self.faces[index];
        solid_angle_pdf(
            self.area_pdf(face, face.index(hit.weights)),
            hit.distance,
            hit.normal.dot(dir).abs(),
        )
    }

    pub fn point(&self, scene: &Scene, origin: Vec3, choice: f32, jitter: Vec2) -> Option<Point> {
        let mass = f64::from(choice) * self.cdf.last()?;
        let cell = self.cdf.partition_point(|&x| x <= mass);
        let f = &self.faces[self.faces.partition_point(|face| face.first <= cell) - 1];
        let (index, face) = f.key;
        let instance = &scene.instances[index];
        let (a, ab, ac) = triangle(instance, face);
        let weights = f.weights(cell, jitter);
        Some(Point {
            key: f.key,
            position: (a - origin) + ab * weights.y + ac * weights.z,
            normal: ab.cross(ac) / (2.0 * f.area),
            radiance: emission(instance, face, weights),
            area_pdf: self.area_pdf(f, cell),
        })
    }

    pub fn sample(
        &self,
        scene: &Scene,
        origin: Vec3,
        choice: f32,
        jitter: Vec2,
    ) -> Option<LightSample> {
        let point = self.point(scene, origin, choice, jitter)?;
        let delta = point.position;
        let distance = delta.length();
        if !distance.is_normal() {
            return None;
        }
        let direction = delta / distance;
        let cosine = point.normal.dot(direction).abs();
        let pdf = solid_angle_pdf(point.area_pdf, distance, cosine);
        let radiance = point.radiance;
        (pdf > 0.0 && pdf.is_finite() && radiance.max_element() > 0.0).then_some(LightSample {
            key: point.key,
            direction,
            distance,
            radiance,
            pdf,
        })
    }
}

fn solid_angle_pdf(area_pdf: f64, distance: f32, cosine: f32) -> f32 {
    if cosine <= 0.0 {
        return 0.0;
    }
    (area_pdf * f64::from(distance).powi(2) / f64::from(cosine)) as f32
}
