//! Print finishes are anchored in artwork UVs. Track-space height gradients
//! steer the reflections while the artwork alpha supplies the bevel.
use super::{Map, Value, Vec2, Vec3};
use ironshot::glam::Vec4;
use std::f32::consts::{PI, TAU};

#[derive(Clone, Copy)]
enum Finish {
    Ink,
    Embroidery,
    Vinyl,
    Foil,
}

#[derive(Clone, Copy)]
pub(crate) struct Print {
    finish: Finish,
    strength: f32,
    scale: f32,
    light: Vec2,
    relief: f32,
    shading: f32,
    sheen: f32,
    occlusion: f32,
    aspect: Vec2,
    bevel: Vec2,
}

impl Print {
    /// The pin parser has already checked the material and control ranges.
    pub(crate) fn new(spec: &Value) -> Option<Self> {
        let material = &spec["material"];
        let finish = match material["finish"].as_str()? {
            "ink" => Finish::Ink,
            "embroidery" => Finish::Embroidery,
            "vinyl" => Finish::Vinyl,
            "foil" => Finish::Foil,
            _ => return None,
        };
        let strength = material["strength"].as_f64().unwrap_or(1.) as f32;
        if strength == 0. {
            return None;
        }
        let scale = material["scale"].as_f64().unwrap_or(1.) as f32;
        let angle = material["light"].as_f64().unwrap_or(-135.).to_radians() as f32;
        let control =
            |name: &str, default: f32| spec["cloth"][name].as_f64().map_or(default, |x| x as f32);
        Some(Self {
            finish,
            strength,
            scale,
            light: Vec2::from_angle(angle),
            relief: control("relief", 1.),
            shading: control("shading", 1.),
            sheen: control("sheen", 0.),
            occlusion: control("occlusion", control("deformation", 1.)),
            aspect: Vec2::ONE,
            bevel: Vec2::splat(0.0037 * scale),
        })
    }

    pub(crate) fn with_size(mut self, size: Vec2) -> Self {
        let size = size.abs().max(Vec2::splat(f32::EPSILON));
        let extent = size.max_element();
        self.aspect = size / extent;
        self.bevel = (0.0037 * self.scale * extent).max(0.85) / size;
        self
    }

    fn bevel(&self, uv: Vec2, sample: impl Fn(Vec2) -> Vec4) -> f32 {
        let alpha = |p: Vec2| sample(p.clamp(Vec2::ZERO, Vec2::ONE)).w;
        let [x, y] = [Vec2::X, Vec2::Y].map(|axis| {
            let d = axis * self.bevel;
            alpha(uv - d) - alpha(uv + d)
        });
        self.light.dot(Vec2::new(x, y)).clamp(-1., 1.)
    }
}

// Each phase contains the center and two neighboring screen samples. Fade
// patterns to their average before either direction reaches half a cycle.
fn wave([phase, right, down]: [f32; 3]) -> f32 {
    let width = (right - phase).abs().max((down - phase).abs());
    if width >= 0.5 {
        return 0.;
    }
    let t = ((0.5 - width) / 0.24).min(1.);
    (TAU * phase).cos() * t * t * (3. - 2. * t)
}

struct Pigment {
    rgb: Vec3,
    lit_alpha: f32,
    tint: Vec3,
    lip: f32,
    sheen: f32,
}

impl Pigment {
    fn matte(&self, paper: [Vec2; 3], scale: f32) -> Vec3 {
        let warp = wave(paper.map(|p| p.x * 263. / scale));
        let weft = wave(paper.map(|p| (p.y + 0.08 * p.x) * 251. / scale));
        let texture = 0.96 + 0.072 * (warp + weft) + 0.05 * self.lip;
        self.rgb * texture + Vec3::splat(self.lit_alpha * (0.004 + 0.018 * self.sheen))
    }

    fn stitches(&self, uv: [Vec2; 3], paper: [Vec2; 3], settings: &Print) -> Vec3 {
        let heading = Vec2::new(0.81, 0.586);
        let paths: [Vec2; 3] = std::array::from_fn(|i| {
            let p = paper[i] * (119. / settings.scale);
            let bend = 2.1 * (uv[i].x * 15.).sin() + 1.7 * (uv[i].y * 13.).sin();
            Vec2::new(heading.dot(p), heading.perp_dot(p) + bend)
        });
        let crest = wave(paths.map(|p| p.y));
        let gap = wave(paths.map(|p| p.x / 6. + 0.22 * (PI * p.y).cos()))
            .max(0.)
            .powi(6);
        let twist = wave(paths.map(|p| 2. * p.y + 0.43 * p.x));
        let fibers = 0.92 + 0.35 * crest + 0.085 * twist - 0.16 * gap;
        let angle = 0.63 + 0.28 * (uv[0].y * 10.).sin() + 0.12 * (uv[0].x * 18.).sin();
        let glint = (1. - Vec2::from_angle(angle).dot(settings.light).abs())
            .max(0.)
            .powi(2);
        let thread = Vec3::ONE.lerp(self.tint, 0.55);
        let highlight = (0.082 + 0.14 * glint) * (0.48 + 0.46 * crest)
            + 0.32 * self.lip.max(0.)
            + 0.10 * self.sheen;
        self.rgb * (fibers * (1. + 0.68 * self.lip)) + thread * (self.lit_alpha * highlight)
    }

