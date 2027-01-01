use super::{
    Chart, DVec2, DVec3, GeometryError, HashMap, Invalid, Mesh, UnwrapOptions, UvMethod,
    check_intersections,
};
use std::collections::{HashSet, VecDeque};

type Edge = [u32; 2];

// Keep the incidence data inline. A half-edge is identified by its
// starting corner in the flattened index buffer.
#[derive(Clone, Copy)]
enum Link {
    Boundary(usize),
    Pair(usize, usize),
    NonManifold,
}

struct Face {
    p: [DVec3; 3],
    ids: [u32; 3],
    n: DVec3,
    area: f64,
    adjacent: [Option<(usize, usize)>; 3],
    cuts: [Option<usize>; 3],
}

impl Face {
    fn edge(&self, k: usize) -> Edge {
        let (a, b) = (self.ids[k], self.ids[(k + 1) % 3]);
        [a.min(b), a.max(b)]
    }
}

fn topology(mesh: &Mesh, options: UnwrapOptions) -> Result<Vec<Face>, GeometryError> {
    let mut weld = HashMap::new();
    let mut links = HashMap::<Edge, Link>::new();
    let mut faces = Vec::with_capacity(mesh.indices().len());
    for (i, &tri) in mesh.indices().iter().enumerate() {
        let p = tri.map(|j| mesh.positions()[j as usize].as_dvec3());
        let cross = (p[1] - p[0]).cross(p[2] - p[0]);
        let n = cross
            .try_normalize()
            .ok_or(Invalid("cannot unwrap a degenerate face"))?;
        let ids = tri.map(|j| {
            let key = mesh.positions()[j as usize]
                .to_array()
                .map(|x| if x == 0. { 0 } else { x.to_bits() });
            *weld.entry(key).or_insert(j)
        });
        let face = Face {
            p,
            ids,
            n,
            area: cross.length() * 0.5,
            adjacent: [None; 3],
            cuts: [None; 3],
        };
        for k in 0..3 {
            let corner = i * 3 + k;
            links
                .entry(face.edge(k))
                .and_modify(|link| {
                    *link = match *link {
                        Link::Boundary(other) => Link::Pair(other, corner),
                        _ => Link::NonManifold,
                    };
                })
                .or_insert(Link::Boundary(corner));
        }
        faces.push(face);
    }
    let threshold = f64::from(options.crease_degrees).to_radians().cos();
    for link in links.into_values() {
        let Link::Pair(x, y) = link else {
            continue;
        };
        let (i, a, j, b) = (x / 3, x % 3, y / 3, y % 3);
        let same_attributes = |u: usize, v: usize| {
            let left = mesh.indices()[i][u] as usize;
            let right = mesh.indices()[j][v] as usize;
            faces[i].ids[u] == faces[j].ids[v]
                && mesh
                    .normals()
                    .is_none_or(|n| n[left].dot(n[right]) > 0.99999)
                && (!options.respect_uv_seams || mesh.uvs().is_none_or(|t| t[left] == t[right]))
        };
        if !same_attributes(a, (b + 1) % 3)
            || !same_attributes((a + 1) % 3, b)
            || (options.respect_face_labels
                && mesh.face_labels().is_some_and(|ids| ids[i] != ids[j]))
            || faces[i].n.dot(faces[j].n).clamp(-1., 1.) <= threshold
        {
            faces[i].cuts[a] = Some(j);
            faces[j].cuts[b] = Some(i);
        } else {
            faces[i].adjacent[a] = Some((j, b));
            faces[j].adjacent[b] = Some((i, a));
        }
    }
    Ok(faces)
}

