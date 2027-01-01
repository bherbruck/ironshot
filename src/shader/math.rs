//! Blender Math, Vector Math and Mapping nodes. Socket order matters, in
//! particular for Wrap (value, maximum, minimum) and Arctan2 (y, x).

use glam::{EulerRot, Mat3, Vec3};

fn divide(a: f32, b: f32) -> f32 {
    if b == 0.0 { 0.0 } else { a / b }
}

fn power(a: f32, b: f32) -> f32 {
    if b == 0.0 {
        1.0
    } else if a == 0.0 || (a < 0.0 && b.fract() != 0.0) {
        0.0
    } else {
        a.powf(b)
    }
}

fn sign(x: f32) -> f32 {
    if x == 0.0 { 0.0 } else { x.signum() }
}

fn modulo(a: f32, b: f32) -> f32 {
    if b == 0.0 { 0.0 } else { a % b }
}

fn wrap(value: f32, max: f32, min: f32) -> f32 {
    let span = max - min;
    if span == 0.0 {
        min
    } else {
        value - ((value - min) / span).floor() * span
    }
}

fn smooth_min(a: f32, b: f32, width: f32) -> f32 {
    let overlap = width - (a - b).abs();
    if overlap <= 0.0 {
        return a.min(b);
    }
    let t = overlap / width;
    a.min(b) - width * t * t * t / 6.0
}

pub(super) fn scalar(operation: &str, a: f32, b: f32, c: f32) -> Option<f32> {
    Some(match operation {
        "ADD" => a + b,
        "SUBTRACT" => a - b,
        "MULTIPLY" => a * b,
        "DIVIDE" => divide(a, b),
        "MULTIPLY_ADD" => a * b + c,
        "POWER" => power(a, b),
        "LOGARITHM" if a > 0.0 && b > 0.0 => divide(a.ln(), b.ln()),
        "LOGARITHM" => 0.0,
        "SQRT" => a.max(0.0).sqrt(),
        "INVERSE_SQRT" if a > 0.0 => a.sqrt().recip(),
        "INVERSE_SQRT" => 0.0,
        "ABSOLUTE" => a.abs(),
        "EXPONENT" => a.exp(),
        "MINIMUM" => a.min(b),
        "MAXIMUM" => a.max(b),
        "LESS_THAN" => f32::from(a < b),
        "GREATER_THAN" => f32::from(a > b),
        "SIGN" => sign(a),
        "COMPARE" => f32::from(a == b || (a - b).abs() <= c.max(f32::EPSILON)),
        "SMOOTH_MIN" => smooth_min(a, b, c),
        "SMOOTH_MAX" => -smooth_min(-a, -b, c),
        "ROUND" => (a + 0.5).floor(),
        "FLOOR" => a.floor(),
        "CEIL" => a.ceil(),
        "TRUNC" => a.trunc(),
        "FRACT" => a - a.floor(),
        "MODULO" => modulo(a, b),
        "FLOORED_MODULO" => wrap(a, b, 0.0),
        "WRAP" => wrap(a, b, c),
        "SNAP" => divide(a, b).floor() * b,
        "PINGPONG" => (wrap(a - b, 2.0 * b, 0.0) - b).abs(),
        "SINE" => a.sin(),
        "COSINE" => a.cos(),
        "TANGENT" => a.tan(),
        "ARCSINE" => a.clamp(-1.0, 1.0).asin(),
        "ARCCOSINE" => a.clamp(-1.0, 1.0).acos(),
        "ARCTANGENT" => a.atan(),
        "ARCTAN2" if a == 0.0 && b == 0.0 => 0.0,
        "ARCTAN2" => a.atan2(b),
        "SINH" => a.sinh(),
        "COSH" => a.cosh(),
        "TANH" => a.clamp(-10.0, 10.0).tanh(),
        "RADIANS" => a.to_radians(),
        "DEGREES" => a.to_degrees(),
        _ => return None,
    })
}

fn pair(a: Vec3, b: Vec3, f: impl Fn(f32, f32) -> f32) -> Vec3 {
    Vec3::new(f(a.x, b.x), f(a.y, b.y), f(a.z, b.z))
}

