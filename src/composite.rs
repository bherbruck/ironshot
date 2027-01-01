//! JSON front end for the typed scene-linear compositor.
use anyhow::{Context, Result, bail, ensure};
use ironshot::{
    animation::{Channel, Interpolate, Keyframe},
    compositor::{
        Matte, PathBuilder, Placement, Rect,
        graph::{self, Blend, Composite, Image, Keyer, LinearImage, Mask},
    },
    glam::{Vec2, Vec3, Vec4},
};
use serde::Deserialize;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};

pub fn read(path: &Path) -> Result<Composite> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    parse(&bytes, path.parent().unwrap_or(Path::new(".")))
        .with_context(|| format!("compiling {}", path.display()))
}

/// External stills affecting checkpoint validity, excluding the graph itself.
pub fn dependencies(path: &Path) -> Result<Vec<PathBuf>> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let plan: Plan = serde_json::from_slice(&bytes)?;
    let base = path.parent().unwrap_or(Path::new("."));
    let mut files: Vec<_> = plan
        .nodes
        .into_iter()
        .filter_map(|step| match step.op {
            Operation::Still { path } => Some(base.join(path)),
            _ => None,
        })
        .collect();
    files.sort();
    files.dedup();
    Ok(files)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    nodes: Vec<Step>,
    output: String,
}

#[derive(Deserialize)]
struct Step {
    id: String,
    #[serde(flatten)]
    op: Operation,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Track<T> {
    Static(T),
    Keys(Vec<(f64, T)>),
}

impl<T> Track<T> {
    fn channel<U: Interpolate>(self, convert: impl Fn(T) -> U) -> Result<Channel<U>> {
        let values = match self {
            Self::Static(value) => vec![(0., value)],
            Self::Keys(keys) => keys,
        };
        let mut track = Vec::with_capacity(values.len());
        for (seconds, value) in values {
            let time = Duration::try_from_secs_f64(seconds).context("invalid keyframe time")?;
            track.push(Keyframe::new(time, convert(value)));
        }
        Ok(Channel::new(track)?)
    }
}

type Rgb = [f32; 3];
type Point = [f32; 2];

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    Solid {
        color: Rgb,
        alpha: Option<f32>,
    },
    Gradient {
        start: Point,
        end: Point,
        from: Rgb,
        to: Rgb,
    },
    Still {
        path: PathBuf,
    },
    Object {
        object: u32,
        face: Option<u32>,
    },
    Depth {
        near: f32,
        far: f32,
    },
    Circle {
        center: Point,
        radius: f32,
    },
    Rectangle {
        origin: Point,
        size: Point,
    },
    Alpha {
        src: String,
    },
    Luma {
        src: String,
        low: f32,
        high: f32,
    },
    Invert {
        src: String,
    },
    Intersect {
        src: String,
        other: String,
    },
    Union {
        src: String,
        other: String,
    },
    Subtract {
        src: String,
        other: String,
    },
    Grayscale {
        src: String,
    },
    Paint {
        src: String,
        color: Rgb,
    },
    Expand {
        src: String,
        radius: i32,
    },
    Mask {
        src: String,
        mask: String,
    },
    Mix {
        src: String,
        other: String,
        mask: String,
    },
    Over {
        src: String,
        background: String,
        mode: Option<String>,
    },
    Opacity {
        src: String,
        value: Track<f32>,
    },
    Grade {
        src: String,
        stops: Option<f32>,
        lift: Option<Rgb>,
        gamma: Option<Rgb>,
        gain: Option<Rgb>,
        contrast: Option<f32>,
        pivot: Option<f32>,
        saturation: Option<f32>,
    },
    Key {
        src: String,
        color: Rgb,
        tolerance: Option<f32>,
        feather: Option<f32>,
        spill: Option<f32>,
        strength: Option<f32>,
    },
    Blur {
        src: String,
        sigma: f32,
    },
    DirectionalBlur {
        src: String,
        displacement: Point,
        samples: u16,
    },
    Glow {
        src: String,
        threshold: Option<f32>,
        knee: Option<f32>,
        sigma: Option<f32>,
        intensity: Option<f32>,
        tint: Option<Rgb>,
    },
    Shadow {
        src: String,
        offset: Point,
        sigma: f32,
        color: Rgb,
        opacity: f32,
    },
    Transform {
        src: String,
        translation: Option<Track<Point>>,
        scale: Option<Track<Point>>,
        rotation: Option<Track<f32>>,
        pivot: Option<Point>,
    },
}

