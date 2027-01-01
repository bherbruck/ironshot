use super::*;

pub(super) fn compile(kind: &str, p: &mut Params<'_>) -> Result<Op> {
    match kind {
        "blur" => {
            let radius = p.number("radius", 0., 250., f32::NAN)?;
            ensure!(radius.is_finite(), "blur requires radius");
            let clear = p.choice("edge", "clamp", "transparent")?;
            Ok(Box::new(move |im| {
                gaussian(im, 0.5 * radius * im.unit(), clear)
            }))
        }
        "directional_blur" => directional(p),
        "matte_cleanup" => {
            let choke = p.number("choke", -12., 12., 0.)?;
            let feather = p.number("feather", 0., 8., 0.)?;
            let protection = p.unit("edge_protection", 0.5)?;
            Ok(Box::new(move |im| {
                let scale = im.unit();
                morph(im, -choke * scale, false);
                soften(im, feather * scale, protection);
            }))
        }
        "drop_shadow" => shadow(p),
        _ => glow(p),
    }
}

fn directional(p: &mut Params<'_>) -> Result<Op> {
    let length = p.number("length", 0., 160., 0.)?;
    let angle = p.number("angle", -360000., 360000., 0.)?;
    let bias = p.number("bias", -1., 1., 0.)?;
    let clear = p.choice("edge", "clamp", "transparent")?;
    Ok(Box::new(move |im| {
        if length == 0. {
            return;
        }
        let span = (im.scale * Vec2::from_angle((angle % 360.).to_radians()) * length)
            .clamp_length_max(160.);
        // Preintegrate the bilinear reconstruction kernel along the shutter
        // interval. Simpson quadrature is exact inside each crossed cell.
        let mut knots = vec![-0.5 * (1. + bias), 0.5 * (1. - bias)];
        for d in span.to_array() {
            if d.abs() < 1e-6 {
                continue;
            }
            let n = d.abs().ceil() as i32;
            for j in -n..=n {
                let t = j as f32 / d;
                if t > knots[0] && t < knots[1] {
                    knots.push(t)
                }
            }
        }
        knots.sort_unstable_by(f32::total_cmp);
        let mut taps = std::collections::BTreeMap::new();
        for pair in knots.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            for (t, w) in [(a, 1.), ((a + b) * 0.5, 4.), (b, 1.)] {
                let at = t * span;
                let base = at.floor();
                let f = at - base;
                for (x, wx) in [(0, 1. - f.x), (1, f.x)] {
                    for (y, wy) in [(0, 1. - f.y), (1, f.y)] {
                        let weight = (b - a) * w / 6. * wx * wy;
                        if weight > 1e-9 {
                            *taps
                                .entry((base.x as i32 + x, base.y as i32 + y))
                                .or_insert(0.) += weight;
                        }
                    }
                }
            }
        }
        let taps = taps.into_iter().collect::<Vec<_>>();
        im.filter(|src, q, _| {
            taps.iter()
                .map(|&((dx, dy), weight)| src.at(q.x as i32 + dx, q.y as i32 + dy, clear) * weight)
                .sum()
        });
    }))
}

// Halve broad kernels before convolution. Repeated two-pixel boxes and
// bilinear reconstruction contribute part of the requested variance.
fn half(im: &Image, clear: bool) -> Image {
    let w = im.w.div_ceil(2);
    let h = im.h.div_ceil(2);
    let data = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let q = 2. * vec2((i % w) as f32, (i / w) as f32) + 1.;
            im.sample(q, clear)
        })
        .collect();
    Image {
        data,
        w,
        h,
        scale: im.scale * 0.5,
        fitted: im.fitted * 0.5,
    }
}
fn gaussian(im: &mut Image, sigma: f32, clear: bool) {
    let sigma = sigma.min(125.);
    if sigma < 0.1 {
        return;
    }
    if sigma >= 8. && im.w.min(im.h) >= 8 {
        let mut small = half(im, clear);
        gaussian(&mut small, (sigma * sigma - 1.).sqrt() * 0.5, clear);
        im.map(|q, _| small.sample(q * 0.5, clear));
        return;
    }
    let reach = (3. * sigma).ceil() as i32;
    let taps = (-reach..=reach)
        .map(|i| (-0.5 * (i as f32 / sigma).powi(2)).exp())
        .collect::<Vec<_>>();
    let norm = taps.iter().sum::<f32>().recip();
    for (dx, dy) in [(1, 0), (0, 1)] {
        im.filter(|src, q, _| {
            let mut sum = Vec4::ZERO;
            for (d, &weight) in (-reach..=reach).zip(&taps) {
                sum += src.at(q.x as i32 + d * dx, q.y as i32 + d * dy, clear) * weight;
            }
            sum * norm
        });
    }
}

