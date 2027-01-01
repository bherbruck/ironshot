//! Plan editable Bloodshot v1 path layers from a bounded, local SVG.
//! All geometric and paint checks precede any output or project write.
mod appearance;
mod path;

use super::{Position, ops, prepare};
use crate::bloodshot::{identifier, rate};
use anyhow::{Context, Result, ensure};
use appearance::Style;
use glam::{DAffine2 as Transform, DVec2 as Point};
use roxmltree::{Document, Node};
use serde_json::{Value, json};
use std::{fs::File, io::Read, path::PathBuf};

#[derive(Clone, Debug, clap::Args)]
pub(crate) struct Options {
    /// Authored Bloodshot v1 project.
    file: PathBuf,
    /// Local SVG icon with an explicit viewBox.
    #[arg(long)]
    input: PathBuf,
    /// First frame, time or marker.
    #[arg(long, default_value = "0")]
    at: Position,
    /// Frames or time to hold the artwork. Defaults to the remaining cut.
    #[arg(long)]
    duration: Option<Position>,
    /// First of the consecutive layer tracks.
    #[arg(long, default_value_t = 1)]
    track: u16,
    /// Stable prefix for group, clip and media IDs.
    #[arg(long, default_value = "svg")]
    prefix: String,
    /// Pixel scale relative to the viewBox.
    #[arg(long, default_value_t = 1.)]
    scale: f64,
    /// Place the top-left corner of the scaled viewBox in canvas pixels.
    #[arg(long, num_args = 2, value_names = ["X", "Y"], allow_negative_numbers = true)]
    offset: Vec<f64>,
    /// Print only the revision-guarded project apply operations.
    #[arg(long)]
    emit_ops: bool,
    /// Apply the plan to a new project file.
    #[arg(
        short,
        long = "out",
        visible_alias = "output",
        conflicts_with = "emit_ops"
    )]
    output: Option<PathBuf>,
    /// Accepted for compatibility. All responses use JSON.
    #[arg(long)]
    json: bool,
}

fn length(text: &str) -> Result<f64> {
    let text = text.trim();
    let value: f64 = text
        .strip_suffix("px")
        .unwrap_or(text)
        .parse()
        .context("expected SVG number or px length")?;
    ensure!(value.abs() <= 65536., "SVG coordinate out of range");
    Ok(value)
}

fn metadata(n: Node<'_, '_>) -> bool {
    matches!(n.tag_name().name(), "metadata" | "title" | "desc")
}

fn validate_xml(document: &Document<'_>) -> Result<()> {
    let root = document.root_element();
    let ns = Some("http://www.w3.org/2000/svg");
    ensure!(
        root.has_tag_name("svg") && root.tag_name().namespace() == ns,
        "expected SVG root with the SVG namespace"
    );
    let mut count = 0;
    for node in document.descendants() {
        ensure!(!node.is_pi(), "processing instructions are unsupported");
        if node.is_element() {
            count += 1;
            ensure!(
                count <= 128 && node.ancestors().filter(Node::is_element).count() <= 16,
                "SVG node or nesting limit exceeded"
            );
            ensure!(node.attributes().len() <= 64, "too many SVG attributes");
            ensure!(
                !matches!(node.tag_name().name(), "style" | "script"),
                "active SVG content is unsupported"
            );
        }
        if node.ancestors().any(metadata) {
            continue;
        }
        if node.is_text() {
            ensure!(
                node.text().unwrap_or("").trim().is_empty(),
                "unexpected SVG text"
            );
        }
        if node.is_element() && node != root {
            let tag = node.tag_name();
            ensure!(
                tag.namespace() == ns
                    && matches!(tag.name(), "g" | "path" | "circle" | "rect")
                    && node
                        .parent_element()
                        .is_some_and(|n| matches!(n.tag_name().name(), "svg" | "g")),
                "unsupported SVG element {}",
                tag.name()
            );
        }
    }
    Ok(())
}

struct Layout {
    origin: Point,
    size: Point,
    canvas: Point,
    offset: Point,
    fit: f64,
    shift: Point,
    rect: [i32; 4],
}