pub(super) fn build(mesh: &Mesh, options: UnwrapOptions) -> Result<Vec<Chart>, GeometryError> {
    let faces = topology(mesh, options)?;
    let mut charts = Vec::new();
    let mut seen = vec![false; faces.len()];
    let mut order = vec![usize::MAX; faces.len()];
    let mut owner = vec![usize::MAX; faces.len()];
    let limit = 1. / f64::from(options.max_stretch);
    for seed in 0..faces.len() {
        if seen[seed] {
            continue;
        }
        let mut group = vec![seed];
        seen[seed] = true;
        let mut cursor = 0;
        while cursor < group.len() {
            let i = group[cursor];
            order[i] = cursor;
            for &(j, _) in faces[i].adjacent.iter().flatten() {
                if !seen[j] {
                    group.push(j);
                    seen[j] = true;
                }
            }
            cursor += 1;
        }
        let interior_cut = group.iter().any(|&i| {
            faces[i]
                .cuts
                .iter()
                .flatten()
                .any(|&j| order[j] != usize::MAX)
        });
        let flat = group
            .iter()
            .all(|&i| faces[i].n.dot(faces[seed].n) > 1. - 1e-10);
        let chart = if flat && !interior_cut {
            project(&faces, &group, limit)
        } else if flat {
            None
        } else {
            unfold(&faces, &group, &order, limit)
        };
        for &i in &group {
            order[i] = usize::MAX;
        }
        if let Some(chart) = chart {
            charts.push(chart);
            continue;
        }

        // Curved, closed or overlapping surfaces need more than one chart.
        // Growth is bounded by a normal cone, so principal stretch stays
        // below the requested limit. Split again on a projected overlap.
        group.sort_by(|&i, &j| faces[j].area.total_cmp(&faces[i].area));
        for &first in &group {
            if owner[first] != usize::MAX {
                continue;
            }
            let mut cap = group.len();
            loop {
                let mut members = vec![first];
                owner[first] = charts.len();
                let mut cursor = 0;
                while cursor < members.len() && members.len() < cap {
                    let i = members[cursor];
                    for &(j, _) in faces[i].adjacent.iter().flatten() {
                        if owner[j] == usize::MAX
                            && faces[first].n.dot(faces[j].n) >= limit - 1e-12
                            && !faces[j]
                                .cuts
                                .iter()
                                .flatten()
                                .any(|&k| owner[k] == charts.len())
                        {
                            owner[j] = charts.len();
                            members.push(j);
                            if members.len() == cap {
                                break;
                            }
                        }
                    }
                    cursor += 1;
                }
                if let Some(chart) = project(&faces, &members, limit) {
                    charts.push(chart);
                    break;
                }
                if members.len() == 1 {
                    return Err(Invalid("UV chart cannot be represented"));
                }
                cap = members.len() / 2;
                for i in members {
                    owner[i] = usize::MAX;
                }
            }
        }
    }
    Ok(charts)
}

fn project(faces: &[Face], group: &[usize], limit: f64) -> Option<Chart> {
    let seed = &faces[group[0]];
    let axis = group
        .iter()
        .map(|&i| faces[i].n * faces[i].area)
        .sum::<DVec3>()
        .try_normalize()
        .filter(|n| group.iter().all(|&i| faces[i].n.dot(*n) >= limit - 1e-12))
        .unwrap_or(seed.n);
    let x = axis.any_orthonormal_vector();
    let y = axis.cross(x);
    let coords = group
        .iter()
        .map(|&i| {
            faces[i].p.map(|p| {
                let q = p - seed.p[0];
                DVec2::new(x.dot(q), y.dot(q))
            })
        })
        .collect();
    chart(faces, group, coords, UvMethod::Projection, limit)
}

// Choose a short path connecting two trim loops on a cylindrical or
// tapered strip. Starting from all vertices on one loop avoids imposing
// an arbitrary diagonal cut across a stack of axial rings.
fn strip_cut(faces: &[Face], group: &[usize]) -> HashSet<Edge> {
    let mut boundary = HashMap::<u32, Vec<u32>>::new();
    let mut neighbors = HashMap::<u32, Vec<u32>>::new();
    let mut start = None;
    for &i in group {
        let f = &faces[i];
        for k in 0..3 {
            let [a, b] = f.edge(k);
            neighbors.entry(a).or_default().push(b);
            neighbors.entry(b).or_default().push(a);
            if f.adjacent[k].is_none() {
                start.get_or_insert(a);
                boundary.entry(a).or_default().push(b);
                boundary.entry(b).or_default().push(a);
            }
        }
    }
    let mut cut = HashSet::new();
    let Some(first) = start else {
        return cut;
    };
    if boundary.values().any(|edges| edges.len() != 2) {
        return cut;
    }
    let mut queue = VecDeque::new();
    let mut parent = HashMap::new();
    let mut current = first;
    loop {
        queue.push_back(current);
        parent.insert(current, current);
        let Some(&next) = boundary[&current].iter().find(|v| !parent.contains_key(v)) else {
            break;
        };
        current = next;
    }
    if queue.len() == boundary.len() {
        return cut;
    }
    while let Some(i) = queue.pop_front() {
        for &j in &neighbors[&i] {
            if parent.contains_key(&j) {
                continue;
            }
            parent.insert(j, i);
            if boundary.contains_key(&j) {
                let mut tip = j;
                while parent[&tip] != tip {
                    let prev = parent[&tip];
                    cut.insert([tip.min(prev), tip.max(prev)]);
                    tip = prev;
                }
                return cut;
            }
            queue.push_back(j);
        }
    }
    cut
}

