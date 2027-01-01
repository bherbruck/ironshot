//! Normalize editable geometry and check the actual cubic extrema before
//! committing a layer. Control points alone overestimate the painted bounds.
use super::{Node, Point, Transform, appearance::Paint, length};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use svgtypes::{SimplePathSegment as Segment, SimplifyingPathParser};

#[derive(Clone, Copy)]
pub(super) enum Row {
    Move(Point),
    Line(Point),
    Curve(Point, Point, Point),
    Close,
}

impl Row {
    pub(super) fn json(&self) -> Value {
        match self {
            Self::Move(p) => json!(["M", p.x, p.y]),
            Self::Line(p) => json!(["L", p.x, p.y]),
            Self::Curve(a, b, p) => json!(["C", a.x, a.y, b.x, b.y, p.x, p.y]),
            Self::Close => json!(["Z"]),
        }
    }
}

fn parse(data: &str, fill_only: bool) -> Result<Vec<Row>> {
    ensure!(
        !data.contains(['a', 'A']),
        "SVG arcs must be converted to cubic curves"
    );
    let mut rows = Vec::new();
    let mut current = Point::ZERO;
    let mut start = current;
    for segment in SimplifyingPathParser::from(data) {
        ensure!(rows.len() < 256, "over 256 SVG commands in one path");
        let row = match segment? {
            Segment::MoveTo { x, y } => {
                start = Point::new(x, y);
                Row::Move(start)
            }
            Segment::LineTo { x, y } => Row::Line(Point::new(x, y)),
            Segment::Quadratic { x1, y1, x, y } => {
                let end = Point::new(x, y);
                let control = Point::new(x1, y1);
                Row::Curve(
                    current + (control - current) * 2. / 3.,
                    end + (control - end) * 2. / 3.,
                    end,
                )
            }
            Segment::CurveTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => Row::Curve(Point::new(x1, y1), Point::new(x2, y2), Point::new(x, y)),
            Segment::ClosePath => Row::Close,
        };
        current = match row {
            Row::Move(p) | Row::Line(p) | Row::Curve(_, _, p) => p,
            Row::Close => start,
        };
        rows.push(row);
    }
    if !fill_only {
        return Ok(rows);
    }
    // A fill implicitly closes each contour. Leave stroked paths untouched.
    let mut out = Vec::new();
    for (i, &row) in rows.iter().enumerate() {
        if matches!(row, Row::Move(_)) {
            if !out.is_empty() && !matches!(out.last(), Some(Row::Close)) {
                out.push(Row::Close);
            }
            if matches!(rows.get(i + 1), None | Some(Row::Move(_))) {
                continue;
            }
        }
        out.push(row);
    }
    if !out.is_empty() && !matches!(out.last(), Some(Row::Close)) {
        out.push(Row::Close);
    }
    Ok(out)
}