// Only the normal is normalized here. A connected incident vector can have
// any length, including zero, outside glam's Vec3::refract contract.
fn refract(incident: Vec3, normal: Vec3, eta: f32) -> Vec3 {
    let cosine = incident.dot(normal);
    let discriminant = 1.0 - eta * eta * (1.0 - cosine * cosine);
    if discriminant < 0.0 {
        return Vec3::ZERO;
    }
    incident * eta - normal * (eta * cosine + discriminant.sqrt())
}

pub(super) fn vector(operation: &str, a: Vec3, b: Vec3, c: Vec3, scale: f32) -> Option<Vec3> {
    Some(match operation {
        "ADD" => a + b,
        "SUBTRACT" => a - b,
        "MULTIPLY" => a * b,
        "DIVIDE" => pair(a, b, divide),
        "MULTIPLY_ADD" => a * b + c,
        "CROSS_PRODUCT" => a.cross(b),
        "PROJECT" => b * divide(a.dot(b), b.length_squared()),
        "REFLECT" => {
            let normal = b.normalize_or_zero();
            a - normal * (2.0 * a.dot(normal))
        }
        "REFRACT" => refract(a, b.normalize_or_zero(), scale),
        "FACEFORWARD" if b.dot(c) < 0.0 => a,
        "FACEFORWARD" => -a,
        "DOT_PRODUCT" => Vec3::splat(a.dot(b)),
        "DISTANCE" => Vec3::splat(a.distance(b)),
        "LENGTH" => Vec3::splat(a.length()),
        "SCALE" => a * scale,
        "NORMALIZE" => a.normalize_or_zero(),
        "ABSOLUTE" => a.abs(),
        "POWER" => pair(a, b, power),
        "SIGN" => a.map(sign),
        "MINIMUM" => a.min(b),
        "MAXIMUM" => a.max(b),
        "ROUND" => (a + Vec3::splat(0.5)).floor(),
        "FLOOR" => a.floor(),
        "CEIL" => a.ceil(),
        "FRACTION" => a.fract_gl(),
        "MODULO" => pair(a, b, modulo),
        "WRAP" => Vec3::new(
            wrap(a.x, b.x, c.x),
            wrap(a.y, b.y, c.y),
            wrap(a.z, b.z, c.z),
        ),
        "SNAP" => pair(a, b, divide).floor() * b,
        "SINE" => a.map(f32::sin),
        "COSINE" => a.map(f32::cos),
        "TANGENT" => a.map(f32::tan),
        _ => return None,
    })
}