impl Layout {
    fn new(root: Node<'_, '_>, canvas: Point, options: &Options) -> Result<Self> {
        let values = svgtypes::NumberListParser::from(
            root.attribute("viewBox").context("missing SVG viewBox")?,
        )
        .take(5)
        .collect::<Result<Vec<_>, _>>()?;
        let [x, y, w, h] = <[f64; 4]>::try_from(values.as_slice())
            .context("expected viewBox minX minY width height")?;
        ensure!(
            w >= 1. && h >= 1. && values.iter().all(|n| n.abs() <= 65536.),
            "invalid SVG viewBox"
        );
        for (key, expected) in [("width", w), ("height", h)] {
            if let Some(raw) = root.attribute(key) {
                ensure!(
                    length(raw)? == expected,
                    "intrinsic viewport differs from viewBox"
                );
            }
        }
        ensure!(
            matches!(
                root.attribute("preserveAspectRatio"),
                None | Some("xMidYMid" | "xMidYMid meet")
            ),
            "unsupported SVG aspect ratio"
        );
        let scale = options.scale;
        ensure!(
            (1. / 128.0..=128.0).contains(&scale),
            "SVG scale must be in 1/128..128"
        );
        let offset = match options.offset.as_slice() {
            [x, y] => Point::new(*x, *y),
            _ => Point::ZERO,
        };
        let origin = Point::new(x, y);
        let size = Point::new(w, h);
        ensure!(
            offset.is_finite()
                && offset.min_element() >= 0.
                && (offset + size * scale).cmple(canvas).all(),
            "scaled viewport must fit on the canvas"
        );
        // v1 layer rectangles use even integer coordinates. The root group
        // compensates for padding and restores the precise requested scale.
        let extent = (size * scale / 2.).ceil() * 2.;
        let fit = (extent / size).min_element();
        let pad = (extent - size * fit) / 2.;
        let corner = ((-origin * fit - pad) / 2.).ceil() * 2.;
        ensure!(
            corner.abs().max_element() <= 15360.,
            "viewBox origin exceeds clip bounds"
        );
        Ok(Self {
            origin,
            size,
            canvas,
            offset,
            fit,
            shift: pad + corner,
            rect: [
                corner.x as i32,
                corner.y as i32,
                extent.x as i32,
                extent.y as i32,
            ],
        })
    }
}

struct Plan<'a> {
    options: &'a Options,
    doc: &'a Value,
    layout: Layout,
    start: u32,
    end: u32,
    paths: usize,
    groups: usize,
    commands: usize,
    ops: Vec<Value>,
}

impl Plan<'_> {
    fn group(&mut self, parent: Option<&str>, xf: Transform) -> Result<String> {
        ensure!(self.groups < 64, "expected at most 64 SVG groups");
        let prefix = &self.options.prefix;
        let id = if parent.is_none() {
            prefix.clone()
        } else {
            format!("{prefix}.g{:03}", self.groups)
        };
        ensure!(
            self.doc["groups"].get(&id).is_none(),
            "group {id} already exists"
        );
        let axis = xf.matrix2.x_axis;
        let scale = axis.length();
        let mut group = json!({"transform":{"anchor_x":0,"anchor_y":0,
            "tx":xf.translation.x,"ty":xf.translation.y,"scale_x":scale,
            "scale_y":scale,"rotation":axis.y.atan2(axis.x).to_degrees()}});
        if let Some(name) = parent {
            group["parent"] = json!(name);
        }
        self.ops.push(json!({"op":"group","id":id,"group":group}));
        self.groups += 1;
        Ok(id)
    }

    fn visit(
        &mut self,
        node: Node<'_, '_>,
        parent: &str,
        world: Transform,
        inherited: &Style,
        opacity: f64,
    ) -> Result<()> {
        let tag = node.tag_name().name();
        let (style, paint, local) = inherited.child(node)?;
        let opacity = opacity * local;
        let transform = node.attribute("transform");
        ensure!(
            tag != "svg" || transform.is_none(),
            "root transform unsupported"
        );
        let name;
        let (parent, world) = if tag == "g" || transform.is_some() {
            let xf = transform
                .map(appearance::transform)
                .transpose()?
                .unwrap_or(Transform::IDENTITY);
            let shift = self.layout.shift;
            // Conjugate each SVG similarity into the fitted layer coordinates.
            let translation =
                xf.translation * self.layout.fit + shift - xf.transform_vector2(shift);
            name = self.group(Some(parent), Transform { translation, ..xf })?;
            (&*name, world * xf)
        } else {
            (parent, world)
        };
        if matches!(tag, "svg" | "g") {
            let first = self.paths;
            for child in node
                .children()
                .filter(Node::is_element)
                .filter(|&c| !metadata(c))
            {
                self.visit(child, parent, world, &style, opacity)?;
            }
            ensure!(
                local == 1. || self.paths - first <= 1,
                "group opacity requires a single painted element"
            );
            return Ok(());
        }
        self.paths += 1;
        ensure!(self.paths <= 64, "expected at most 64 painted SVG elements");
        let track = u16::try_from(usize::from(self.options.track) + self.paths - 1)
            .context("not enough consecutive tracks")?;
        let id = format!("{}.p{:03}", self.options.prefix, self.paths);
        let src = format!("{id}.path");
        ensure!(
            self.doc["media"].get(&src).is_none(),
            "media {src} already exists"
        );
        for clip in self.doc["clips"].as_array().context("expected v1 clips")? {
            ensure!(clip["id"] != id, "clip {id} already exists");
            if clip["track"] == track {
                let at = clip["at"].as_u64().context("invalid clip start")?;
                let duration = clip["duration"].as_u64().context("invalid clip duration")?;
                ensure!(
                    at >= self.end.into() || at + duration <= self.start.into(),
                    "overlap on track {track}, choose another --track"
                );
            }
        }
        ensure!(
            paint.fill.is_some() || paint.stroke.is_some(),
            "missing visible SVG fill or stroke"
        );
        let rows = path::geometry(node, &paint)?;
        self.commands += rows.len();
        ensure!(self.commands <= 4096, "expected at most 4096 SVG commands");
        let l = &self.layout;
        let scale = Transform::from_scale(Point::splat(self.options.scale));
        let viewport = scale * Transform::from_translation(-l.origin) * world;
        let layer =
            Transform::from_translation(l.shift) * Transform::from_scale(Point::splat(l.fit));
        path::bounds(&rows, viewport, l.size * self.options.scale, paint.width)?;
        path::bounds(&rows, layer, l.canvas, paint.width)?;
        let commands: Vec<_> = rows.iter().map(path::Row::json).collect();
        let mut source = json!({"type":"path","viewbox":l.size.to_array(),"commands":commands});
        if let Some(fill) = paint.fill {
            source["fill"] = json!(fill);
        }
        if let Some(stroke) = paint.stroke {
            source["stroke"] = json!(stroke);
            source["stroke_width"] = json!(paint.width);
        }
        crate::plate::generator::validate(&source)
            .with_context(|| format!("invalid generated path {src}"))?;
        let mut clip = json!({"id":id,"src":src,"parent":parent,"track":track,"at":self.start,
            "duration":self.end-self.start,"in":0,"rect":l.rect});
        if opacity != 1. {
            clip["opacity"] = json!(opacity);
        }
        self.ops
            .push(json!({"op":"generate","id":src,"source":source}));
        self.ops.push(json!({"op":"add","clip":clip}));
        Ok(())
    }
}

