//! Corner connectivity distinguishes a single fan from disconnected
//! triangles touching at one point, even when winding is inconsistent.
use super::{
    Face, GeometryError, HashMap, InspectionOptions, Invalid, Mesh, MeshInspection, ShellInfo,
    example, predicates,
};
use std::collections::HashSet;

const NONE: usize = usize::MAX;

struct Sets {
    parent: Vec<usize>,
    rank: Vec<u8>,
}
impl Sets {
    fn new(count: usize) -> Self {
        Self {
            parent: (0..count).collect(),
            rank: vec![0; count],
        }
    }
    fn root(&mut self, mut v: usize) -> usize {
        while self.parent[v] != v {
            self.parent[v] = self.parent[self.parent[v]];
            v = self.parent[v];
        }
        v
    }
    fn join(&mut self, a: usize, b: usize) {
        let (mut u, mut v) = (self.root(a), self.root(b));
        if u == v {
            return;
        }
        if self.rank[u] < self.rank[v] {
            std::mem::swap(&mut u, &mut v);
        }
        self.parent[v] = u;
        if self.rank[u] == self.rank[v] {
            self.rank[u] += 1;
        }
    }
}

struct Edge {
    vertices: [u32; 2],
    first: usize,
    second: usize,
    count: usize,
    same_direction: bool,
}

fn next(h: usize) -> usize {
    h / 3 * 3 + (h + 1) % 3
}
fn vertex(faces: &[Face], h: usize) -> usize {
    faces[h / 3].ids[h % 3] as usize
}

struct Topology {
    edges: Vec<Edge>,
    edge_at: Vec<usize>,
    shell: Vec<usize>,
    fans: Sets,
}

impl Topology {
    fn build(
        faces: &[Face],
        opt: InspectionOptions,
        report: &mut MeshInspection,
    ) -> Result<Self, GeometryError> {
        let mut components = Sets::new(faces.len());
        let mut fans = Sets::new(3 * faces.len());
        let mut edges = Vec::new();
        let mut keys = HashMap::new();
        let mut edge_at = Vec::with_capacity(3 * faces.len());
        for h in 0..3 * faces.len() {
            let a = vertex(faces, h) as u32;
            let b = vertex(faces, next(h)) as u32;
            let key = [a.min(b), a.max(b)];
            let index = *keys.entry(key).or_insert_with(|| {
                edges.push(Edge {
                    vertices: key,
                    first: h,
                    second: NONE,
                    count: 0,
                    same_direction: false,
                });
                edges.len() - 1
            });
            edge_at.push(index);
            let e = &mut edges[index];
            e.count += 1;
            if e.count == 1 {
                continue;
            }
            let other = e.first;
            components.join(h / 3, other / 3);
            let same = a as usize == vertex(faces, other);
            if e.count == 2 {
                e.second = h;
                e.same_direction = same;
            }
            let (u, v) = if same {
                (other, next(other))
            } else {
                (next(other), other)
            };
            fans.join(h, u);
            fans.join(next(h), v);
        }
        report.edges = edges.len();
        drop(keys);
        let mut ordinals = vec![NONE; faces.len()];
        let mut shell = Vec::with_capacity(faces.len());
        for (i, face) in faces.iter().enumerate() {
            let slot = &mut ordinals[components.root(i)];
            if *slot == NONE {
                if report.shells.len() >= opt.max_shells {
                    return Err(Invalid("mesh inspection shell budget exceeded"));
                }
                *slot = report.shells.len();
                report.shells.push(ShellInfo {
                    first_triangle: face.source,
                    orientable: true,
                    ..Default::default()
                });
            }
            shell.push(*slot);
        }
        Ok(Self {
            edges,
            edge_at,
            shell,
            fans,
        })
    }