pub(super) fn mapping(
    kind: &str,
    p: Vec3,
    translation: Vec3,
    rotation: Vec3,
    scale: Vec3,
) -> Option<Vec3> {
    // Blender applies fixed-axis X, Y, Z rotations in that order.
    let r = if rotation == Vec3::ZERO {
        Mat3::IDENTITY
    } else {
        Mat3::from_euler(EulerRot::ZYX, rotation.z, rotation.y, rotation.x)
    };
    Some(match kind {
        "POINT" => r * (p * scale) + translation,
        "VECTOR" => r * (p * scale),
        "TEXTURE" => pair(r.transpose() * (p - translation), scale, divide),
        "NORMAL" => (r * pair(p, scale, divide)).normalize_or_zero(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::FRAC_PI_2;

    #[test]
    fn safe_domains_and_unsupported_nodes_are_distinct() {
        for (op, a, b) in [
            ("DIVIDE", 3.0, -0.0),
            ("POWER", -2.0, 1.5),
            ("POWER", 0.0, -2.0),
            ("LOGARITHM", 3.0, 1.0),
            ("LOGARITHM", -1.0, 2.0),
            ("SQRT", -1.0, 0.0),
            ("INVERSE_SQRT", 0.0, 0.0),
            ("MODULO", 5.0, 0.0),
            ("FLOORED_MODULO", 5.0, 0.0),
            ("PINGPONG", 1.0, 0.0),
            ("SIGN", -0.0, 0.0),
            ("ARCTAN2", 0.0, -0.0),
        ] {
            assert_eq!(scalar(op, a, b, 0.0), Some(0.0), "{op}");
        }
        assert_eq!(scalar("POWER", -2.0, 3.0, 0.0), Some(-8.0));
        assert_eq!(scalar("POWER", 0.0, 0.0, 0.0), Some(1.0));
        assert_eq!(scalar("ARCSINE", -2.0, 0.0, 0.0), Some(-FRAC_PI_2));
        assert_eq!(scalar("ARCTAN2", 1.0, 0.0, 0.0), Some(FRAC_PI_2));
        assert!(scalar("unknown", 0.0, 0.0, 0.0).is_none());
        assert!(vector("unknown", Vec3::X, Vec3::Y, Vec3::Z, 0.0).is_none());
        assert!(mapping("unknown", Vec3::X, Vec3::Y, Vec3::Z, Vec3::ONE).is_none());
    }

    #[test]
    fn signed_ranges_and_comparisons() {
        for (op, a, b, c, expected) in [
            ("ROUND", -1.5, 0.0, 0.0, -1.0),
            ("FRACT", -1.25, 0.0, 0.0, 0.75),
            ("MODULO", -7.0, 4.0, 0.0, -3.0),
            ("FLOORED_MODULO", -7.0, 4.0, 0.0, 1.0),
            ("FLOORED_MODULO", 7.0, -4.0, 0.0, -1.0),
            ("WRAP", -3.0, 5.0, 2.0, 3.0),
            ("WRAP", 5.0, 5.0, 2.0, 2.0),
            ("WRAP", 0.0, 5.0, 5.0, 5.0),
            ("SNAP", -1.5, 1.0, 0.0, -2.0),
            ("PINGPONG", -3.0, 2.0, 0.0, 1.0),
            ("COMPARE", 0.0, f32::EPSILON, -1.0, 1.0),
            ("COMPARE", 0.0, 0.125, 0.125, 1.0),
            ("COMPARE", 0.0, 0.25, 0.125, 0.0),
            ("SMOOTH_MIN", 1.0, 1.0, 3.0, 0.5),
            ("SMOOTH_MAX", 1.0, 1.0, 3.0, 1.5),
            ("SMOOTH_MIN", 1.0, 2.0, 0.0, 1.0),
        ] {
            assert_eq!(scalar(op, a, b, c), Some(expected), "{op}");
        }
    }

    #[test]
    fn geometric_sockets_and_total_internal_reflection() {
        let a = Vec3::new(3.0, -4.0, 0.0);
        let n = Vec3::Y * 2.0;
        let v = |op, x, y| vector(op, x, y, Vec3::Y, 1.0).unwrap();
        assert_eq!(v("LENGTH", a, n), Vec3::splat(5.0));
        assert_eq!(v("DOT_PRODUCT", a, n), Vec3::splat(-8.0));
        assert_eq!(v("DIVIDE", a, n), -n);
        assert_eq!(v("PROJECT", a, n), -2.0 * n);
        assert_eq!(v("PROJECT", a, Vec3::ZERO), Vec3::ZERO);
        assert_eq!(v("NORMALIZE", Vec3::ZERO, n), Vec3::ZERO);
        assert_eq!(v("REFLECT", a, n), a.abs());
        assert_eq!(v("FACEFORWARD", a, -n), a);
        assert_eq!(v("FACEFORWARD", a, Vec3::X), -a);
        let refracted = vector("REFRACT", a / 5.0, n, Vec3::ZERO, 0.5).unwrap();
        assert!(refracted.abs_diff_eq(Vec3::new(0.3, -0.91_f32.sqrt(), 0.0), 1e-6));
        assert_eq!(
            vector("REFRACT", a / 5.0, n, Vec3::ZERO, 2.0),
            Some(Vec3::ZERO)
        );
    }

    #[test]
    fn texture_inverts_point_and_normals_stay_perpendicular() {
        let location = Vec3::new(3.0, 4.0, 5.0);
        let rotation = Vec3::new(FRAC_PI_2, FRAC_PI_2, 0.0);
        let map =
            |kind, p| mapping(kind, p, location, rotation, Vec3::new(1.0, 2.0, -3.0)).unwrap();
        assert!(map("VECTOR", Vec3::Y).abs_diff_eq(2.0 * Vec3::X, 1e-6));
        let world = map("POINT", Vec3::ONE);
        assert!(map("TEXTURE", world).abs_diff_eq(Vec3::ONE, 1e-6));
        let normal = map("NORMAL", Vec3::X - Vec3::Y);
        assert!(normal.is_normalized());
        assert!(normal.dot(map("VECTOR", Vec3::ONE)).abs() < 1e-6);
        assert_eq!(
            mapping("TEXTURE", world, location, rotation, Vec3::ZERO),
            Some(Vec3::ZERO)
        );
    }
}