enum Wire {
    Pixels(Image),
    Coverage(Mask),
}

fn parse(bytes: &[u8], base: &Path) -> Result<Composite> {
    let plan: Plan = serde_json::from_slice(bytes)?;
    ensure!(
        plan.nodes.len() <= 512,
        "expected at most 512 compositing nodes"
    );
    let mut states = HashMap::from([("input".to_owned(), Wire::Pixels(Image::input()))]);
    for step in plan.nodes {
        let id = step.id;
        ensure!(
            !id.is_empty() && !states.contains_key(&id),
            "empty, reserved or duplicate node ID {id:?}"
        );
        let result = step
            .op
            .build(&states, base)
            .with_context(|| format!("node {id:?}"))?;
        states.insert(id, result);
    }
    match states.get(&plan.output) {
        Some(Wire::Pixels(image)) => Ok(image.compile()?),
        Some(Wire::Coverage(_)) => {
            bail!("output must be an image, use paint or grayscale for a mask")
        }
        None => bail!("no output node {:?}", plan.output),
    }
}

impl Operation {
    fn build(self, states: &HashMap<String, Wire>, base: &Path) -> Result<Wire> {
        use Operation::*;
        use Wire::*;
        let wire = |name: &str| {
            states
                .get(name)
                .with_context(|| format!("unknown or forward reference {name:?}"))
        };
        let image = |name: &str| match wire(name)? {
            Pixels(image) => Ok(image),
            _ => bail!("expected image {name:?}"),
        };
        let coverage = |name: &str| match wire(name)? {
            Coverage(mask) => Ok(mask),
            _ => bail!("expected mask {name:?}"),
        };
        Ok(match self {
            Solid { color, alpha } => Pixels(Image::solid(color.into(), alpha.unwrap_or(1.))),
            Gradient {
                start,
                end,
                from,
                to,
            } => Pixels(Image::gradient(
                start.into(),
                end.into(),
                from.into(),
                to.into(),
            )),
            Still { path } => Pixels(load(&base.join(path))?),
            Object { object, face } => Coverage(match face {
                Some(face) => graph::Mask::face(object, face),
                None => graph::Mask::object(object),
            }),
            Depth { near, far } => Coverage(graph::Mask::depth(near, far)),
            Circle {
                center: [x, y],
                radius,
            } => {
                let path = PathBuilder::from_circle(x, y, radius).context("invalid circle")?;
                Coverage(graph::Mask::matte(Matte::new(path)))
            }
            Rectangle {
                origin: [x, y],
                size: [w, h],
            } => {
                let rect = Rect::from_xywh(x, y, w, h).context("invalid rectangle")?;
                Coverage(graph::Mask::matte(Matte::new(PathBuilder::from_rect(rect))))
            }
            Alpha { src } => Coverage(image(&src)?.alpha()),
            Luma { src, low, high } => Coverage(image(&src)?.luma(low, high)),
            Invert { src } => Coverage(coverage(&src)?.invert()),
            Intersect { src, other } => Coverage(coverage(&src)?.intersect(coverage(&other)?)),
            Union { src, other } => Coverage(coverage(&src)?.union(coverage(&other)?)),
            Subtract { src, other } => Coverage(coverage(&src)?.subtract(coverage(&other)?)),
            Grayscale { src } => Pixels(coverage(&src)?.grayscale()),
            Paint { src, color } => Pixels(coverage(&src)?.paint(color.into())),
            Expand { src, radius } => Coverage(coverage(&src)?.expand(radius)),
            Mask { src, mask } => Pixels(image(&src)?.mask(coverage(&mask)?)),
            Mix { src, other, mask } => Pixels(image(&src)?.mix(image(&other)?, coverage(&mask)?)),
            Over {
                src,
                background,
                mode,
            } => {
                let mode = match mode.as_deref().unwrap_or("normal") {
                    "normal" => Blend::Normal,
                    "add" => Blend::Add,
                    "multiply" => Blend::Multiply,
                    "screen" => Blend::Screen,
                    "overlay" => Blend::Overlay,
                    "darken" => Blend::Darken,
                    "lighten" => Blend::Lighten,
                    "difference" => Blend::Difference,
                    _ => bail!("unknown blend mode"),
                };
                Pixels(image(&src)?.blend(image(&background)?, mode))
            }
            Opacity { src, value } => Pixels(match value {
                Track::Static(a) => image(&src)?.opacity(a),
                _ => image(&src)?.fade(value.channel(|v| v)?),
            }),
            Grade {
                src,
                stops,
                lift,
                gamma,
                gain,
                contrast,
                pivot,
                saturation,
            } => {
                let mut grade = graph::Grade::default();
                grade.stops = stops.unwrap_or(grade.stops);
                grade.lift = lift.map_or(grade.lift, Vec3::from);
                grade.gamma = gamma.map_or(grade.gamma, Vec3::from);
                grade.gain = gain.map_or(grade.gain, Vec3::from);
                grade.contrast = contrast.unwrap_or(grade.contrast);
                grade.pivot = pivot.unwrap_or(grade.pivot);
                grade.saturation = saturation.unwrap_or(grade.saturation);
                Pixels(image(&src)?.grade(grade))
            }
            Key {
                src,
                color,
                tolerance,
                feather,
                spill,
                strength,
            } => {
                let defaults = Keyer::default();
                Pixels(image(&src)?.key(Keyer {
                    color: color.into(),
                    tolerance: tolerance.unwrap_or(defaults.tolerance),
                    feather: feather.unwrap_or(defaults.feather),
                    spill: spill.unwrap_or(defaults.spill),
                    strength: strength.unwrap_or(defaults.strength),
                }))
            }
            Blur { src, sigma } => match wire(&src)? {
                Pixels(p) => Pixels(p.blur(sigma)),
                Coverage(m) => Coverage(m.feather(sigma)),
            },
            DirectionalBlur {
                src,
                displacement,
                samples,
            } => Pixels(image(&src)?.directional_blur(displacement.into(), samples)),
            Glow {
                src,
                threshold,
                knee,
                sigma,
                intensity,
                tint,
            } => {
                let mut glow = graph::Glow::default();
                glow.threshold = threshold.unwrap_or(glow.threshold);
                glow.knee = knee.unwrap_or(glow.knee);
                glow.sigma = sigma.unwrap_or(glow.sigma);
                glow.intensity = intensity.unwrap_or(glow.intensity);
                glow.tint = tint.map_or(glow.tint, Vec3::from);
                Pixels(image(&src)?.glow(glow))
            }
            Shadow {
                src,
                offset,
                sigma,
                color,
                opacity,
            } => Pixels(image(&src)?.shadow(offset.into(), sigma, color.into(), opacity)),
            Transform {
                src,
                translation,
                scale,
                rotation,
                pivot,
            } => {
                let pose = Placement {
                    translation: translation.map(|t| t.channel(Vec2::from)).transpose()?,
                    scale: scale.map(|t| t.channel(Vec2::from)).transpose()?,
                    rotation: rotation.map(|t| t.channel(|v| v)).transpose()?,
                    pivot: pivot.map_or(Vec2::ZERO, Vec2::from),
                    ..Default::default()
                };
                match wire(&src)? {
                    Pixels(p) => Pixels(p.transform(pose)),
                    Coverage(m) => Coverage(m.transform(pose)),
                }
            }
        })
    }
}

