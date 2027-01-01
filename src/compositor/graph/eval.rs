use super::{
    Combine, CompositeError as Error, LinearImage, Node, Op,
    color::{self, associate, straight},
    filter,
};
use crate::{Frame, Lighting};
use glam::{Vec3, Vec4, vec2};
use rayon::prelude::*;
use std::{collections::HashMap, sync::Arc, time::Duration};

#[derive(Debug, Clone)]
struct Step {
    op: Op,
    args: Vec<usize>,
    uses: usize,
}

/// A dependency-ordered program. Shared nodes evaluate once per frame.
/// The last consumer of an intermediate can reuse its allocation.
#[derive(Debug, Clone)]
pub struct Composite {
    steps: Vec<Step>,
}

impl Composite {
    pub(super) fn compile(root: &Arc<Node>) -> Result<Self, Error> {
        let mut result = Self { steps: Vec::new() };
        result.emit(root, &mut HashMap::new(), 0)?;
        Ok(result)
    }

    fn emit(
        &mut self,
        node: &Arc<Node>,
        seen: &mut HashMap<*const Node, usize>,
        depth: usize,
    ) -> Result<usize, Error> {
        if depth >= 256 {
            return Err(Error::Depth);
        }
        if let Some(index) = seen.get(&Arc::as_ptr(node)) {
            return Ok(*index);
        }
        node.op.validate()?;
        let mut args = Vec::with_capacity(node.args.len());
        for child in &node.args {
            let id = self.emit(child, seen, depth + 1)?;
            self.steps[id].uses += 1;
            args.push(id);
        }
        let id = self.steps.len();
        self.steps.push(Step {
            op: node.op.clone(),
            args,
            uses: 0,
        });
        seen.insert(Arc::as_ptr(node), id);
        Ok(id)
    }

    pub fn node_count(&self) -> usize {
        self.steps.len()
    }

    /// Evaluate without display conversion or alpha quantization. Auxiliary
    /// inputs are indexed from zero, separate from the primary input.
    pub fn render(
        &self,
        frame: &Frame,
        plates: &[&Frame],
        time: Duration,
    ) -> Result<LinearImage, Error> {
        let ctx = Context {
            frame,
            plates,
            time,
        };
        let mut slots: Vec<Option<Buffer>> = Vec::with_capacity(self.steps.len());
        let mut remaining: Vec<_> = self.steps.iter().map(|s| s.uses).collect();
        for step in &self.steps {
            let args = step.args.iter().map(|&id| {
                remaining[id] -= 1;
                if remaining[id] == 0 {
                    slots[id].take().unwrap()
                } else {
                    slots[id].as_ref().unwrap().clone()
                }
            });
            let result = ctx.run(&step.op, args)?;
            slots.push(Some(result));
        }
        let mut pixels = slots.pop().flatten().unwrap().into_image();
        pixels.par_iter_mut().try_for_each(|p| {
            if !p.is_finite() {
                return Err(Error::NonFinite);
            }
            *p = straight(*p).extend(p.w.clamp(0., 1.));
            if !p.is_finite() {
                return Err(Error::NonFinite);
            }
            Ok(())
        })?;
        Ok(LinearImage {
            width: frame.width(),
            height: frame.height(),
            pixels: Arc::new(pixels),
        })
    }

    /// Write straight scene-linear RGB and display RGBA back to the frame.
    /// No frame plane is modified if evaluation fails.
    pub fn apply(
        &self,
        frame: &mut Frame,
        lighting: &Lighting,
        time: Duration,
    ) -> Result<(), Error> {
        self.apply_with(frame, &[], lighting, time)
    }

    /// As [Self::apply], with additional full-resolution linear plates.
    pub fn apply_with(
        &self,
        frame: &mut Frame,
        plates: &[&Frame],
        lighting: &Lighting,
        time: Duration,
    ) -> Result<(), Error> {
        if frame.linear().is_none() {
            return Err(Error::MissingLinear);
        }
        if !lighting.is_valid() {
            return Err(Error::Invalid("lighting"));
        }
        let out = self.render(frame, plates, time)?;
        frame
            .linear
            .par_iter_mut()
            .zip(frame.rgba.par_chunks_exact_mut(4))
            .zip(out.pixels().par_iter())
            .for_each(|((rgb, bytes), &p)| {
                *rgb = p.truncate();
                let mut rgba = lighting.rgba(*rgb);
                rgba[3] = (p.w * 255.).round() as u8;
                bytes.copy_from_slice(&rgba);
            });
        Ok(())
    }
}

// All graph constructors are typed and the op enum is private. A buffer
// kind mismatch would indicate a broken internal constructor.
#[derive(Clone)]
enum Buffer {
    Image(Arc<Vec<Vec4>>),
    Mask(Arc<Vec<f32>>),
}