fn rounded(node: Node<'_, '_>) -> Result<Vec<Row>> {
    let n = |attr: &str| length(node.attribute(attr).unwrap_or("0"));
    let (p, size, r) = if node.has_tag_name("circle") {
        let r = n("r")?;
        (Point::new(n("cx")?, n("cy")?) - r, Point::splat(2. * r), r)
    } else {
        let rx = node.attribute("rx").map(length).transpose()?;
        let ry = node.attribute("ry").map(length).transpose()?;
        ensure!(
            rx.is_none() || ry.is_none() || rx == ry,
            "unequal SVG corner radii"
        );
        (
            Point::new(n("x")?, n("y")?),
            Point::new(n("width")?, n("height")?),
            rx.or(ry).unwrap_or(0.),
        )
    };
    ensure!(
        size.min_element() > 0. && (0.0..=size.min_element() / 2.).contains(&r),
        "invalid SVG dimensions or corner radius"
    );
    let q = p + size;
    if r == 0. {
        return Ok(vec![
            Row::Move(p),
            Row::Line(Point::new(q.x, p.y)),
            Row::Line(q),
            Row::Line(Point::new(p.x, q.y)),
            Row::Close,
        ]);
    }
    // Two 45-degree cubics per corner, in clockwise SVG coordinates.
    let mut current = Point::new(q.x - r, p.y);
    let mut rows = vec![Row::Move(current)];
    let k = 4. / 3. * (std::f64::consts::PI / 16.).tan();
    for (center, first) in [
        (Point::new(q.x - r, p.y + r), -Point::Y),
        (q - r, Point::X),
        (Point::new(p.x + r, q.y - r), Point::Y),
        (p + r, -Point::X),
    ] {
        let start = center + r * first;
        if current.distance(start) > 1e-10 {
            rows.push(Row::Line(start));
        }
        let last = first.perp();
        let middle = (first + last) / std::f64::consts::SQRT_2;
        for (a, b) in [(first, middle), (middle, last)] {
            current = center + r * b;
            rows.push(Row::Curve(
                center + r * (a + k * a.perp()),
                center + r * (b - k * b.perp()),
                current,
            ));
        }
    }
    rows.push(Row::Close);
    Ok(rows)
}

pub(super) fn geometry(node: Node<'_, '_>, paint: &Paint) -> Result<Vec<Row>> {
    let rows = match node.tag_name().name() {
        "path" => parse(node.attribute("d").unwrap_or(""), paint.stroke.is_none())?,
        "circle" | "rect" => rounded(node)?,
        _ => bail!("unsupported SVG element"),
    };
    ensure!(
        (2..=256).contains(&rows.len()),
        "expected 2..256 commands per SVG path"
    );
    if paint.stroke.is_some() {
        let moves = rows.iter().filter(|r| matches!(r, Row::Move(_))).count();
        let closes = rows.iter().filter(|r| matches!(r, Row::Close)).count();
        ensure!(
            moves == closes || paint.round_cap,
            "open strokes require round caps"
        );
        let segments = rows
            .chunks(2)
            .all(|pair| matches!(pair, [Row::Move(_), Row::Line(_)]));
        ensure!(
            segments || node.has_tag_name("circle") || paint.round_join,
            "expected round joins"
        );
        ensure!(
            paint.fill.is_none() || moves == closes,
            "close filled strokes with Z"
        );
    }
    Ok(rows)
}

pub(super) fn bounds(rows: &[Row], xf: Transform, size: Point, width: f64) -> Result<()> {
    let edge = width * xf.matrix2.x_axis.length() / 2. - 0.001;
    let check = |p: Point| -> Result<()> {
        ensure!(
            p.min_element() >= edge && (size - p).min_element() >= edge,
            "artwork would require viewport or layer clipping"
        );
        Ok(())
    };
    let mut p = Point::ZERO;
    for &row in rows {
        let end = match row {
            Row::Move(v) | Row::Line(v) | Row::Curve(_, _, v) => xf.transform_point2(v),
            Row::Close => continue,
        };
        check(end)?;
        if let Row::Curve(c, d, _) = row {
            let a = xf.transform_point2(c);
            let b = xf.transform_point2(d);
            ensure!(a.is_finite() && b.is_finite(), "invalid SVG control point");
            // The derivative divided by three is u*t^2 + 2*v*t + w.
            for i in 0..2 {
                let u = end[i] - 3. * b[i] + 3. * a[i] - p[i];
                let v = b[i] - 2. * a[i] + p[i];
                let w = a[i] - p[i];
                let disc = v * v - u * w;
                if disc < 0. {
                    continue;
                }
                let q = -v - disc.sqrt().copysign(v);
                for t in [q / u, w / q] {
                    if t > 0. && t < 1. {
                        let s = 1. - t;
                        check(
                            s * s * s * p
                                + 3. * s * s * t * a
                                + 3. * s * t * t * b
                                + t * t * t * end,
                        )?;
                    }
                }
            }
        }
        p = end;
    }
    Ok(())
}
