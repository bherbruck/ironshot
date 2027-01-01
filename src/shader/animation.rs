//! Animation changes constants only. Group tracks by node so a color ramp
//! with several moving stops is compiled once per pose in original stop order.
use super::{
    Graph, ShaderError,
    parse::{Fields, array, number},
};
use serde_json::Value;
use std::{collections::BTreeMap, f32::consts::TAU};

type Result<T> = std::result::Result<T, ShaderError>;

pub(super) struct Animation {
    clip: usize,
    duration: f32,
    // None addresses the Principled outputs. Only animated nodes have records.
    records: BTreeMap<Option<usize>, Record>,
    pub(super) animates_normal: bool,
}

struct Record {
    fields: Value,
    tracks: Vec<Track>,
}

struct Track {
    field: String,
    stop: Option<usize>,
    component: Option<usize>,
    step: bool,
    keys: Vec<Key>,
}

struct Key {
    time: f32,
    // A ramp stop [position, r, g, b, a] is the widest possible target.
    data: [f32; 5],
}

fn index(s: &str) -> Result<usize> {
    s.parse::<usize>()
        .ok()
        .filter(|i| i.to_string() == s)
        .ok_or_else(|| ShaderError::new("expected a decimal index"))
}

fn validate_key(field: &str, x: f32) -> Result<()> {
    let valid = match field {
        "ior" | "coat_ior" => x >= 1.,
        "coat" | "coat_roughness" | "stops" => (0.0..=1.0).contains(&x),
        "anisotropy" => x.abs() <= 1.,
        "anisotropy_rotation" => (x * TAU).is_finite(),
        _ => true,
    };
    if !valid {
        return Err(ShaderError::new(format!("invalid {field} key value")));
    }
    Ok(())
}

struct Target<'a> {
    owner: Option<usize>,
    source: &'a Value,
    field: &'a str,
    stop: Option<usize>,
    component: Option<usize>,
    width: usize,
}

impl<'a> Target<'a> {
    fn resolve(path: &'a str, nodes: &'a [Value], outputs: &'a Value) -> Result<Self> {
        if path.len() > 96 {
            return Err(ShaderError::new("animation path exceeds 96 bytes"));
        }
        let mut parts = path.split('.');
        let (owner, source) = match parts.next() {
            Some("outputs") => (None, outputs),
            Some("nodes") => {
                let j = index(parts.next().unwrap_or_default())?;
                (
                    Some(j),
                    nodes
                        .get(j)
                        .ok_or_else(|| ShaderError::new("animation node index out of bounds"))?,
                )
            }
            _ => {
                return Err(ShaderError::new(
                    "animation paths start with outputs or nodes",
                ));
            }
        };
        let field = parts.next().unwrap_or_default();
        let stop = if field == "stops" {
            Some(index(parts.next().unwrap_or_default())?)
        } else {
            None
        };
        let component = parts.next().map(index).transpose()?;
        let target = source.get(field).and_then(|v| match stop {
            Some(j) => v.get(j),
            None => Some(v),
        });
        let width = match target {
            Some(Value::Number(_)) if component.is_none() && field != "channel" => 1,
            Some(Value::Array(a)) if (3..=5).contains(&a.len()) => a.len(),
            _ => 0,
        };
        if width == 0 || component.is_some_and(|j| j >= width) || parts.next().is_some() {
            return Err(ShaderError::new(format!(
                "'{path}' must address an existing numeric constant"
            )));
        }
        Ok(Self {
            owner,
            source,
            field,
            stop,
            component,
            width,
        })
    }

    fn keys(&self, keys: &[Value], duration: f32) -> Result<Vec<Key>> {
        let Self {
            field,
            component,
            width,
            ..
        } = *self;
        let mut parsed = Vec::with_capacity(keys.len());
        let mut previous = -1.;
        for key in keys {
            let [t, value] = array::<2>(key)?;
            let time = number(t)?;
            if time < 0. || time > duration || time <= previous {
                return Err(ShaderError::new("key times must increase within the clip"));
            }
            previous = time;
            let mut data = [0.; 5];
            if component.is_some() || width == 1 {
                data[0] = number(value)?;
            } else {
                let values = value
                    .as_array()
                    .filter(|v| v.len() == width)
                    .ok_or_else(|| ShaderError::new(format!("expected {width} components")))?;
                for (dst, src) in data.iter_mut().zip(values) {
                    *dst = number(src)?;
                }
            }
            if component.unwrap_or_default() == 0 {
                validate_key(field, data[0])?;
            }
            parsed.push(Key { time, data });
        }
        Ok(parsed)
    }
}

