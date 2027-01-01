//! A material boundary alternates winding at each containment depth.
use super::{
    Face, GeometryError, InspectionOptions, Invalid, Mesh, MeshInspection, TriangleTree, Vec3,
    predicates,
};

pub(super) fn classify(
    mesh: &Mesh,
    faces: &[Face],
    shell: &[usize],
    opt: InspectionOptions,
    report: &mut MeshInspection,
) -> Result<(), GeometryError> {
    let n = report.shells.len();
    let mut depths = vec![0usize; n];
    if n > 1 {
        let mut groups = vec![Vec::new(); n];
        let mut bounds = vec![(Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)); n];
        for (i, (face, &id)) in faces.iter().zip(shell).enumerate() {
            groups[id].push(i);
            let (lo, hi) = &mut bounds[id];
            for p in face.points(mesh) {
                *lo = lo.min(p);
                *hi = hi.max(p);
            }
        }
        let boxes = TriangleTree::new(
            bounds
                .iter()
                .enumerate()
                .map(|(i, &(lo, hi))| (i, [lo, hi, lo])),
        );
        let mut trees: Vec<Option<TriangleTree>> = (0..n).map(|_| None).collect();
        let mut checks = opt.max_pair_checks;
        let mut box_budget = checks.saturating_add(n).saturating_mul(64);
        let mut ray_budget = box_budget;
        for (inner, &(min, max)) in bounds.iter().enumerate() {
            let p = faces[groups[inner][0]].points(mesh)[0];
            // Disjoint closed surfaces cannot change containment along a
            // shell, so one actual surface vertex is a valid witness.
            boxes.query(
                &mut box_budget,
                |lo, hi| lo.cmple(min).all() && hi.cmpge(max).all(),
                |outer| {
                    if outer == inner {
                        return Ok(());
                    }
                    checks = checks
                        .checked_sub(1)
                        .ok_or(Invalid("shell containment pair budget exceeded"))?;
                    let tree = trees[outer].get_or_insert_with(|| {
                        TriangleTree::new(groups[outer].iter().map(|&i| (i, faces[i].points(mesh))))
                    });
                    let mut inside = false;
                    tree.query(
                        &mut ray_budget,
                        |lo, hi| {
                            hi.x > p.x && lo.y <= p.y && hi.y >= p.y && lo.z <= p.z && hi.z >= p.z
                        },
                        |i| {
                            checks = checks
                                .checked_sub(1)
                                .ok_or(Invalid("shell containment pair budget exceeded"))?;
                            inside ^= predicates::crosses_ray(faces[i].precise(mesh), p.as_dvec3());
                            Ok(())
                        },
                    )?;
                    depths[inner] += usize::from(inside);
                    Ok(())
                },
            )?;
        }
    }
    for (s, depth) in report.shells.iter_mut().zip(depths) {
        s.nesting_depth = Some(depth);
        s.inverted = (s.signed_volume < 0.) != (depth % 2 == 1);
        report.inverted_shells += usize::from(s.inverted);
    }
    Ok(())
}