// Carry a donor color only into the newly covered part of a pixel.
fn cover(c: Vec4, a: f32, donor: Vec4) -> Vec4 {
    if a <= c.w {
        premul(straight(c), a)
    } else {
        c + premul(straight(donor), a - c.w)
    }
}
fn disk(radius: f32) -> Vec<(i32, i32, f32)> {
    let n = radius.ceil() as i32;
    let mut offsets = vec![];
    for y in -n..=n {
        for x in -n..=n {
            let d = (x * x + y * y) as f32;
            if d > 0. && d <= radius * radius {
                offsets.push((x, y, d));
            }
        }
    }
    offsets.sort_by(|a, b| a.2.total_cmp(&b.2));
    offsets
}
fn morph(im: &mut Image, spread: f32, clear: bool) {
    if spread == 0. {
        return;
    }
    let radius = spread.abs().min(12.);
    let offsets = disk(radius.ceil());
    let inner = radius.floor().powi(2);
    im.filter(|src, q, c| {
        let (mut best, mut mid) = (c, c);
        for &(x, y, d) in &offsets {
            let tap = src.at(q.x as i32 + x, q.y as i32 + y, clear);
            if (tap.w - best.w) * spread > 0. {
                best = tap;
                if d <= inner {
                    mid = tap
                }
            }
        }
        cover(c, mid.w, mid).lerp(cover(c, best.w, best), radius.fract())
    });
}
fn soften(im: &mut Image, feather: f32, protection: f32) {
    if feather <= 0. {
        return;
    }
    let sigma = feather.clamp(1., 8.) * 0.5;
    let tail = (-4.5f32).exp();
    let mut taps = disk(3. * sigma);
    for (_, _, d) in &mut taps {
        *d = ((-0.5 * *d / (sigma * sigma)).exp() - tail) / (1. - tail);
    }
    im.filter(|src, q, c| {
        let (mut total, mut diff, mut donor) = (1., 0., Vec4::ZERO);
        for &(x, y, weight) in &taps {
            let sample = src.at(q.x as i32 + x, q.y as i32 + y, false);
            let d = sample.w - c.w;
            let w = weight * (1. - protection * d * d).powi(2);
            total += w;
            diff += w * d;
            if d > 0. {
                donor += sample * w
            }
        }
        cover(
            c,
            (c.w + feather.min(1.) * diff / total).clamp(0., 1.),
            donor,
        )
    });
}

fn shadow(p: &mut Params<'_>) -> Result<Op> {
    let radius = p.number("radius", 0., 250., 16.)?;
    let spread = p.number("spread", 0., 12., 0.)?;
    let delta = vec2(p.number("dx", -PX, PX, 0.)?, p.number("dy", -PX, PX, 8.)?);
    let tint = p.rgba("tint", Vec4::W * 0.5)?;
    let opacity = p.unit("opacity", 1.)?;
    let only = p.toggle("shadow_only", false)?;
    let ink = premul(tint.truncate(), opacity * tint.w);
    Ok(Box::new(move |im| {
        let scale = im.scale;
        let mut shadow = Image {
            data: im.data.clone(),
            ..*im
        };
        morph(&mut shadow, spread * im.unit(), true);
        gaussian(&mut shadow, 0.5 * radius * im.unit(), true);
        im.map(|q, c| {
            let shadow = ink * shadow.sample(q - delta * scale, true).w;
            if only {
                shadow
            } else {
                c + shadow * (1. - c.w)
            }
        });
    }))
}

