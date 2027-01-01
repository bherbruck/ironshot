//! Scene-linear color nodes. Hue is measured in turns, alpha is straight.
use glam::{Vec3, Vec4};

#[derive(Clone, Copy, Debug)]
enum Space {
    Hsv,
    Hsl,
}

impl Space {
    fn encode(self, rgb: Vec3) -> Vec3 {
        let top = rgb.max_element();
        let low = rgb.min_element();
        let span = top - low;
        if span == 0. {
            return Vec3::new(0., 0., top);
        }
        let sector = if top == rgb.x {
            (rgb.y - rgb.z) / span
        } else if top == rgb.y {
            2. + (rgb.z - rgb.x) / span
        } else {
            4. + (rgb.x - rgb.y) / span
        };
        let hue = (sector / 6.).rem_euclid(1.);
        let (level, range) = match self {
            Self::Hsl => {
                let light = (top + low) * 0.5;
                (light, 1. - (2. * light - 1.).abs())
            }
            Self::Hsv => (top, top),
        };
        let saturation = if range == 0. { 0. } else { span / range };
        Vec3::new(hue, saturation, level)
    }

    fn decode(self, color: Vec3) -> Vec3 {
        let h = color.x.rem_euclid(1.) * 6.;
        let wheel = Vec3::new(
            (h - 3.).abs() - 1.,
            2. - (h - 2.).abs(),
            2. - (h - 4.).abs(),
        )
        .clamp(Vec3::ZERO, Vec3::ONE);
        let level = color.z;
        match self {
            Self::Hsv => Vec3::splat(level) + (wheel - Vec3::ONE) * (level * color.y),
            Self::Hsl => {
                let chroma = (1. - (2. * level - 1.).abs()) * color.y;
                Vec3::splat(level) + (wheel - Vec3::splat(0.5)) * chroma
            }
        }
    }
}

/// The caller applies the node's factor and result clamp switches.
pub(super) fn mix(mode: &str, factor: f32, a: Vec3, b: Vec3) -> Option<Vec3> {
    let one = Vec3::ONE;
    let blend = |v| a.lerp(v, factor);
    let channels = |f: fn(f32, f32, f32) -> f32| {
        Vec3::new(
            f(a.x, b.x, factor),
            f(a.y, b.y, factor),
            f(a.z, b.z, factor),
        )
    };
    Some(match mode {
        "MIX" => blend(b),
        "ADD" => a + factor * b,
        "SUBTRACT" => a - factor * b,
        "MULTIPLY" => a * one.lerp(b, factor),
        "SCREEN" => one - (one - a) * (one - factor * b),
        "OVERLAY" => blend(Vec3::select(
            a.cmplt(Vec3::splat(0.5)),
            2. * a * b,
            one - 2. * (one - a) * (one - b),
        )),
        "DIVIDE" => channels(|x, y, t| if y == 0. { x } else { (1. - t) * x + t * x / y }),
        "DIFFERENCE" => blend((a - b).abs()),
        "EXCLUSION" => blend(a + b - 2. * a * b).max(Vec3::ZERO),
        "DARKEN" => blend(a.min(b)),
        "LIGHTEN" => blend(a.max(b)),
        "DODGE" => channels(|x, y, t| {
            let divisor = 1. - t * y;
            if x == 0. {
                0.
            } else if divisor <= 0. {
                1.
            } else {
                (x / divisor).min(1.)
            }
        }),
        "BURN" => channels(|x, y, t| {
            let divisor = 1. - t + t * y;
            if divisor <= 0. {
                0.
            } else {
                (1. - (1. - x) / divisor).clamp(0., 1.)
            }
        }),
        "SOFT_LIGHT" => a + factor * a * (one - a) * (2. * b - one),
        "LINEAR_LIGHT" => a + factor * (2. * b - one),
        "HUE" | "COLOR" | "VALUE" | "SATURATION" => {
            let mut base = Space::Hsv.encode(a);
            let other = Space::Hsv.encode(b);
            match mode {
                "VALUE" => base.z += (other.z - base.z) * factor,
                "SATURATION" if base.y != 0. => base.y += (other.y - base.y) * factor,
                "HUE" | "COLOR" if other.y != 0. => {
                    base.x = other.x;
                    if mode == "COLOR" {
                        base.y = other.y;
                    }
                    return Some(blend(Space::Hsv.decode(base)));
                }
                _ => return Some(a),
            }
            Space::Hsv.decode(base)
        }
        _ => return None,
    })
}