// Standard images carry sRGB color and straight linear alpha. Radiance
// HDR files already contain linear floats, including highlights above one.
fn load(path: &Path) -> Result<Image> {
    let source = image::open(path).with_context(|| format!("reading {}", path.display()))?;
    let linear = matches!(
        source,
        image::DynamicImage::ImageRgb32F(_) | image::DynamicImage::ImageRgba32F(_)
    );
    let pixels = source.into_rgba32f();
    let decode = |v: f32| {
        if linear {
            v
        } else if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let rgba = pixels
        .pixels()
        .map(|p| {
            let [r, g, b, a] = p.0;
            Vec4::new(decode(r), decode(g), decode(b), a)
        })
        .collect();
    Ok(Image::still(LinearImage::new(
        pixels.width(),
        pixels.height(),
        rgba,
    )?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ironshot::{Frame, Lighting};

    #[test]
    fn parses_branching_graph_with_timed_transform() {
        let graph = parse(
            br#"{
            "nodes":[
                {"id":"dot","op":"circle","center":[3,3],"radius":2},
                {"id":"move","op":"transform","src":"dot","translation":[[0,[0,0]],[1,[4,0]]]},
                {"id":"layer","op":"paint","src":"move","color":[1,0,0]},
                {"id":"graded","op":"grade","src":"layer","stops":1},
                {"id":"result","op":"over","src":"graded","background":"input"}
            ],"output":"result"
        }"#,
            Path::new("."),
        )
        .unwrap();
        let mut frame = Frame::new(12, 6).unwrap();
        frame.enable_linear();
        graph
            .apply(&mut frame, &Lighting::default(), Duration::from_secs(1))
            .unwrap();
        let pixels = frame.linear().unwrap();
        assert_eq!(pixels[3 * 12 + 3], Vec3::ZERO);
        assert_eq!(pixels[3 * 12 + 7], Vec3::X * 2.);
    }

    #[test]
    fn catches_bad_types_forward_references_and_typos() {
        for invalid in [
            r#"{"nodes":[{"id":"x","op":"paint","src":"input","color":[0,1,1]}],"output":"x"}"#,
            r#"{"nodes":[{"id":"x","op":"blur","src":"y","sigma":1}],"output":"x"}"#,
            r#"{"nodes":[{"id":"input","op":"blur","src":"input","sigma":1}],"output":"input"}"#,
            r#"{"nodes":[{"id":"x","op":"grade","src":"input","contrust":1}],"output":"x"}"#,
            r#"{"nodes":[{"id":"x","op":"alpha","src":"input"}],"output":"x"}"#,
        ] {
            assert!(
                parse(invalid.as_bytes(), Path::new(".")).is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn stills_resolve_relative_to_graph_and_decode_in_linear_light() {
        let dir = tempfile::tempdir().unwrap();
        let plate = dir.path().join("plate.png");
        image::RgbaImage::from_pixel(1, 1, image::Rgba([128, 0, 0, 128]))
            .save(&plate)
            .unwrap();
        let plan = dir.path().join("comp.json");
        std::fs::write(
            &plan,
            r#"{"nodes":[
            {"id":"photo","op":"still","path":"plate.png"},
            {"id":"copy","op":"still","path":"plate.png"}],"output":"photo"}"#,
        )
        .unwrap();
        assert_eq!(dependencies(&plan).unwrap(), vec![plate]);
        let output = read(&plan)
            .unwrap()
            .render(&Frame::new(1, 1).unwrap(), &[], Duration::ZERO)
            .unwrap();
        let p = output.pixels()[0];
        assert!((p.x - 0.21586).abs() < 1e-5 && (p.w - 128. / 255.).abs() < 1e-5);
    }
}