// Place the third vertex from the edge's projected length and altitude.
// Geometric propagation preserves side lengths on developable surfaces.
// Nonzero angular defects leave incompatible closures and trigger charts.
fn unfold(faces: &[Face], group: &[usize], local: &[usize], limit: f64) -> Option<Chart> {
    let cuts = strip_cut(faces, group);
    let mut mapped = vec![None; group.len()];
    let mut stack = vec![group[0]];
    let mut locations = HashMap::<u32, Vec<DVec2>>::new();
    let assign = |f: &Face, k: usize, a: DVec2, b: DVec2, places: &mut HashMap<u32, Vec<DVec2>>| {
        let j = (k + 1) % 3;
        let t = (k + 2) % 3;
        let axis = (f.p[j] - f.p[k]).normalize();
        let v = f.p[t] - f.p[k];
        let x = (b - a).normalize();
        let candidate = a + x * axis.dot(v) + x.perp() * axis.cross(v).length();
        let previous = places.entry(f.ids[t]).or_default();
        let tol = 1e-6 * v.length().max(a.distance(b));
        let c = if let Some(&q) = previous.iter().find(|q| q.distance(candidate) < tol) {
            q
        } else {
            previous.push(candidate);
            candidate
        };
        let mut tri = [a, b, c];
        tri.rotate_right(k);
        tri
    };
    let seed = &faces[group[0]];
    let b = DVec2::X * seed.p[0].distance(seed.p[1]);
    locations.insert(seed.ids[0], vec![DVec2::ZERO]);
    locations.insert(seed.ids[1], vec![b]);
    mapped[0] = Some(assign(seed, 0, DVec2::ZERO, b, &mut locations));
    while let Some(i) = stack.pop() {
        let uv = mapped[local[i]]?;
        for (k, adj) in faces[i].adjacent.iter().enumerate() {
            let Some((j, t)) = *adj else {
                continue;
            };
            if cuts.contains(&faces[i].edge(k)) {
                continue;
            }
            let (a, b) = (uv[(k + 1) % 3], uv[k]);
            if let Some(other) = mapped[local[j]] {
                if other[t] != a || other[(t + 1) % 3] != b {
                    return None;
                }
            } else {
                mapped[local[j]] = Some(assign(&faces[j], t, a, b, &mut locations));
                stack.push(j);
            }
        }
    }
    let coords = mapped.into_iter().collect::<Option<Vec<_>>>()?;
    for (i, &idx) in group.iter().enumerate() {
        for (k, other) in faces[idx].cuts.iter().enumerate() {
            let Some(j) = *other else {
                continue;
            };
            if local[j] != usize::MAX
                && coords[local[j]].contains(&coords[i][k])
                && coords[local[j]].contains(&coords[i][(k + 1) % 3])
            {
                return None;
            }
        }
    }
    chart(faces, group, coords, UvMethod::Unfolded, limit)
}

fn chart(
    faces: &[Face],
    group: &[usize],
    mut coords: Vec<[DVec2; 3]>,
    method: UvMethod,
    limit: f64,
) -> Option<Chart> {
    let mut area3 = 0.;
    let mut area2 = 0.;
    for (&i, &triangle) in group.iter().zip(&coords) {
        let (area, _, ratio) = super::distortion(faces[i].p, triangle).ok()?;
        if ratio * limit > 1. + 1e-6 {
            return None;
        }
        area3 += faces[i].area;
        area2 += area;
    }
    let scale = (area3 / area2).sqrt();
    let (axis, lo, extent) = super::pack::oriented_bounds(&coords);
    let size = extent * scale;
    if !size.is_finite() || size.min_element() <= 0. {
        return None;
    }
    for p in coords.iter_mut().flatten() {
        *p = (DVec2::new(axis.dot(*p), axis.perp_dot(*p)) - lo) * scale;
    }
    if group.len() > 1 {
        let points = coords
            .iter()
            .flatten()
            .map(|&v| (v / size).as_vec2().extend(0.))
            .collect();
        let indices = (0..group.len() as u32)
            .map(|i| [3 * i, 3 * i + 1, 3 * i + 2])
            .collect();
        check_intersections(&Mesh::new(points, indices).ok()?).ok()?;
    }
    Some(Chart {
        faces: group.to_vec(),
        coords,
        method,
        size,
    })
}