impl Options {
    pub(super) fn run(self) -> Result<()> {
        identifier(&self.prefix)?;
        ensure!(self.prefix.len() <= 48, "SVG prefix exceeds 48 characters");
        let doc = crate::batch::project(&self.file, &[])?;
        ensure!(doc["version"] == 1, "expected a Bloodshot v1 project");
        let prepared = prepare(&self.file, &[])?;
        let canvas = Point::from_array(
            prepared
                .size
                .context("missing project size")?
                .map(f64::from),
        );
        let fps = rate(&doc["rate"])?;
        let start = self.at.resolve(fps, &prepared.markers)?;
        let mut limit = 0;
        for clip in doc["clips"].as_array().context("expected project clips")? {
            let at = clip["at"].as_u64().context("invalid clip start")?;
            let duration = clip["duration"].as_u64().context("invalid clip duration")?;
            limit = limit.max(u32::try_from(
                at.checked_add(duration).context("clip end overflow")?,
            )?);
        }
        let end = if let Some(duration) = &self.duration {
            start
                .checked_add(duration.resolve(fps, &prepared.markers)?)
                .context("SVG duration overflow")?
        } else {
            limit
        };
        ensure!(
            end > start && (limit == 0 || end <= limit),
            "expected a positive duration within the cut, use --duration for an empty project"
        );
        let file = File::open(&self.input).context("opening local SVG")?;
        let info = file.metadata()?;
        ensure!(
            info.is_file() && (1..=131072).contains(&info.len()),
            "expected 1..131072 bytes of local SVG"
        );
        let mut text = String::new();
        file.take(131073).read_to_string(&mut text)?;
        ensure!(text.len() as u64 == info.len(), "SVG changed while reading");
        let xml = Document::parse(&text).context("invalid SVG XML")?;
        validate_xml(&xml)?;
        let root = xml.root_element();
        let layout = Layout::new(root, canvas, &self)?;
        let revision = ops::revision(&doc);
        let mut plan = Plan {
            options: &self,
            doc: &doc,
            start,
            end,
            layout,
            paths: 0,
            groups: 0,
            commands: 0,
            ops: vec![json!({"op":"guard","revision":revision})],
        };
        let l = &plan.layout;
        let ratio = self.scale / l.fit;
        let translation = l.offset - (l.origin * l.fit + l.shift) * ratio;
        let group = plan.group(
            None,
            Transform::from_scale_angle_translation(Point::splat(ratio), 0., translation),
        )?;
        plan.visit(root, &group, Transform::IDENTITY, &Style::default(), 1.)?;
        ensure!(plan.paths > 0, "no painted SVG elements");
        if let Some(output) = self.output.clone() {
            return ops::commit(self.file.clone(), plan.ops, output);
        }
        if self.emit_ops {
            println!("{}", Value::Array(plan.ops));
        } else {
            let l = &plan.layout;
            println!(
                "{}",
                json!({"ok":true,"revision":revision,"prefix":self.prefix,"start":start,
                "end":end,"track":self.track,"viewbox":[l.origin.x,l.origin.y,l.size.x,l.size.y],
                "scale":self.scale,"offset":l.offset.to_array(),"paths":plan.paths,
                "groups":plan.groups,"commands":plan.commands,"ops":plan.ops})
            );
        }
        Ok(())
    }
}