impl Animation {
    pub(super) fn new(value: &Value, nodes: &[Value], outputs: &Value) -> Result<Self> {
        let mut spec = Fields::new(value, &[])?;
        let clip = spec
            .require("clip")?
            .as_u64()
            .and_then(|i| u32::try_from(i).ok())
            .ok_or_else(|| ShaderError::new("animation clip must be a nonnegative 32-bit index"))?
            as usize;
        let duration = number(spec.require("duration")?)?;
        if duration <= 0. {
            return Err(ShaderError::new("animation duration must be positive"));
        }
        let tracks = spec
            .require("tracks")?
            .as_array()
            .filter(|v| (1..=4096).contains(&v.len()))
            .ok_or_else(|| ShaderError::new("expected 1 to 4096 animation tracks"))?;
        spec.finish()?;

        let mut result = Self {
            clip,
            duration,
            records: BTreeMap::new(),
            animates_normal: false,
        };
        let mut budget = 262_144usize;
        let mut occupied = BTreeMap::new();
        for (i, value) in tracks.iter().enumerate() {
            let mut track = Fields::new(value, &[])?;
            let path = track.text("path", "")?;
            let target = Target::resolve(path, nodes, outputs)
                .map_err(|e| ShaderError::new(format!("track {i}: {e}")))?;
            let Target {
                owner,
                source,
                field,
                stop,
                component,
                width,
            } = target;
            let mask = component.map_or((1u8 << width) - 1, |j| 1u8 << j);
            let used = occupied.entry((owner, field, stop)).or_insert(0u8);
            if *used & mask != 0 {
                return Err(ShaderError::new(format!(
                    "overlapping animation tracks at '{path}'"
                )));
            }
            *used |= mask;
            let step = match track.text("interpolation", "LINEAR")? {
                "STEP" => true,
                "LINEAR" => false,
                _ => return Err(ShaderError::new("expected LINEAR or STEP interpolation")),
            };
            let keys = track
                .require("keys")?
                .as_array()
                .filter(|a| !a.is_empty() && a.len() <= budget)
                .ok_or_else(|| {
                    ShaderError::new("each track needs keys, with at most 262144 keys per graph")
                })?;
            track.finish()?;
            budget -= keys.len();
            let parsed = target
                .keys(keys, duration)
                .map_err(|e| ShaderError::new(format!("'{path}': {e}")))?;
            result.animates_normal |= owner.is_none() && field == "normal";
            let record = result.records.entry(owner).or_insert_with(|| Record {
                // The image's vector input is the only numeric field. Never
                // retain a second copy of its encoded PNG or JPEG.
                fields: if source["op"] == "image" {
                    serde_json::json!({"vector":source["vector"]})
                } else {
                    source.clone()
                },
                tracks: Vec::new(),
            });
            record.tracks.push(Track {
                field: field.into(),
                stop,
                component,
                step,
                keys: parsed,
            });
        }
        Ok(result)
    }

    pub(super) fn apply(&self, graph: &mut Graph, time: f32) -> Result<()> {
        let time = time.clamp(0., self.duration);
        for (&owner, record) in &self.records {
            let mut fields = record.fields.clone();
            for track in &record.tracks {
                track.write(&mut fields, time);
            }
            graph.rebind(owner, &fields)?;
        }
        Ok(())
    }
}

