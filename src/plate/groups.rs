//! Parent transforms and isolated layers on the absolute project clock.
use super::{Affine2, Frame, Pixels, Transform, Vec2, vec2};
use anyhow::{Context, Result, ensure};
use ironshot::edit::BlendMode;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Group {
    parent: Option<String>,
    #[serde(default)]
    transform: Transform,
    #[serde(default)]
    isolate: bool,
    blend: Option<String>,
    shutter: Option<bool>,
}
impl Group {
    fn at(&self, frame: f64) -> f64 {
        if self.shutter == Some(false) {
            (frame + 0.5).floor()
        } else {
            frame
        }
    }
}
#[derive(Default)]
struct Link {
    inner: Vec<usize>,
    owner: Option<usize>,
}

pub(crate) struct Groups {
    nodes: Vec<Group>,
    names: BTreeMap<String, usize>,
    modes: Vec<BlendMode>,
    links: Vec<Link>,
    canvas: Option<[u32; 2]>,
}
impl Groups {
    pub fn build(map: BTreeMap<String, Group>, canvas: Option<[u32; 2]>) -> Result<Self> {
        ensure!(map.len() <= 4096, "at most 4096 groups");
        let names: BTreeMap<_, _> = map
            .keys()
            .cloned()
            .enumerate()
            .map(|(i, k)| (k, i))
            .collect();
        let nodes: Vec<_> = map.into_values().collect();
        let mut modes = Vec::new();
        for node in &nodes {
            ensure!(
                node.isolate || (node.blend.is_none() && !node.transform.has_opacity()),
                "group opacity and blending require isolate:true"
            );
            if node.isolate
                && let Some([w, h]) = canvas
            {
                ensure!(
                    u64::from(w) * u64::from(h) <= 3840 * 2160,
                    "isolated canvas exceeds 4K"
                );
            }
            node.transform.validate(1_000_000)?;
            modes.push(node.blend.as_deref().unwrap_or("normal").parse()?);
        }
        let mut links = Vec::new();
        for i in 0..nodes.len() {
            let mut link = Link::default();
            let mut seen = BTreeSet::new();
            let mut next = Some(i);
            while let Some(id) = next {
                ensure!(
                    seen.insert(id) && seen.len() <= 64,
                    "group cycle or more than 64 ancestors"
                );
                let node = &nodes[id];
                if node.isolate {
                    ensure!(
                        link.owner.replace(id).is_none(),
                        "nested isolation is unsupported"
                    );
                }
                if link.owner.is_none() {
                    link.inner.push(id);
                }
                next = node
                    .parent
                    .as_ref()
                    .map(|name| {
                        names
                            .get(name)
                            .copied()
                            .with_context(|| format!("unknown parent group {name}"))
                    })
                    .transpose()?;
            }
            links.push(link);
        }
        Ok(Self {
            nodes,
            names,
            modes,
            links,
            canvas,
        })
    }
    pub fn id(&self, name: Option<&str>) -> Result<Option<usize>> {
        name.map(|n| {
            self.names
                .get(n)
                .copied()
                .with_context(|| format!("unknown group {n}"))
        })
        .transpose()
    }
    pub fn owner(&self, id: Option<usize>) -> Option<usize> {
        self.links[id?].owner
    }
    fn extent(&self, size: [u32; 2]) -> Vec2 {
        Vec2::from_array(self.canvas.unwrap_or(size).map(|s| s as f32))
    }
    fn matrix(&self, i: usize, frame: f64, canvas: Vec2) -> Affine2 {
        let node = &self.nodes[i];
        node.transform
            .inverse(node.at(frame), Vec2::ZERO, canvas, canvas)
    }
    pub fn inner(&self, id: Option<usize>, frame: f64, size: [u32; 2]) -> Affine2 {
        let Some(id) = id else {
            return Affine2::IDENTITY;
        };
        self.links[id]
            .inner
            .iter()
            .fold(Affine2::IDENTITY, |m, &i| {
                m * self.matrix(i, frame, self.extent(size))
            })
    }
    pub fn finish(
        &self,
        id: usize,
        frame: f64,
        mut layer: Frame,
    ) -> Option<(Frame, BlendMode, f32)> {
        let group = &self.nodes[id];
        let opacity = group.transform.opacity(group.at(frame));
        let size = [layer.width(), layer.height()];
        let canvas = self.extent(size);
        let mut inverse = self.matrix(id, frame, canvas);
        if let Some(parent) = group.parent.as_ref() {
            inverse *= self.inner(Some(self.names[parent]), frame, size);
        }
        if inverse != Affine2::IDENTITY {
            let image = Pixels::from_frame(&layer)?;
            let width = size[0] as usize;
            let out = Vec2::from_array(size.map(|v| v as f32));
            let planes = layer.planes_mut();
            for (i, (c, p)) in planes
                .linear?
                .iter_mut()
                .zip(planes.rgba.as_chunks_mut::<4>().0)
                .enumerate()
            {
                let q = vec2((i % width) as f32, (i / width) as f32) + 0.5;
                let s = image.sample(inverse.transform_point2(q / out * canvas) / canvas);
                p[3] = (s.w * 255.).round() as u8;
                *c = if s.w > 0. {
                    s.truncate() / s.w
                } else {
                    Default::default()
                };
            }
        }
        Some((layer, self.modes[id], opacity))
    }
}
/// An isolated group must form one uninterrupted run of visible layers.
/// A cut can change the active groups on a track.
pub(crate) fn validate_order(spans: &[(u32, u32, usize, Option<usize>)]) -> Result<()> {
    if !spans.iter().any(|s| s.3.is_some()) {
        return Ok(());
    }
    let mut events = Vec::with_capacity(spans.len() * 2);
    for &(start, end, track, owner) in spans {
        events.push((start, true, track, owner));
        events.push((end, false, track, owner));
    }
    events.sort_unstable();
    let mut active = BTreeMap::new();
    let mut runs: BTreeMap<usize, i64> = BTreeMap::new();
    let mut split = 0;
    let mut time = 0;
    for (at, enter, track, owner) in events {
        if at != time {
            ensure!(split == 0, "isolated group interrupted by another layer");
            time = at;
        }
        let prev = active.range(..track).next_back().and_then(|(_, o)| *o);
        let next = active.range((track + 1)..).next().and_then(|(_, o)| *o);
        let mut edge = |a: Option<usize>, b: Option<usize>, sign: i64| {
            if let Some(id) = b
                && a != b
            {
                let count = runs.entry(id).or_default();
                split -= i32::from(*count > 1);
                *count += sign;
                split += i32::from(*count > 1);
            }
        };
        let sign = if enter { 1 } else { -1 };
        edge(prev, next, -sign);
        edge(prev, owner, sign);
        edge(owner, next, sign);
        if enter {
            ensure!(
                active.insert(track, owner).is_none(),
                "grouped tracks cannot crossfade"
            );
        } else {
            active.remove(&track);
        }
    }
    Ok(())
}