impl Buffer {
    fn image(v: Vec<Vec4>) -> Self {
        Self::Image(Arc::new(v))
    }
    fn mask(v: Vec<f32>) -> Self {
        Self::Mask(Arc::new(v))
    }
    fn into_image(self) -> Vec<Vec4> {
        match self {
            Self::Image(p) => Arc::unwrap_or_clone(p),
            _ => unreachable!(),
        }
    }
    fn into_mask(self) -> Vec<f32> {
        match self {
            Self::Mask(m) => Arc::unwrap_or_clone(m),
            _ => unreachable!(),
        }
    }
    fn map(self, f: impl Fn(Vec4) -> Vec4 + Send + Sync) -> Self {
        let mut pixels = self.into_image();
        pixels.par_iter_mut().for_each(|p| *p = f(*p));
        Self::image(pixels)
    }
    fn extract(self, f: impl Fn(Vec4) -> f32 + Send + Sync) -> Self {
        let Self::Image(pixels) = self else {
            unreachable!()
        };
        Self::mask(pixels.par_iter().map(|&v| f(v)).collect())
    }
}

impl Op {
    fn validate(&self) -> Result<(), Error> {
        let reason = match self {
            Self::Solid(p) if !p.is_finite() || !(0.0..=1.).contains(&p.w) => "solid RGBA",
            Self::Gradient(p, q, a, b)
                if !p.distance_squared(*q).is_normal() || !a.is_finite() || !b.is_finite() =>
            {
                "gradient"
            }
            Self::Paint(c) if !c.is_finite() => "paint",
            Self::Opacity(x) if !(0.0..=1.).contains(x) => "opacity",
            Self::Blur(sigma) if !(0.0..=512.).contains(sigma) => "blur sigma must be in 0..=512",
            Self::Directional(v, n) if !v.is_finite() || !(1..=256).contains(n) => {
                "directional blur"
            }
            Self::Expand(radius) if radius.unsigned_abs() > 8192 => "matte radius",
            Self::Transform(p) if !p.base.is_finite() || !p.pivot.is_finite() => "placement",
            Self::Luma(lo, hi) | Self::Depth(lo, hi)
                if !lo.is_finite() || !hi.is_finite() || lo >= hi =>
            {
                "thresholds must be strictly increasing"
            }
            Self::Grade(g) if !g.valid() => "grade",
            Self::Key(k) if !k.valid() => "chroma key",
            Self::Glow(g) if !g.valid() => "glow",
            _ => return Ok(()),
        };
        Err(Error::Invalid(reason))
    }
}

struct Context<'a> {
    frame: &'a Frame,
    plates: &'a [&'a Frame],
    time: Duration,
}

