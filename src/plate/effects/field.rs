use super::*;

const X: u32 = 0x9e37_79b1;
const Y_STEP: u32 = 0x85eb_ca77;
const Z: u32 = 0xc2b2_ae3d;

// PCG RXS-M-XS. Hash integer lattice sites rather than advancing an RNG,
// so scheduling and the number of Rayon workers cannot affect the output.
fn hash(x: u32) -> u32 {
    let s = x.wrapping_mul(747796405).wrapping_add(2891336453);
    let v = (s ^ (s >> ((s >> 28) + 4))).wrapping_mul(277803737);
    v ^ (v >> 22)
}
fn cell(p: Vec2) -> u32 {
    let c = p.floor().as_ivec2();
    (c.x as u32)
        .wrapping_mul(X)
        .wrapping_add((c.y as u32).wrapping_mul(Y_STEP))
}

fn noise(mut p: Vec3, seed: u32, octaves: u32) -> f32 {
    let mut sum = 0.;
    let mut norm = 0.;
    let mut weight = 1.;
    for _ in 0..octaves {
        let base = cell(p.truncate()).wrapping_add((p.z.floor() as i32 as u32).wrapping_mul(Z));
        let f = p - p.floor();
        let t = f * f * f * (f * (f * 6. - 15.) + 10.);
        let at = |i| (hash(seed ^ i) >> 8) as f32 / 8388608. - 1.;
        let line = |i: u32| at(i) * (1. - t.x) + at(i.wrapping_add(X)) * t.x;
        let layer = |i: u32| line(i) * (1. - t.y) + line(i.wrapping_add(Y_STEP)) * t.y;
        sum += weight * (layer(base) * (1. - t.z) + layer(base.wrapping_add(Z)) * t.z);
        norm += weight;
        weight *= 0.5;
        p *= 2.;
    }
    sum / norm
}

struct Ramp {
    axis: usize,
    start: f32,
    end: f32,
    a: f32,
    b: f32,
    eased: bool,
}
impl Ramp {
    fn parse(v: &Value) -> Result<Self> {
        let mut p = Params::new(v, 0.)?;
        let r = Self {
            axis: usize::from(!p.choice("axis", "y", "x")?),
            start: p.constant("start", -PX, PX, 0.)?,
            end: p.constant("end", -PX, PX, 0.)?,
            a: p.constant("start_strength", 0., 1., 1.)?,
            b: p.constant("end_strength", 0., 1., 1.)?,
            eased: p.toggle("smooth", false)?,
        };
        p.finish()?;
        Ok(r)
    }
    fn value(&self, q: Vec2) -> f32 {
        let width = self.end - self.start;
        if width.abs() <= 1e-6 {
            return 1.;
        }
        let t = ((q[self.axis] - self.start) / width).clamp(0., 1.);
        self.a + (self.b - self.a) * if self.eased { smooth(t) } else { t }
    }
}

pub(super) fn compile(kind: &str, p: &mut Params<'_>) -> Result<Op> {
    let seed = p.integer("seed", u32::MAX, 0)?;
    if kind == "film_grain" {
        return grain(p, seed);
    }
    let size = vec2(
        p.number("scale_x", 1., PX, 64.)?,
        p.number("scale_y", 1., PX, 64.)?,
    );
    let time = p.number("evolution", -PX, PX, 0.)?;
    let octaves = p.integer("octaves", 8, 4)?;
    if kind == "fractal_noise" {
        let amount = p.unit("amount", 1.)?;
        return Ok(Box::new(move |im| {
            if octaves == 0 || amount == 0. {
                return;
            }
            let scale = size * im.scale;
            im.map(|q, v| {
                let grey = 0.5 + 0.5 * noise((q / scale).extend(time), seed, octaves);
                v.lerp(premul(Vec3::splat(grey), v.w), amount)
            });
        }));
    }
    let delta = vec2(
        p.number("dx", -8192., 8192., 0.)?,
        p.number("dy", -8192., 8192., 0.)?,
    );
    let clear = p.choice("edge", "clamp", "transparent")?;
    let ramp = p.get("ramp").map(Ramp::parse).transpose()?;
    Ok(Box::new(move |im| {
        if octaves == 0 || delta == Vec2::ZERO {
            return;
        }
        im.filter(|src, q, v| {
            let pos = q / src.scale;
            let strength = ramp.as_ref().map_or(1., |r| r.value(pos));
            if strength == 0. {
                return v;
            }
            let at = (pos / size).extend(time);
            let d = vec2(
                noise(at, seed, octaves),
                noise(at, seed ^ 0x68bc21eb, octaves),
            );
            src.sample(q + delta * d * src.scale * strength, clear)
        });
    }))
}

fn dyes(q: Vec2, seed: u32) -> Vec3 {
    let c = cell(q);
    let f = q - q.floor();
    let knot = |i: u32| {
        let a = hash(i ^ seed);
        let b = hash(i ^ seed ^ 0x6c8e9cf5);
        let lane = |shift: u32| ((a >> shift) & 1023) as f32 - ((b >> shift) & 1023) as f32;
        vec3(lane(0), lane(10), lane(20)) * 0.002392081
    };
    let row = |k: u32| knot(k).lerp(knot(k.wrapping_add(X)), f.x);
    let variance = Vec2::ONE - 2. * f * (Vec2::ONE - f);
    row(c).lerp(row(c.wrapping_add(Y_STEP)), f.y) / (variance.x * variance.y).sqrt()
}

fn grain(p: &mut Params<'_>, seed: u32) -> Result<Op> {
    let amount = p.unit("amount", 1.)?;
    let luma = p.number("luma", 0., 0.08, 0.01)? * amount;
    let chroma = p.number("chroma", 0., 0.08, 0.002)? * amount;
    let size = p.number("size", 0.6, 4., 1.)?;
    let coarse = p.unit("coarse", 0.25)?;
    let shadows = p.unit("shadows", 0.65)?;
    let highlights = p.unit("highlights", 0.85)?;
    let response = p.unit("response", 1.)?;
    let key = seed ^ hash(p.time.floor() as u32);
    Ok(Box::new(move |im| {
        let scale = size * im.scale;
        im.map(|q, v| {
            let c = straight(v);
            let y = c.max_element();
            if c.min_element() < 0. || y > 1. || y == 0. {
                return v;
            }
            let pos = q / scale;
            let fine = pos * 0.9238795 + pos.perp() * 0.38268343;
            let wide = (pos * 0.7933533 - pos.perp() * 0.6087614) / 2.4;
            let n = (1. - coarse).sqrt() * dyes(fine, key)
                + coarse.sqrt() * dyes(wide, key ^ 0xb5297a4d);
            let t = y / (y + 0.18);
            let w = (y / 0.18).sqrt()
                * (1. + response * (4. * t * (1. - t) - 1.))
                * (1. - shadows * (1. - smooth(y / 0.18)))
                * (1. - highlights * smooth((y - 0.18) / 0.82));
            let dye = vec3(n.y, -(Y.x * n.y + Y.z * n.z) / Y.y, n.z);
            let delta = (luma * n.x + chroma * dye) * w;
            let room = c.min(Vec3::ONE - c);
            premul(c + delta.clamp(-room, room), v.w)
        });
    }))
}