impl Track {
    fn write(&self, fields: &mut Value, time: f32) {
        let next = self.keys.partition_point(|key| key.time <= time);
        let a = &self.keys[next.saturating_sub(1)];
        let b = self.keys.get(next).unwrap_or(a);
        // Widen before subtracting so opposite-sign finite endpoints never
        // overflow. STEP holds the previous value up to the exact next key.
        let t = if self.step || a.time == b.time {
            0.
        } else {
            (f64::from(time) - f64::from(a.time)) / (f64::from(b.time) - f64::from(a.time))
        };
        let sample =
            |i: usize| Value::from((1. - t) * f64::from(a.data[i]) + t * f64::from(b.data[i]));
        let mut dest = &mut fields[&self.field];
        if let Some(i) = self.stop {
            dest = &mut dest[i];
        }
        if let Some(i) = self.component {
            dest = &mut dest[i];
        }
        if let Value::Array(lanes) = dest {
            for (i, lane) in lanes.iter_mut().enumerate() {
                *lane = sample(i);
            }
        } else {
            *dest = sample(0);
        }
    }
}

impl Graph {
    /// The bound animation clip index and duration in seconds, if animated.
    pub fn animation(&self) -> Option<(usize, f32)> {
        self.animation.as_ref().map(|a| (a.clip, a.duration))
    }

    /// Resolve numeric tracks at clip-local seconds, holding the first and
    /// last keys beyond their range. The returned graph has no active tracks.
    /// Sampling different times on the original graph is order-independent.
    pub fn at(&self, time: f32) -> Result<Graph> {
        if !time.is_finite() {
            return Err(ShaderError::new("animation time must be finite"));
        }
        let mut pose = self.clone();
        if let Some(animation) = pose.animation.take() {
            animation.apply(&mut pose, time)?;
        }
        Ok(pose)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Vec2, Vec3};
    use serde_json::json;

    fn program() -> Value {
        json!({
            "version":1,"size":[4,4],
            "nodes":[
                {"op":"uv"},
                {"op":"mapping","vector":{"node":0},"location":[0,0,0]},
                {"op":"separate","value":{"node":1},"channel":0}
            ],
            "outputs":{"base_color":{"node":1},"roughness":0.9,"coat":0,"anisotropy_rotation":0},
            "animation":{"clip":3,"duration":4,"tracks":[
                {"path":"nodes.1.location","keys":[[1,[0.25,0,0]],[3,[0.75,0,1]]]},
                {"path":"outputs.roughness","interpolation":"STEP","keys":[[0,0.1],[2,0.8]]},
                {"path":"outputs.coat","keys":[[0,0],[4,1]]},
                {"path":"outputs.anisotropy_rotation","keys":[[0,0],[2,0.25]]}
            ]}
        })
    }

    #[test]
    fn seeking_resolves_only_the_requested_pose() {
        let graph = Graph::from_json(&program()).unwrap();
        assert_eq!(graph.animation(), Some((3, 4.)));
        assert!(graph.uses_uv());
        assert_eq!(graph.sample(Vec2::ZERO).unwrap().base_color, 0.25 * Vec3::X);
        let pose = graph.at(2.).unwrap();
        assert_eq!(pose.animation(), None);
        assert_eq!(
            pose.sample(Vec2::ZERO).unwrap().base_color,
            Vec3::new(0.5, 0., 0.5)
        );
        assert_eq!(pose.rotation(), Some(TAU * 0.25));
        let (material, maps) = pose.bake().unwrap();
        assert_eq!(material.roughness, 0.8);
        assert_eq!(material.clearcoat, 0.5);
        assert!(maps.base_color.is_some());
        assert_eq!(
            graph.at(8.).unwrap().sample(Vec2::ZERO).unwrap().base_color,
            Vec3::new(0.75, 0., 1.)
        );
        assert_eq!(
            graph.at(-1.).unwrap().sample(Vec2::ZERO).unwrap().roughness,
            0.1
        );
        assert_eq!(
            graph
                .at(1.99)
                .unwrap()
                .sample(Vec2::ZERO)
                .unwrap()
                .roughness,
            0.1
        );
        assert_eq!(graph.bake().unwrap().0.clearcoat, 0.);
        assert!(graph.at(f32::NAN).is_err());
    }