// A scalar image pyramid keeps broad glows linear in pixel count. Each
// level stores three guard pixels so light can spill beyond an edge and
// return when the next octave is reconstructed.
struct Bloom {
    w: usize,
    h: usize,
    pad: usize,
    data: Vec<f32>,
}
impl Bloom {
    fn get(&self, x: i32, y: i32) -> f32 {
        let (x, y) = (
            (x + self.pad as i32) as usize,
            (y + self.pad as i32) as usize,
        );
        let pitch = self.w + 2 * self.pad;
        if x < pitch && y < self.h + 2 * self.pad {
            self.data[x + y * pitch]
        } else {
            0.
        }
    }
    fn reduce(&self) -> Self {
        const FILTER: [f32; 7] = [1., 6., 15., 20., 15., 6., 1.];
        let (w, h) = (self.w.div_ceil(2), self.h.div_ceil(2));
        let data = (0..(w + 6) * (h + 6))
            .into_par_iter()
            .map(|i| {
                let x = (i % (w + 6)) as i32 * 2 - 9;
                let y = (i / (w + 6)) as i32 * 2 - 9;
                let mut sum = 0.;
                for (j, wy) in FILTER.into_iter().enumerate() {
                    let mut line = 0.;
                    for (k, wx) in FILTER.into_iter().enumerate() {
                        line += self.get(x + k as i32, y + j as i32) * wx;
                    }
                    sum += line * wy;
                }
                sum / 4096.
            })
            .collect();
        Self { w, h, pad: 3, data }
    }
    fn expand(&self, x: i32, y: i32) -> f32 {
        fn weights(n: i32) -> &'static [f32] {
            if n % 2 == 0 {
                &[6., 20., 6.]
            } else {
                &[1., 15., 15., 1.]
            }
        }
        let mut sum = 0.;
        for (j, &wy) in weights(y).iter().enumerate() {
            let mut line = 0.;
            for (k, &wx) in weights(x).iter().enumerate() {
                line += self.get(
                    x.div_euclid(2) - 1 + k as i32,
                    y.div_euclid(2) - 1 + j as i32,
                ) * wx;
            }
            sum += line * wy;
        }
        sum / 1024.
    }
    fn pyramid(&self, levels: f32, ratio: f32) -> Self {
        let mut fine = self.reduce();
        if levels <= 1. || (fine.w == 1 && fine.h == 1) {
            return fine;
        }
        let wide = fine.pyramid(levels - 1., ratio);
        let tail = (1..levels.ceil() as i32)
            .map(|i| ratio.powi(i) * (levels - i as f32).min(1.))
            .sum::<f32>();
        let blend = tail / (1. + tail);
        let pitch = fine.w + 6;
        fine.data.par_iter_mut().enumerate().for_each(|(i, value)| {
            let x = (i % pitch) as i32 - 3;
            let y = (i / pitch) as i32 - 3;
            *value += blend * (wide.expand(x, y) - *value);
        });
        fine
    }
}

fn glow(p: &mut Params<'_>) -> Result<Op> {
    let threshold = p.constant("threshold", 0., 1., 0.55)?;
    let knee = p.constant("knee", 0., threshold, threshold.min(0.2))?;
    let tint = p.rgba("tint", Vec4::ONE)?;
    let radius = p.number("radius", 0., 512., 48.)?;
    let ratio = (1. - 2. * p.unit("decay", 0.4)?).exp2();
    let gain = p.number("intensity", 0., 16., 2.)?;
    let power = p.number("alpha_falloff", 0.5, 2., 0.75)?;
    let mix = p.unit("mix", 1.)?;
    let color = tint.truncate().extend(tint.truncate().max_element()) * tint.w;
    Ok(Box::new(move |im| {
        if gain == 0. || radius == 0. || mix == 0. || color.w == 0. {
            return;
        }
        let levels = (0.5 * (1. + (radius * im.unit() * 0.5).powi(2)).log2()).min(8.);
        if levels <= 0. {
            return;
        }
        let data = im
            .data
            .par_iter()
            .map(|c| {
                let d = c.w.min(c.truncate().max_element()) - c.w * threshold;
                let k = c.w * knee;
                d.max((d + k).clamp(0., 2. * k).powi(2) / (4. * k).max(1e-20))
            })
            .collect();
        let w = im.w;
        let bright = Bloom {
            data,
            w,
            h: im.h,
            pad: 0,
        };
        let halo = bright.pyramid(levels, ratio);
        im.data.par_iter_mut().enumerate().for_each(|(i, v)| {
            let light = gain * levels.min(1.) * halo.expand((i % w) as i32, (i / w) as i32);
            let bloom = color * (light / (1. + light)).powf(power);
            let c = v.clamp(Vec4::ZERO, Vec4::splat(v.w));
            *v = v.lerp(c + (Vec4::ONE - c) * bloom, mix);
        });
    }))
}
