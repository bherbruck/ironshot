//! Transfer exposed backdrop light onto the inside of the foreground edge.
//! The two filters measure different things. The radius sets where donors
//! come from, while edge_width controls which foreground pixels receive light.
use super::*;

pub(super) struct Wrap {
    strength: f32,
    radius: f32,
    edge_width: f32,
    slope: f32,
    lighten: bool,
    matte: bool,
}

impl Wrap {
    pub fn parse(p: &mut Params<'_>) -> Result<Self> {
        Ok(Self {
            strength: p.unit("strength", 0.75)?,
            radius: p.number("radius", 0., 64., 24.)?,
            edge_width: p.number("edge_width", 0., 64., 12.)?,
            slope: (-2. * p.number("bias", -1., 1., 0.)?).exp2(),
            lighten: p.toggle_or("only_lighten", true, true)?,
            matte: p.toggle("matte", true)?,
        })
    }

    pub fn apply(
        &self,
        image: &mut Image,
        inverse: Affine2,
        backdrop: Option<&Frame>,
    ) -> Result<()> {
        let frame = backdrop.context("light_wrap needs the accumulated backdrop")?;
        let (width, height) = (image.w, image.h);
        ensure!(
            frame.width() as usize == width && frame.height() as usize == height,
            "light_wrap backdrop size differs from clip"
        );
        let src = Backdrop {
            rgb: frame
                .linear()
                .context("light_wrap requires a linear backdrop")?,
            rgba: frame.rgba().as_chunks::<4>().0,
            width,
            height,
        };
        let scale = image.scale;
        let forward = inverse.inverse();
        ensure!(forward.is_finite(), "singular light_wrap transform");
        let radius = (image.unit() * self.radius).min(64.);
        let edge = (image.unit() * self.edge_width).min(64.);
        let strength = self.strength * radius.min(1.);
        if strength == 0. || edge == 0. || image.data.iter().all(|v| v.w >= 1.) {
            if self.matte {
                image.data.par_iter_mut().for_each(|v| *v = Vec4::W * v.w);
            }
            return Ok(());
        }
        let kernel = kernel(radius, edge);
        // Keep only a strip of horizontal results plus the vertical halo.
        // Adjacent strips share the overlap, so each donor is sampled once.
        // The write pass never changes alpha, the sole foreground input.
        const STRIP: usize = 256;
        let reach = kernel.len() - 1;
        let mut rows = vec![Cell::default(); width * height.min(STRIP + 2 * reach)];
        let (mut start, mut ready) = (0, 0);
        for top in (0..height).step_by(STRIP) {
            let bottom = (top + STRIP).min(height);
            let first = top.saturating_sub(reach);
            let end = (bottom + reach).min(height);
            rows.copy_within((first - start) * width..(ready - start) * width, 0);
            start = first;
            rows[(ready - first) * width..(end - first) * width]
                .par_chunks_mut(width)
                .enumerate()
                .for_each_init(
                    || vec![Cell::default(); width],
                    |donors, (offset, line)| {
                        let y = ready + offset;
                        for (x, sample) in donors.iter_mut().enumerate() {
                            let a = image.data[y * width + x].w.clamp(0., 1.);
                            let light = if a < 1. {
                                // The clip has not been posed yet. Follow the forward
                                // transform into the existing output-space backdrop.
                                let back = if inverse == Affine2::IDENTITY {
                                    src.pixel(y * width + x)
                                } else {
                                    let q = vec2(x as f32, y as f32) + 0.5;
                                    src.sample(forward.transform_point2(q / scale) * scale)
                                };
                                back * (1. - a)
                            } else {
                                Vec4::ZERO
                            };
                            *sample = Cell {
                                light,
                                mass: vec2(1. - a, a),
                            };
                        }
                        for (x, value) in line.iter_mut().enumerate() {
                            *value = filter(&kernel, x, width, |i| donors[i]);
                        }
                    },
                );
            ready = end;
            image.data[top * width..bottom * width]
                .par_chunks_mut(width)
                .enumerate()
                .for_each(|(y, line)| {
                    for (x, c) in line.iter_mut().enumerate() {
                        if c.w <= 0. {
                            continue;
                        }
                        let filtered =
                            filter(&kernel, top + y, height, |i| rows[(i - first) * width + x]);
                        let edge = (2. * (c.w - filtered.mass.y)).clamp(0., 1.);
                        let light = filtered.light;
                        let amount = if edge < 4e-6 {
                            0.
                        } else {
                            strength * edge / (edge + (1. - edge) * self.slope)
                        };
                        // Normalize by exposed foreground area, not by the alpha of
                        // the donor. A translucent donor transfers less energy.
                        let gain = amount / filtered.mass.x.max(light.w).max(1. / 32.);
                        let rgb = if self.matte {
                            Vec3::splat(c.w * gain * light.w)
                        } else {
                            let delta = c.w * light.truncate() - light.w * c.truncate();
                            let change = if self.lighten {
                                delta.max(Vec3::ZERO)
                            } else {
                                delta
                            };
                            c.truncate() + gain * change
                        };
                        *c = rgb.extend(c.w);
                    }
                });
        }
        Ok(())
    }
}

#[derive(Default, Clone, Copy)]
struct Cell {
    light: Vec4,
    mass: Vec2,
}

fn kernel(radius: f32, edge: f32) -> Vec<Vec2> {
    let reach = radius.max(edge).ceil() as usize;
    let r = vec2(radius, edge) + 1.;
    let mut norm = Vec2::ZERO;
    let mut taps = Vec::with_capacity(reach + 1);
    for i in 0..=reach {
        let t = i as f32 / r;
        let v = (Vec2::ONE - t * t).max(Vec2::ZERO);
        norm += v * v * if i == 0 { 1. } else { 2. };
        taps.push(v * v);
    }
    for tap in &mut taps {
        *tap /= norm;
    }
    taps
}

fn filter(weights: &[Vec2], at: usize, size: usize, sample: impl Fn(usize) -> Cell) -> Cell {
    let center = sample(at);
    let mut out = Cell {
        light: center.light * weights[0].x,
        mass: center.mass * weights[0],
    };
    for (i, &w) in weights.iter().enumerate().skip(1) {
        let a = sample(at.saturating_sub(i));
        let b = sample((at + i).min(size - 1));
        out.light += (a.light + b.light) * w.x;
        out.mass += (a.mass + b.mass) * w;
    }
    out
}

struct Backdrop<'a> {
    rgb: &'a [Vec3],
    rgba: &'a [[u8; 4]],
    width: usize,
    height: usize,
}
impl Backdrop<'_> {
    fn pixel(&self, i: usize) -> Vec4 {
        premul(self.rgb[i], self.rgba[i][3] as f32 / 255.)
    }

    fn sample(&self, p: Vec2) -> Vec4 {
        let q = p - 0.5;
        if q.x <= -1. || q.y <= -1. || q.x >= self.width as f32 || q.y >= self.height as f32 {
            return Vec4::ZERO;
        }
        let base = q.floor();
        let t = q - base;
        let read = |dx: i32, dy: i32| {
            let x = (base.x as i32 + dx) as usize;
            let y = (base.y as i32 + dy) as usize;
            if x >= self.width || y >= self.height {
                return Vec4::ZERO;
            }
            self.pixel(y * self.width + x)
        };
        let row = |y| read(0, y).lerp(read(1, y), t.x);
        row(0).lerp(row(1), t.y)
    }
}