    fn count(&mut self, faces: &[Face], opt: InspectionOptions, report: &mut MeshInspection) {
        let n = report.input_vertices;
        let mut first = vec![NONE; n];
        let mut invalid = vec![false; n];
        let mut extra = HashSet::new();
        for h in 0..faces.len() * 3 {
            let i = vertex(faces, h);
            if first[i] == NONE {
                first[i] = h;
            } else if self.fans.root(first[i]) != self.fans.root(h) {
                invalid[i] = true;
                if self.shell[first[i] / 3] != self.shell[h / 3] {
                    extra.insert((self.shell[h / 3], i));
                }
            }
        }
        let mut boundary = Sets::new(n);
        let mut degree = vec![0usize; n];
        for e in &self.edges {
            let s = &mut report.shells[self.shell[e.first / 3]];
            s.edges += 1;
            let [a, b] = e.vertices.map(|v| v as usize);
            match e.count {
                1 => {
                    report.boundary_edges += 1;
                    s.boundary_edges += 1;
                    degree[a] += 1;
                    degree[b] += 1;
                    boundary.join(a, b);
                    example(&mut report.examples.boundary_edges, e.vertices, opt);
                }
                2 if e.same_direction => {
                    report.inconsistent_edges += 1;
                    s.inconsistent_edges += 1;
                    example(&mut report.examples.inconsistent_edges, e.vertices, opt);
                }
                2 => {}
                _ => {
                    invalid[a] = true;
                    invalid[b] = true;
                    report.non_manifold_edges += 1;
                    s.non_manifold_edges += 1;
                    example(&mut report.examples.non_manifold_edges, e.vertices, opt);
                }
            }
        }
        let mut malformed = vec![false; n];
        for (i, &d) in degree.iter().enumerate() {
            if d != 0 && d != 2 {
                invalid[i] = true;
                malformed[boundary.root(i)] = true;
            }
        }
        for (i, &h) in first.iter().enumerate() {
            if h == NONE {
                continue;
            }
            let s = &mut report.shells[self.shell[h / 3]];
            s.vertices += 1;
            if invalid[i] {
                report.non_manifold_vertices += 1;
                s.non_manifold_vertices += 1;
                example(&mut report.examples.non_manifold_vertices, i as u32, opt);
            }
            if degree[i] > 0 && boundary.root(i) == i && !malformed[i] {
                s.boundary_loops += 1;
                report.boundary_loops += 1;
            }
        }
        for (s, _) in extra {
            report.shells[s].vertices += 1;
            report.shells[s].non_manifold_vertices += 1;
        }
    }

    fn orient(&self, report: &mut MeshInspection) {
        // Across edges whose vertex order agrees, exactly one incident
        // face must flip. An inconsistent parity cycle cannot be repaired
        // by any choice of face reversals.
        let mut assigned = vec![None; self.shell.len()];
        let mut stack = Vec::new();
        for i in 0..self.shell.len() {
            if assigned[i].is_some() {
                continue;
            }
            assigned[i] = Some(false);
            stack.push((i, false));
            while let Some((j, flip)) = stack.pop() {
                for &ordinal in &self.edge_at[j * 3..j * 3 + 3] {
                    let e = &self.edges[ordinal];
                    if e.count != 2 {
                        continue;
                    }
                    let other = if e.first / 3 == j {
                        e.second / 3
                    } else {
                        e.first / 3
                    };
                    let required = flip ^ e.same_direction;
                    match assigned[other] {
                        None => {
                            assigned[other] = Some(required);
                            stack.push((other, required));
                        }
                        Some(value) if value != required => {
                            report.shells[self.shell[i]].orientable = false
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

// Compensated sums retain small facets beside large planar faces.
#[derive(Clone, Copy, Default)]
struct Sum {
    value: f64,
    residual: f64,
}
impl Sum {
    fn add(&mut self, x: f64) {
        let next = self.value + x;
        self.residual += if self.value.abs() >= x.abs() {
            (self.value - next) + x
        } else {
            (x - next) + self.value
        };
        self.value = next;
    }
    fn total(self) -> f64 {
        self.value + self.residual
    }
}

pub(super) fn analyze(
    mesh: &Mesh,
    faces: &[Face],
    opt: InspectionOptions,
    report: &mut MeshInspection,
) -> Result<Vec<usize>, GeometryError> {
    let mut topology = Topology::build(faces, opt, report)?;
    topology.count(faces, opt, report);
    topology.orient(report);
    let mut sums = vec![[Sum::default(); 2]; report.shells.len()];
    let mut origins = vec![glam::DVec3::ZERO; report.shells.len()];
    for (face, &i) in faces.iter().zip(&topology.shell) {
        let shell = &mut report.shells[i];
        // Use a point on the welded shell to limit cancellation on translated parts.
        if shell.triangles == 0 {
            origins[i] = mesh.positions()[face.ids[0] as usize].as_dvec3();
        }
        shell.triangles += 1;
        sums[i][0].add(face.area);
        sums[i][1].add(predicates::side(face.precise(mesh), origins[i]));
    }
    let (mut area, mut volume) = (Sum::default(), Sum::default());
    for (s, [surface, integral]) in report.shells.iter_mut().zip(sums) {
        s.area = surface.total();
        s.signed_volume = integral.total() / 6.;
        area.add(s.area);
        volume.add(s.signed_volume);
        s.euler_characteristic = s.vertices as i64 - s.edges as i64 + s.triangles as i64;
        let manifold = s.non_manifold_vertices == 0 && s.non_manifold_edges == 0;
        s.orientable &= manifold;
        s.closed = manifold && s.boundary_edges == 0;
        if s.orientable {
            let twice = 2 - s.boundary_loops as i64 - s.euler_characteristic;
            if twice >= 0 && twice % 2 == 0 {
                s.genus = Some((twice / 2) as usize);
            }
        }
    }
    report.area = area.total();
    report.signed_volume = volume.total();
    Ok(topology.shell)
}
