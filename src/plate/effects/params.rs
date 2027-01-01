use super::*;
use serde_json::Map;

pub(super) struct Params<'a> {
    fields: &'a Map<String, Value>,
    names: Vec<&'static str>,
    pub time: f64,
}
impl<'a> Params<'a> {
    pub fn new(v: &'a Value, time: f64) -> Result<Self> {
        Ok(Self {
            fields: v.as_object().context("expected an effect object")?,
            names: vec![],
            time,
        })
    }
    pub fn get(&mut self, name: &'static str) -> Option<&'a Value> {
        self.names.push(name);
        self.fields.get(name)
    }
    pub fn finish(self) -> Result<()> {
        for k in self.fields.keys() {
            ensure!(self.names.contains(&k.as_str()), "unknown effect field {k}");
        }
        Ok(())
    }
    pub fn number(&mut self, name: &'static str, lo: f32, hi: f32, default: f32) -> Result<f32> {
        let Some(v) = self.get(name) else {
            return Ok(default);
        };
        sample(v, self.time, lo, hi, false).with_context(|| name)
    }
    pub fn constant(&mut self, name: &'static str, lo: f32, hi: f32, default: f32) -> Result<f32> {
        let Some(v) = self.get(name) else {
            return Ok(default);
        };
        number(v, lo, hi).with_context(|| name)
    }
    pub fn integer(&mut self, name: &'static str, hi: u32, default: u32) -> Result<u32> {
        let Some(v) = self.get(name) else {
            return Ok(default);
        };
        let x = v
            .as_u64()
            .filter(|&x| x <= u64::from(hi))
            .with_context(|| format!("{name} must be an integer in 0..={hi}"))?;
        Ok(x as u32)
    }
    pub fn unit(&mut self, name: &'static str, default: f32) -> Result<f32> {
        self.number(name, 0., 1., default)
    }
    pub fn toggle(&mut self, name: &'static str, animated: bool) -> Result<bool> {
        self.toggle_or(name, animated, false)
    }
    pub fn toggle_or(&mut self, name: &'static str, animated: bool, default: bool) -> Result<bool> {
        let Some(v) = self.get(name) else {
            return Ok(default);
        };
        if animated && v.is_array() {
            return Ok(sample(v, self.time, 0., 1., true).with_context(|| name)? != 0.);
        }
        v.as_bool()
            .with_context(|| format!("{name} must be boolean"))
    }
    pub fn choice(&mut self, name: &'static str, a: &str, b: &str) -> Result<bool> {
        let Some(v) = self.get(name) else {
            return Ok(false);
        };
        ensure!(v == a || v == b, "{name} must be {a} or {b}");
        Ok(v == b)
    }
    pub fn rgb(&mut self, name: &'static str, lo: f32, hi: f32, default: Vec3) -> Result<Vec3> {
        let Some(v) = self.get(name) else {
            return Ok(default);
        };
        Ok(Vec3::from_array(array(v, lo, hi).with_context(|| name)?))
    }
    pub fn rgba(&mut self, name: &'static str, default: Vec4) -> Result<Vec4> {
        let Some(v) = self.get(name) else {
            return Ok(default);
        };
        if v.as_array().is_some_and(|x| x.len() == 3) {
            Ok(Vec3::from_array(array(v, 0., 1.)?).extend(1.))
        } else {
            Ok(Vec4::from_array(array(v, 0., 1.)?))
        }
    }
}

fn number(v: &Value, lo: f32, hi: f32) -> Result<f32> {
    let x = v.as_f64().context("expected number")? as f32;
    ensure!((lo..=hi).contains(&x), "number must be {lo}..={hi}");
    Ok(x)
}
pub(super) fn array<const N: usize>(v: &Value, lo: f32, hi: f32) -> Result<[f32; N]> {
    let items = v
        .as_array()
        .filter(|x| x.len() == N)
        .with_context(|| format!("expected {N} numbers"))?;
    let mut values = [0.; N];
    for (dst, item) in values.iter_mut().zip(items) {
        *dst = number(item, lo, hi)?
    }
    Ok(values)
}

enum Ease {
    Linear,
    Hold,
    Smooth,
    Bezier([f32; 4]),
}
impl Ease {
    fn weight(self, t: f32) -> f32 {
        if t == 0. {
            return 0.;
        }
        match self {
            Self::Linear => t,
            Self::Hold => 0.,
            Self::Smooth => smooth(t),
            Self::Bezier([x1, y1, x2, y2]) => {
                let cubic = |v: f32, a, b| v * (3. * (1. - v) * ((1. - v) * a + v * b) + v * v);
                let (mut l, mut r) = (0., 1.);
                for _ in 0..24 {
                    let u = (l + r) * 0.5;
                    if cubic(u, x1, x2) < t { l = u } else { r = u }
                }
                cubic((l + r) * 0.5, y1, y2)
            }
        }
    }
}

// Bloodshot attaches easing to the outgoing segment. Keys may lie outside
// the clip after trimming. Retain the first and last value beyond the keys.
fn sample(v: &Value, time: f64, lo: f32, hi: f32, boolean: bool) -> Result<f32> {
    let Some(keys) = v.as_array() else {
        return number(v, lo, hi);
    };
    ensure!((1..=65536).contains(&keys.len()), "expected 1..=65536 keys");
    let mut prev = None;
    let mut result = None;
    for (i, k) in keys.iter().enumerate() {
        let mut key = Params::new(k, time)?;
        let at = key
            .get("at")
            .and_then(Value::as_i64)
            .filter(|x| x.unsigned_abs() < (1 << 53))
            .context("key.at must be a safe integer")? as f64;
        let value = key.get("value").context("missing key.value")?;
        let x = if boolean {
            f32::from(value.as_bool().context("expected boolean hold key")?)
        } else {
            number(value, lo, hi)?
        };
        let mode = match key.get("ease") {
            None => {
                if boolean {
                    "hold"
                } else {
                    "linear"
                }
            }
            Some(v) => v.as_str().context("invalid ease")?,
        };
        ensure!(!boolean || mode == "hold", "boolean keys require hold");
        let ease = match mode {
            "linear" => Ease::Linear,
            "hold" => Ease::Hold,
            "smooth" => Ease::Smooth,
            "bezier" => Ease::Bezier(array(key.get("bezier").context("missing bezier")?, 0., 1.)?),
            _ => bail!("unknown ease {mode}"),
        };
        if i == 0
            && !boolean
            && let Some(range) = key.get("audio_range")
        {
            let mut a = Params::new(range, time)?;
            for name in ["quiet", "loud"] {
                number(a.get(name).context("incomplete audio range")?, lo, hi)?;
            }
            a.finish()?;
        }
        key.finish()?;
        if let Some((t0, x0, curve)) = prev {
            ensure!(at > t0, "key frames must increase");
            if result.is_none() && time < at {
                let u = Ease::weight(curve, ((time - t0) / (at - t0)) as f32);
                result = Some(x0 + (x - x0) * u);
            }
        } else if time < at {
            result = Some(x)
        }
        prev = Some((at, x, ease));
    }
    Ok(result.unwrap_or_else(|| prev.unwrap().1))
}