    #[test]
    fn ramp_stops_keep_identity_when_their_order_changes() {
        let graph = Graph::from_json(&json!({
            "version":1,"size":[1,1],"nodes":[
                {"op":"ramp","factor":0,"stops":[[0,1,0,0,1],[1,0,0,1,1]]}
            ],"outputs":{"base_color":{"node":0},"normal":[0,0,1]},
            "animation":{"clip":0,"duration":1,"tracks":[
                {"path":"nodes.0.stops.0","keys":[[0,[0,1,0,0,1]],[1,[1,1,0,0,1]]]},
                {"path":"nodes.0.stops.1.0","keys":[[0,1],[1,0]]},
                {"path":"nodes.0.stops.1.2","keys":[[0,2]]},
                {"path":"outputs.normal.0","keys":[[0,0],[1,1]]}
            ]}
        }))
        .unwrap();
        assert_eq!(graph.max_maps(), 2);
        assert!(graph.uses_uv());
        assert!(graph.bake().unwrap().1.normal.is_none());
        assert_eq!(graph.sample(Vec2::ZERO).unwrap().base_color, Vec3::X);
        let end = graph.at(1.).unwrap();
        assert_eq!(
            end.sample(Vec2::ZERO).unwrap().base_color,
            Vec3::Y + Vec3::Z
        );
        assert!(end.bake().unwrap().1.normal.is_some());
    }

    #[test]
    fn image_coordinates_animate_without_decoding_again() {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        use image::{ImageFormat, RgbaImage};
        use std::io::Cursor;
        let pixels = RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 255]).unwrap();
        let mut png = Cursor::new(Vec::new());
        pixels.write_to(&mut png, ImageFormat::Png).unwrap();
        let graph = Graph::from_json(&json!({
            "version":1,"size":[1,1],"nodes":[
                {"op":"image","vector":[0,0,0],"data":STANDARD.encode(png.into_inner()),"interpolation":"Closest"}
            ],"outputs":{"emission":{"node":0}},
            "animation":{"clip":0,"duration":2,"tracks":[
                {"path":"nodes.0.vector.0","keys":[[0,0.25],[2,0.75]]}
            ]}
        })).unwrap();
        assert!(!graph.uses_uv());
        assert_eq!(graph.image_pixels(), 2);
        assert_eq!(graph.sample(Vec2::ZERO).unwrap().emission, Vec3::X);
        assert_eq!(
            graph.at(2.).unwrap().sample(Vec2::ZERO).unwrap().emission,
            Vec3::Y
        );
    }

    #[test]
    fn rejects_structural_edits_and_invalid_later_keys_up_front() {
        for bad in [
            json!({"path":"size.1","keys":[[0,2]]}),
            json!({"path":"nodes.1.vector.node","keys":[[0,1]]}),
            json!({"path":"nodes.1.vector","keys":[[0,1]]}),
            json!({"path":"nodes.1.op","keys":[[0,2]]}),
            json!({"path":"nodes.2.channel","keys":[[0,1]]}),
            json!({"path":"nodes.1.location.3","keys":[[0,1]]}),
            json!({"path":"nodes.1.location","keys":[[0,[1,2,3]],[1,1]]}),
            json!({"path":"outputs.coat","keys":[[0,0],[1,2]]}),
            json!({"path":"outputs.coat","keys":[[0,0],[1,1e300]]}),
            json!({"path":"outputs.coat","keys":[[1,0],[1,1]]}),
            json!({"path":"outputs.coat","keys":[[0,1],[5,1]]}),
            json!({"path":"outputs.coat","keys":[]}),
            json!({"path":"outputs.coat","keys":[[0,1]],"interpolation":"BOUNCE"}),
            json!({"path":"outputs.coat","keys":[[0,1]],"unexpected":0}),
        ] {
            let mut doc = program();
            doc["animation"]["tracks"] = json!([bad]);
            assert!(Graph::from_json(&doc).is_err(), "{bad}");
        }
        let mut doc = program();
        doc["animation"]["tracks"][1] = json!({"path":"nodes.1.location.0","keys":[[1,0]]});
        assert!(Graph::from_json(&doc).is_err());
    }

    #[test]
    fn rejects_malformed_clip_metadata_and_excess_tracks() {
        let mut doc = program();
        for (field, value) in [
            ("clip", json!(-1)),
            ("clip", json!(1.2)),
            ("duration", json!(0)),
            ("duration", json!(1e300)),
            ("tracks", json!([])),
            ("tracks", Value::Array(vec![Value::Null; 4097])),
            ("extra", json!(true)),
        ] {
            doc["animation"][field] = value;
            assert!(Graph::from_json(&doc).is_err(), "{field}");
            doc = program();
        }
    }
}
