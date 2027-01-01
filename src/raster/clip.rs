use glam::{Mat4, Vec3, Vec4};

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Vertex {
    pub clip: Vec4,
    pub world: Vec3,
    pub normal: Vec3,
    pub barycentric: Vec3,
}

impl Vertex {
    fn distance(self, plane: usize) -> f32 {
        let p = self.clip;
        match plane {
            0 => p.z,
            1 => p.w - p.z,
            2 => p.w + p.x,
            3 => p.w - p.x,
            4 => p.w + p.y,
            _ => p.w - p.y,
        }
    }

    fn outcode(self) -> u8 {
        (0..6).fold(0, |mask, i| mask | (u8::from(self.distance(i) < 0.) << i))
    }

    // Starting at the inside vertex gives identical intersections for
    // adjacent faces traversing the same edge in opposite directions.
    fn intersection(self, other: Self, d: f32, e: f32) -> Self {
        let t = d / (d - e);
        Self {
            clip: self.clip.lerp(other.clip, t),
            world: self.world.lerp(other.world, t),
            normal: self.normal.lerp(other.normal, t),
            barycentric: self.barycentric.lerp(other.barycentric, t),
        }
    }
}

/// Reject the entire instance when all eight corners lie outside one plane.
pub(super) fn outside((lo, hi): (Vec3, Vec3), model: Mat4, vp: Mat4) -> bool {
    let mut common = 0b111111;
    for x in [lo.x, hi.x] {
        for y in [lo.y, hi.y] {
            for z in [lo.z, hi.z] {
                let world = model.transform_point3(Vec3::new(x, y, z));
                let corner = Vertex {
                    clip: vp * world.extend(1.),
                    world,
                    normal: Vec3::ZERO,
                    barycentric: Vec3::ZERO,
                };
                common &= corner.outcode();
                if common == 0 {
                    return false;
                }
            }
        }
    }
    true
}

/// Homogeneous Sutherland–Hodgman clipping for a [0, 1] depth range.
/// A convex polygon grows by at most one vertex per clipping plane.
pub(super) fn clip(face: [Vertex; 3], mut emit: impl FnMut([Vertex; 3])) {
    let [a, b, c] = face.map(Vertex::outcode);
    let mask = a | b | c;
    if mask == 0 {
        return emit(face);
    }
    if a & b & c == 0 {
        clip_polygon(face, mask, emit);
    }
}

fn clip_polygon(face: [Vertex; 3], mask: u8, mut emit: impl FnMut([Vertex; 3])) {
    let mut input = [Vertex::default(); 9];
    let mut output = input;
    input[..3].copy_from_slice(&face);
    let mut count = 3;
    for plane in 0..6 {
        if mask & (1 << plane) == 0 {
            continue;
        }
        let mut prev = input[count - 1];
        let mut d = prev.distance(plane);
        let mut len = 0;
        for &cur in &input[..count] {
            let e = cur.distance(plane);
            // Pathological rounding can break convexity at a corner.
            // Drop malformed polygons instead of exceeding the scratch space.
            if len == output.len() {
                return;
            }
            if d > 0. && e < 0. {
                output[len] = prev.intersection(cur, d, e);
                len += 1;
            } else if d < 0. && e > 0. {
                output[len] = cur.intersection(prev, e, d);
                len += 1;
            }
            if e >= 0. {
                if len == output.len() {
                    return;
                }
                output[len] = cur;
                len += 1;
            }
            prev = cur;
            d = e;
        }
        if len < 3 {
            return;
        }
        count = len;
        std::mem::swap(&mut input, &mut output);
    }
    for edge in input[1..count].windows(2) {
        emit([input[0], edge[0], edge[1]]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vertex(x: f32, y: f32, z: f32) -> Vertex {
        let world = Vec3::new(x, y, z);
        Vertex {
            clip: world.extend(1.),
            world,
            normal: Vec3::Z,
            barycentric: Vec3::ZERO,
        }
    }

    #[test]
    fn culling_rejects_transformed_boxes_only_on_a_common_plane() {
        let bounds = (Vec3::splat(-2.), Vec3::splat(2.));
        assert!(!outside(bounds, Mat4::IDENTITY, Mat4::IDENTITY));
        let vp = glam::camera::rh::proj::directx::perspective(1.0, 1.0, 0.1, 50.);
        assert!(!outside(bounds, Mat4::from_translation(-Vec3::Z * 10.), vp));
        for offset in [Vec3::Z * 4., -Vec3::Z * 60., Vec3::X * 30.] {
            assert!(outside(bounds, Mat4::from_translation(offset), vp));
        }
    }

    #[test]
    fn near_plane_splits_and_interpolates_world_attributes() {
        let tri = [
            vertex(-1., 0., 0.5),
            vertex(1., 0., 0.5),
            vertex(0., 1., -0.5),
        ];
        let mut output = Vec::new();
        clip(tri, |face| output.push(face));
        assert_eq!(output.len(), 2);
        for v in output.into_iter().flatten() {
            assert_eq!(v.outcode(), 0);
            assert_eq!(v.world, v.clip.truncate());
            if v.world.z == 0. {
                assert_eq!(v.world.y, 0.5);
            }
        }
    }

    #[test]
    fn triangle_surrounding_viewport_still_covers_it() {
        let tri = [
            vertex(-8., -5., 0.5),
            vertex(8., -5., 0.5),
            vertex(0., 8., 0.5),
        ];
        let mut area = 0.;
        clip(tri, |[a, b, c]| {
            area += (b.world - a.world).cross(c.world - a.world).z.abs() / 2.;
        });
        assert!((area - 4.).abs() < 1e-5);
    }
}