pub(super) fn hue_saturation(color: Vec3, hue: f32, saturation: f32, value: f32, fac: f32) -> Vec3 {
    let mut hsv = Space::Hsv.encode(color);
    hsv.x += hue - 0.5;
    hsv.y = (hsv.y * saturation).clamp(0., 1.);
    hsv.z *= value;
    color.lerp(Space::Hsv.decode(hsv), fac).max(Vec3::ZERO)
}

#[derive(Clone, Copy, Debug)]
enum Hue {
    Near,
    Far,
    Clockwise,
    CounterClockwise,
}

impl Hue {
    fn delta(self, from: f32, to: f32) -> f32 {
        let d = to - from;
        match self {
            Self::Near if d.abs() > 0.5 => d - d.signum(),
            Self::Far if d == 0. => 1.,
            Self::Far if d.abs() < 0.5 => d - d.signum(),
            Self::Clockwise if d < 0. => d + 1.,
            Self::CounterClockwise if d > 0. => d - 1.,
            _ => d,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Interpolation {
    Linear,
    Constant,
    Ease,
    Cardinal,
    BSpline,
    Polar(Space, Hue),
}

// Cycles samples both endpoints of 256 equal intervals at shader compile
// time. A narrow stop between samples can therefore change the peak color.
const INTERVALS: usize = 256;

#[derive(Clone, Debug)]
pub(super) struct Ramp {
    table: Box<[Vec4; INTERVALS + 1]>,
    interpolate: bool,
}

impl Ramp {
    pub(super) fn new(
        mut stops: Vec<(f32, Vec4)>,
        interpolation: &str,
        mode: &str,
        hue: &str,
    ) -> Option<Self> {
        use Interpolation::*;
        if stops.is_empty()
            || stops
                .iter()
                .any(|(p, c)| !(0.0..=1.0).contains(p) || !c.is_finite())
        {
            return None;
        }
        stops.sort_by(|a, b| a.0.total_cmp(&b.0));
        let hue = match hue {
            "NEAR" => Hue::Near,
            "FAR" => Hue::Far,
            "CW" => Hue::Clockwise,
            "CCW" => Hue::CounterClockwise,
            _ => return None,
        };
        let rgb = match interpolation {
            "LINEAR" => Linear,
            "CONSTANT" => Constant,
            "EASE" => Ease,
            "CARDINAL" => Cardinal,
            "B_SPLINE" => BSpline,
            _ => return None,
        };
        // In HSV/HSL Blender uses linear interpolation along the selected
        // hue arc regardless of the saved RGB interpolation setting.
        let method = match mode {
            "RGB" => rgb,
            "HSV" => Polar(Space::Hsv, hue),
            "HSL" => Polar(Space::Hsl, hue),
            _ => return None,
        };
        let table = Box::new(std::array::from_fn(|i| {
            method.evaluate(&stops, i as f32 / INTERVALS as f32)
        }));
        Some(Self {
            table,
            interpolate: !matches!(rgb, Constant),
        })
    }

    pub(super) fn sample(&self, t: f32) -> Vec4 {
        let position = t.clamp(0., 1.) * INTERVALS as f32;
        let i = position as usize;
        let fraction = position - i as f32;
        let left = self.table[i];
        if self.interpolate && fraction > 0. {
            left.lerp(self.table[i + 1], fraction)
        } else {
            left
        }
    }
}

impl Interpolation {
    fn evaluate(self, stops: &[(f32, Vec4)], t: f32) -> Vec4 {
        use Interpolation::*;
        let last = stops.len() - 1;
        let cubic = matches!(self, Cardinal | BSpline);
        if last == 0 || (!cubic && t <= stops[0].0) {
            return stops[0].1;
        }
        let i = stops.partition_point(|(pos, _)| *pos <= t);
        if !cubic && i > last {
            return stops[last].1;
        }
        // Cubic curves extend to 0 and 1 by repeating the edge colors.
        let (x, a) = if i == 0 {
            (0., stops[0].1)
        } else {
            stops[i - 1]
        };
        let (y, b) = if i > last {
            (1., stops[last].1)
        } else {
            stops[i]
        };
        let u = if y > x { (t - x) / (y - x) } else { 0. };
        match self {
            Linear => a.lerp(b, u),
            Constant => a,
            Ease => a.lerp(b, u * u * (3. - 2. * u)),
            Polar(space, hue) => {
                let left = space.encode(a.truncate());
                let right = space.encode(b.truncate());
                let mut hsv = left.lerp(right, u);
                hsv.x = left.x + u * hue.delta(left.x, right.x);
                space.decode(hsv).extend(a.w + u * (b.w - a.w))
            }
            Cardinal | BSpline => {
                let prev = stops[i.saturating_sub(2)].1;
                let next = stops[(i + 1).min(last)].1;
                let v = 1. - u;
                let color = if matches!(self, Cardinal) {
                    let base = a.lerp(b, u * u * (3. - 2. * u));
                    base + 0.71 * u * v * (v * (b - prev) - u * (next - a))
                } else {
                    let first = v * v * v;
                    let fourth = u * u * u;
                    (prev * first
                        + a * (4. - 6. * u * u + 3. * fourth)
                        + b * (4. - 6. * v * v + 3. * first)
                        + next * fourth)
                        / 6.
                };
                color.clamp(Vec4::ZERO, Vec4::ONE)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(actual: Vec3, expected: Vec3) {
        assert!(
            actual.abs_diff_eq(expected, 1e-5),
            "{actual:?} vs {expected:?}"
        );
    }

    #[test]
    fn blend_functions_preserve_hdr_and_handle_singularities() {
        let a = Vec3::new(0., 0.5, 1.);
        let b = Vec3::new(1., 0., 0.5);
        close(mix("DODGE", 1., a, b).unwrap(), a);
        close(mix("BURN", 1., a, b).unwrap(), Vec3::Z);
        close(mix("DIVIDE", 1., a, b).unwrap(), Vec3::new(0., 0.5, 2.));
        close(mix("ADD", 1., a, b).unwrap(), a + b);
        close(mix("MIX", 2., a, b).unwrap(), 2. * b - a);
        close(mix("EXCLUSION", 1., a, b).unwrap(), Vec3::new(1., 0.5, 0.5));
        close(
            mix("SOFT_LIGHT", 1., a, b).unwrap(),
            Vec3::new(0., 0.25, 1.),
        );
        close(mix("OVERLAY", 1., a, b).unwrap(), Vec3::Z);
        assert!(mix("unknown", 0., a, b).is_none());
    }

    #[test]
    fn hue_adjustment_modulates_color_but_preserves_gray() {
        let gray = Vec3::splat(0.25);
        close(
            hue_saturation(Vec3::X, 0.5 + 1. / 3., 2., 3., 0.5),
            Vec3::new(0.5, 1.5, 0.),
        );
        close(mix("SATURATION", 1., gray, Vec3::X).unwrap(), gray);
        close(mix("HUE", 1., Vec3::X, gray).unwrap(), Vec3::X);
        close(mix("VALUE", 1., Vec3::X, gray).unwrap(), 0.25 * Vec3::X);
        close(mix("COLOR", 1., gray, Vec3::Y).unwrap(), 0.25 * Vec3::Y);
        for space in [Space::Hsl, Space::Hsv] {
            for color in [
                Vec3::ZERO,
                gray,
                Vec3::ONE,
                Vec3::new(0.72, 0.6, 0.9),
                Vec3::new(0.4, 0., 0.35),
            ] {
                close(space.decode(space.encode(color)), color);
            }
        }
    }

    #[test]
    fn rgb_curves_interpolate_alpha_and_preserve_stop_order() {
        let sample = |method, t| {
            Ramp::new(
                vec![(1., Vec4::ONE), (0., Vec4::ZERO)],
                method,
                "RGB",
                "NEAR",
            )
            .unwrap()
            .sample(t)
        };
        assert_eq!(sample("CONSTANT", 0.99), Vec4::ZERO);
        assert_eq!(sample("CONSTANT", 1.), Vec4::ONE);
        assert_eq!(sample("LINEAR", 0.25), Vec4::splat(0.25));
        assert_eq!(sample("EASE", 0.25), Vec4::splat(0.15625));
        assert!(sample("CARDINAL", 0.25).abs_diff_eq(Vec4::splat(0.2228125), 1e-6));
        assert!(sample("B_SPLINE", 0.).abs_diff_eq(Vec4::splat(1. / 6.), 1e-6));
        assert!(sample("B_SPLINE", 1.).abs_diff_eq(Vec4::splat(5. / 6.), 1e-6));
        let jump = Ramp::new(
            vec![(0., Vec4::ZERO), (0.5, Vec4::X), (0.5, Vec4::Y)],
            "LINEAR",
            "RGB",
            "NEAR",
        )
        .unwrap();
        assert_eq!(jump.sample(0.5), Vec4::Y);
        assert!(Ramp::new(vec![], "LINEAR", "RGB", "NEAR").is_none());
        assert!(Ramp::new(vec![(f32::NAN, Vec4::X)], "LINEAR", "RGB", "NEAR").is_none());
    }

    #[test]
    fn cycles_samples_off_grid_stops_and_clamps_both_endpoints() {
        let mid = 257. / 512.;
        let stops = vec![
            (mid - 1. / 256., Vec4::ZERO),
            (mid, Vec4::ONE),
            (mid + 1. / 256., Vec4::X),
        ];
        let curve = Ramp::new(stops.clone(), "LINEAR", "RGB", "NEAR").unwrap();
        // The sub-texel peak falls halfway between two different table colors.
        assert_eq!(curve.sample(mid), Vec4::new(0.75, 0.5, 0.5, 0.5));
        let hold = Ramp::new(stops, "CONSTANT", "RGB", "NEAR").unwrap();
        assert_eq!(hold.sample(mid), Vec4::ZERO);
        assert_eq!(hold.sample(129. / 256.), Vec4::ONE);
        for ramp in [curve, hold] {
            assert_eq!(ramp.sample(-2.), Vec4::ZERO);
            assert_eq!(ramp.sample(0.), Vec4::ZERO);
            assert_eq!(ramp.sample(1.), Vec4::X);
            assert_eq!(ramp.sample(2.), Vec4::X);
        }
    }

    #[test]
    fn hue_arcs_wrap_in_both_directions_and_keep_linear_alpha() {
        for space in ["HSV", "HSL"] {
            for (hue, end, expected) in [
                ("NEAR", Vec3::Z, Vec3::X + Vec3::Z),
                ("FAR", Vec3::Z, Vec3::Y),
                ("CW", Vec3::Y, Vec3::X + Vec3::Y),
                ("CCW", Vec3::Y, Vec3::Z),
                ("FAR", Vec3::X, Vec3::Y + Vec3::Z),
            ] {
                let ramp = Ramp::new(
                    vec![(0., Vec4::X), (1., end.extend(1.))],
                    "CONSTANT",
                    space,
                    hue,
                )
                .unwrap();
                assert!(ramp.sample(0.5).abs_diff_eq(expected.extend(0.5), 1e-5));
            }
        }
    }
}