impl Context<'_> {
    fn frame_source(&self, frame: &Frame) -> Result<Buffer, Error> {
        if frame.width() != self.frame.width() || frame.height() != self.frame.height() {
            return Err(Error::Size);
        }
        let rgb = frame.linear().ok_or(Error::MissingLinear)?;
        let pixels = rgb
            .par_iter()
            .zip(frame.rgba().par_chunks_exact(4))
            .map(|(&c, p)| associate(c, f32::from(p[3]) / 255.))
            .collect();
        Ok(Buffer::image(pixels))
    }

    fn run(&self, op: &Op, mut args: impl Iterator<Item = Buffer>) -> Result<Buffer, Error> {
        let mut next = || args.next().expect("validated node arity");
        let (w, h) = (self.frame.width() as usize, self.frame.height() as usize);
        let n = w * h;
        let time = self.time;
        Ok(match op {
            Op::Input => self.frame_source(self.frame)?,
            Op::Plate(i) => {
                self.frame_source(self.plates.get(*i).ok_or(Error::MissingPlate(*i))?)?
            }
            Op::Static(image) => {
                if image.width != self.frame.width() || image.height != self.frame.height() {
                    return Err(Error::Size);
                }
                Buffer::image(
                    image
                        .pixels()
                        .par_iter()
                        .map(|p| associate(p.truncate(), p.w))
                        .collect(),
                )
            }
            Op::Solid(p) => Buffer::image(vec![associate(p.truncate(), p.w); n]),
            Op::Gradient(start, end, a, b) => {
                let d = *end - *start;
                let direction = d / d.length_squared();
                Buffer::image(
                    (0..n)
                        .into_par_iter()
                        .map(|i| {
                            let p = vec2((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
                            a.lerp(*b, (p - *start).dot(direction).clamp(0., 1.))
                                .extend(1.)
                        })
                        .collect(),
                )
            }
            Op::Layers(layers) => {
                let mut pixels = vec![Vec4::ZERO; n];
                super::super::draw_layers(w, h, layers, time, |i, c, a| {
                    pixels[i] = associate(c, a) + pixels[i] * (1. - a);
                })?;
                Buffer::image(pixels)
            }
            Op::Object(id, face) => Buffer::mask(
                self.frame
                    .ids()
                    .par_iter()
                    .zip(self.frame.faces())
                    .map(|(&object, &label)| {
                        if object == *id && face.is_none_or(|f| f == label) {
                            1.
                        } else {
                            0.
                        }
                    })
                    .collect(),
            ),
            Op::Depth(lo, hi) => Buffer::mask(
                self.frame
                    .depth()
                    .par_iter()
                    .map(|&z| {
                        if z.is_finite() {
                            color::smooth(z, *lo, *hi)
                        } else {
                            0.
                        }
                    })
                    .collect(),
            ),
            Op::Matte(matte) => {
                let mask =
                    matte
                        .shape
                        .coverage(w as u32, h as u32, matte.placement.sample(time))?;
                Buffer::mask(
                    mask.data()
                        .par_iter()
                        .map(|&p| {
                            let a = f32::from(p) / 255.;
                            if matte.inverted { 1. - a } else { a }
                        })
                        .collect(),
                )
            }
            Op::Alpha => next().extract(|p| p.w),
            Op::Luma(lo, hi) => next().extract(|p| color::luma(p, *lo, *hi)),
            Op::Invert => {
                let mut v = next().into_mask();
                v.par_iter_mut().for_each(|a| *a = 1. - *a);
                Buffer::mask(v)
            }
            Op::Combine(mode) => {
                let mut a = next().into_mask();
                let Buffer::Mask(b) = next() else {
                    unreachable!()
                };
                a.par_iter_mut().zip(b.par_iter()).for_each(|(x, &y)| {
                    *x = match mode {
                        Combine::Intersect => *x * y,
                        Combine::Union => *x + (1. - *x) * y,
                        Combine::Subtract => *x * (1. - y),
                    };
                });
                Buffer::mask(a)
            }
            Op::Paint(_) | Op::Gray => {
                let Buffer::Mask(a) = next() else {
                    unreachable!()
                };
                Buffer::image(
                    a.par_iter()
                        .map(|&x| match op {
                            Op::Paint(c) => associate(*c, x),
                            _ => Vec3::splat(x).extend(1.),
                        })
                        .collect(),
                )
            }
            Op::Expand(radius) => {
                let mut v = next().into_mask();
                filter::expand(&mut v, w, h, *radius);
                Buffer::mask(v)
            }
            Op::Mask => {
                let mut p = next().into_image();
                let Buffer::Mask(mask) = next() else {
                    unreachable!()
                };
                p.par_iter_mut()
                    .zip(mask.par_iter())
                    .for_each(|(p, &a)| *p *= a);
                Buffer::image(p)
            }
            Op::Mix => {
                let mut a = next().into_image();
                let Buffer::Image(b) = next() else {
                    unreachable!()
                };
                let Buffer::Mask(mask) = next() else {
                    unreachable!()
                };
                a.par_iter_mut()
                    .zip(b.par_iter())
                    .zip(mask.par_iter())
                    .for_each(|((p, &q), &t)| *p = p.lerp(q, t));
                Buffer::image(a)
            }
            Op::Blend(mode) => {
                let mut pixels = next().into_image();
                let Buffer::Image(bg) = next() else {
                    unreachable!()
                };
                pixels
                    .par_iter_mut()
                    .zip(bg.par_iter())
                    .for_each(|(p, &d)| *p = mode.apply(*p, d));
                Buffer::image(pixels)
            }
            Op::Opacity(a) => next().map(|p| p * *a),
            Op::Fade(track) => {
                let a = track.sample(time).clamp(0., 1.);
                next().map(|p| p * a)
            }
            Op::Grade(g) => next().map(g.kernel()),
            Op::Key(k) => next().map(k.kernel()),
            Op::Blur(sigma) => match next() {
                Buffer::Image(v) => {
                    let mut p = Arc::unwrap_or_clone(v);
                    filter::blur(&mut p, w, h, *sigma);
                    Buffer::image(p)
                }
                Buffer::Mask(v) => {
                    let mut p = Arc::unwrap_or_clone(v);
                    filter::blur(&mut p, w, h, *sigma);
                    Buffer::mask(p)
                }
            },
            Op::Directional(d, samples) => {
                let Buffer::Image(src) = next() else {
                    unreachable!()
                };
                Buffer::image(filter::motion(&src, w, h, *d, *samples))
            }
            Op::Transform(placement) => {
                let pose = placement.sample(time);
                match next() {
                    Buffer::Image(p) => Buffer::image(filter::transform(&p, w, h, pose)?),
                    Buffer::Mask(p) => Buffer::mask(filter::transform(&p, w, h, pose)?),
                }
            }
            Op::Glow(g) => {
                let mut pixels = next().into_image();
                g.apply(&mut pixels, w, h);
                Buffer::image(pixels)
            }
        })
    }
}