    fn vinyl(&self, phase: f32) -> Vec3 {
        let gloss = (-84. * (phase - 0.11).powi(2)).exp();
        let shine = 0.012 + 0.125 * gloss + 0.135 * self.sheen + 0.30 * self.lip.max(0.);
        self.rgb * (1.01 + 0.26 * self.lip) + Vec3::splat(self.lit_alpha * shine)
    }

    fn foil(&self, phase: [f32; 3], brush: [f32; 3]) -> Vec3 {
        let broad = 0.5 + 0.5 * wave(phase.map(|v| 2.35 * v + 0.18));
        let narrow = 0.5 + 0.5 * wave(phase.map(|v| 4.1 * v - 0.16));
        let reflection = 0.19 + 0.98 * broad + 0.61 * narrow * narrow + 0.036 * wave(brush);
        let spec = 0.025 + 0.21 * narrow.powi(5) + 0.32 * self.lip.max(0.) + 0.22 * self.sheen;
        (self.tint * (reflection * (0.86 + 0.38 * self.lip)) + Vec3::splat(spec)) * self.lit_alpha
    }
}

impl Map {
    /// Shade one premultiplied texel. The callback reads the same artwork
    /// before shading, in normalized coordinates, for the alpha gradient.
    pub(crate) fn print(
        &self,
        point: Vec2,
        uv: Vec2,
        ink: Vec4,
        settings: &Print,
        sample: impl Fn(Vec2) -> Vec4,
    ) -> Vec4 {
        if ink.w <= 0. {
            return Vec4::ZERO;
        }
        let Some(cloth) = &self.cloth else {
            return ink;
        };
        let Some(hit) = self.hit(point.as_dvec2()) else {
            return Vec4::ZERO;
        };
        let chart = hit.uv();
        let footprint = hit.footprint(chart);
        let (_, field) = cloth.resolve(chart, footprint);
        let coverage = (1. + settings.occlusion * (field.z - 1.)).clamp(0., 1.);
        let gain = 1. + settings.shading * (field.x - 1.);
        let sheen = Vec3::splat(ink.w * settings.sheen * field.y);
        let plain = ink.truncate() * gain + sheen;
        if coverage == 0. {
            return Vec4::ZERO;
        }

        // Estimate neighboring phases on the same triangle. Sampling the
        // visibility buffer here would mix unrelated layers at a fold.
        let [dx, dy] = hit.face.derivatives(chart, hit.tex.z);
        let local = [chart, chart + dx, chart + dy];
        let st = if matches!(settings.finish, Finish::Vinyl) {
            // Vinyl has a smooth analytic highlight with no repeating pattern.
            [uv; 3]
        } else {
            [uv, cloth.artwork(local[1]), cloth.artwork(local[2])]
        };
        let paper = st.map(|q| (q - Vec2::splat(0.5)) * settings.aspect);
        let pigment = Pigment {
            rgb: ink.truncate() * gain,
            tint: (ink.truncate() / ink.w.max(0.001))
                .clamp(Vec3::ZERO, Vec3::ONE)
                .map(f32::sqrt),
            lit_alpha: ink.w * gain.clamp(0., 1.),
            lip: settings.bevel(uv, &sample),
            sheen: field.y,
        };
        let shaded = match settings.finish {
            Finish::Ink => pigment.matte(paper, settings.scale),
            Finish::Embroidery => pigment.stitches(st, paper, settings),
            Finish::Vinyl | Finish::Foil => {
                let orient =
                    paper.map(|p| Vec2::new(settings.light.dot(p), settings.light.perp_dot(p)));
                let phase = |i: usize| {
                    let slope = cloth.slope(local[i], footprint, settings.relief);
                    let (shine, bevel) = if i == 0 {
                        (field.y, pigment.lip)
                    } else {
                        (
                            cloth.resolve(local[i], footprint).1.y,
                            settings.bevel(st[i], &sample),
                        )
                    };
                    let deflection =
                        0.105 * (1.25 * slope.dot(settings.light)).tanh() + 0.04 * shine;
                    orient[i].x + deflection + 0.09 * (orient[i].y * 7.).sin() + 0.035 * bevel
                };
                if matches!(settings.finish, Finish::Vinyl) {
                    pigment.vinyl(phase(0))
                } else {
                    let brush = orient.map(|p| (p.x + 0.07 * p.y) * 218. / settings.scale);
                    pigment.foil(std::array::from_fn(phase), brush)
                }
            }
        } + sheen;
        // Compress the peak as a single multiplier to retain hue on soft edges.
        let peak = shaded.max_element();
        let excess = (peak - 0.64 * ink.w).max(0.);
        let shoulder = 1. - excess.powi(2) / (peak * (0.35 * ink.w + excess)).max(1e-12);
        plain
            .lerp(shaded * shoulder, settings.strength)
            .extend(ink.w)
            * coverage
    }
}
