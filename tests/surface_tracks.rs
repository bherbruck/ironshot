use ironshot::{
    Frame, Lighting, ToneMap,
    glam::{Vec2, vec2},
    tracking::{SurfaceError, SurfaceMesh, SurfaceTracker},
};

const LO: Vec2 = Vec2::new(25., 18.);
const HI: Vec2 = Vec2::new(241., 174.);

fn noise(p: Vec2, seed: u32) -> f32 {
    let hash = |x: i32, y: i32| {
        let mut v = (x as u32).wrapping_mul(378551) ^ (y as u32).wrapping_mul(199933) ^ seed;
        v = (v ^ (v >> 16)).wrapping_mul(0x7feb352d);
        v = (v ^ (v >> 15)).wrapping_mul(0x846ca68b);
        (v ^ (v >> 16)) as f32 / u32::MAX as f32
    };
    let i = p.floor().as_ivec2();
    let f = p - p.floor();
    let row = |y| hash(i.x, y) * (1. - f.x) + hash(i.x + 1, y) * f.x;
    row(i.y) * (1. - f.y) + row(i.y + 1) * f.y
}

fn warp(p: Vec2, t: f32, jump: f32) -> Vec2 {
    p + vec2(
        jump + 2.4 * t + 5. * (0.041 * p.y).sin() * (0.29 * t).sin(),
        7. * (0.032 * p.x + 0.013 * p.y).cos() * (0.37 * t).sin(),
    )
}

fn plate(t: f32, jump: f32, cover: Option<f32>, seed: u32) -> Frame {
    let mut frame = Frame::new(360, 192).unwrap();
    let mut pixels = Vec::with_capacity(360 * 192 * 4);
    for y in 0..192 {
        for x in 0..360 {
            let p = vec2(x as f32 + 0.5, y as f32 + 0.5);
            let mut q = p - vec2(jump + 2.4 * t, 0.);
            for _ in 0..6 {
                q += p - warp(q, t, jump);
            }
            let mut v = if q.cmpge(LO).all() && q.cmplt(HI).all() {
                38. + (135. * noise(q / 3.5, seed) + 58. * noise(q / 1.8, seed.wrapping_add(1)))
                    * (1. + 0.14 * (q.x / 40. + t).sin())
            } else {
                21.
            };
            if cover.is_some_and(|mid| (p.x - mid).abs() < 33.) {
                v = 25. + 187. * noise((p - vec2(t, 0.)) / 3.5, 98765);
            }
            let v = v.round() as u8;
            pixels.extend_from_slice(&[v, v, v, 255]);
        }
    }
    frame.replace_rgba(&pixels).unwrap();
    frame
}

#[test]
fn nonrigid_motion_stays_attached_through_a_textured_occluder() {
    let mut tracker = SurfaceTracker::new(&plate(0., 0., None, 42), LO, HI, [8, 7]).unwrap();
    let mut errors = Vec::new();
    let mut recovered = 0;
    let mut ids = Vec::new();
    for i in 1..=18 {
        let t = i as f32;
        let plate = plate(t, 0., (3..=13).contains(&i).then_some(25. + 18. * t), 42);
        let track = tracker.track(&plate).unwrap();
        assert!(track.inliers > 60);
        assert!(track.confidence.iter().all(|x| (0.0..=1.).contains(x)));
        if i == 1 {
            ids = track.matches.iter().map(|m| m.reference).collect();
        }
        for m in &track.matches {
            assert_eq!(ids[m.id], m.reference);
            if m.recovered_after >= 2 {
                let error = warp(m.reference, t, 0.).distance(m.observed.unwrap());
                assert!(
                    error < 4.,
                    "incorrectly recovered id {} at frame {i} ({error} px)",
                    m.id
                );
                recovered += 1;
            }
        }
        for y in 1..10 {
            for x in 1..14 {
                let uv = vec2(x as f32 / 14., y as f32 / 10.);
                let p = track.mesh.position(uv).unwrap();
                assert!(track.mesh.uv(p).unwrap().distance(uv) < 1e-4);
                errors.push(p.distance(warp(LO + uv * (HI - LO), t, 0.)));
            }
        }
    }
    errors.sort_by(f32::total_cmp);
    let p95 = errors[errors.len() * 95 / 100];
    let mean = errors.iter().sum::<f32>() / errors.len() as f32;
    eprintln!(
        "surface stress: {} pins, mean {mean:.3} px, p95 {p95:.3} px, {recovered} recoveries",
        errors.len()
    );
    assert!(mean < 1.0 && p95 < 2.8 && recovered > 90);
}

#[test]
fn a_long_gap_and_a_different_texture_cannot_change_the_reference() {
    let reference = plate(0., 0., None, 41);
    let mut tracker = SurfaceTracker::new(&reference, LO, HI, [6, 5]).unwrap();
    let first = tracker.track(&plate(1., 0., None, 41)).unwrap();
    assert_eq!(
        tracker.track(&Frame::new(1, 1).unwrap()),
        Err(SurfaceError::SizeMismatch)
    );
    for t in 2..7 {
        let distractor = if t == 3 {
            Frame::new(360, 192).unwrap()
        } else {
            plate(t as f32, 0., None, 92)
        };
        assert_eq!(tracker.track(&distractor), Err(SurfaceError::Lost));
        assert_eq!(tracker.last_mesh(), &first.mesh);
        assert_eq!(tracker.missed_frames(), t - 1);
    }
    let track = tracker.track(&plate(7., 65., None, 41)).unwrap();
    assert_eq!(track.recovered_after, 5);
    assert!(track.inliers > 125);
    for m in track.matches.iter().filter(|m| m.observed.is_some()) {
        assert!(m.recovered_after >= 5);
        assert_eq!(m.reference, first.matches[m.id].reference);
        assert!(m.observed.unwrap().distance(warp(m.reference, 7., 65.)) < 3.);
    }
    tracker.reset();
    assert_eq!(tracker.track(&plate(1., 0., None, 41)).unwrap(), first);
}

#[test]
fn grid_rejects_folds_overlaps_and_blank_references() {
    let a = vec2(1., 1.);
    let corners = vec![Vec2::ZERO, Vec2::X, a, Vec2::Y];
    assert_eq!(
        SurfaceMesh::new([2, 2], corners),
        Err(SurfaceError::InvalidMesh)
    );
    // Positive Jacobians everywhere, but the strip wraps 1.5 turns.
    let strip = (0..14)
        .map(|i| [Vec2::X, Vec2::Y, Vec2::NEG_X, Vec2::NEG_Y][(i % 7) % 4] * (2. - (i / 7) as f32))
        .collect();
    assert_eq!(
        SurfaceMesh::new([7, 2], strip),
        Err(SurfaceError::InvalidMesh)
    );
    let blank = Frame::new(300, 200).unwrap();
    assert!(matches!(
        SurfaceTracker::new(&blank, LO, HI, [5, 5]),
        Err(SurfaceError::NoTexture)
    ));
    assert!(matches!(
        SurfaceTracker::new(&blank, LO, HI, [0, 2]),
        Err(SurfaceError::InvalidRegion)
    ));
}

#[test]
fn compositing_blends_shared_edges_once_and_honors_foreground() {
    let mesh = SurfaceMesh::new(
        [3, 2],
        vec![
            Vec2::ZERO,
            vec2(5., 0.),
            vec2(9., 0.),
            vec2(0., 5.),
            vec2(4., 5.),
            vec2(9., 5.),
        ],
    )
    .unwrap();
    let mut plate = Frame::new(9, 5).unwrap();
    plate.enable_linear();
    let mut decal = Frame::new(2, 2).unwrap();
    decal.replace_rgba(&[255, 127, 0, 128].repeat(4)).unwrap();
    let lighting = Lighting {
        tone_map: ToneMap::Clip,
        ..Default::default()
    };
    let mut mask = [255; 45];
    mask[20] = 0;
    mask[21] = 128;
    assert_eq!(
        mesh.composite_masked(&mut plate, &decal, 1., &lighting, Some(&mask[..44])),
        Err(SurfaceError::InvalidComposite)
    );
    mesh.composite_masked(&mut plate, &decal, 1., &lighting, Some(&mask))
        .unwrap();
    for (i, p) in plate.rgba().as_chunks::<4>().0.iter().enumerate() {
        let expected = match i {
            20 => 0,
            21 => 64,
            _ => 128,
        };
        assert_eq!(p[3], expected);
        if i != 20 {
            assert_eq!(&p[..3], &[255, 127, 0]);
        }
    }
}

#[test]
fn visibility_disambiguates_two_identical_products_during_relocation() {
    let original = plate(0., 0., None, 7);
    let mut tracker = SurfaceTracker::new(&original, LO, HI, [6, 5]).unwrap();
    let mut twins = Frame::new(720, 192).unwrap();
    let mut bytes = Vec::new();
    for row in original.rgba().as_chunks::<1440>().0 {
        bytes.extend_from_slice(row);
        bytes.extend_from_slice(row);
    }
    twins.replace_rgba(&bytes).unwrap();
    // A size change is a new clip, not a lost observation.
    assert_eq!(tracker.track(&twins), Err(SurfaceError::SizeMismatch));
    let mut tracker = SurfaceTracker::new(&twins, LO, HI, [6, 5]).unwrap();
    assert_eq!(
        tracker.track_masked(&twins, &[]),
        Err(SurfaceError::InvalidMask)
    );
    let mut matte = vec![0; 720 * 192];
    assert_eq!(
        tracker.track_masked(&twins, &matte),
        Err(SurfaceError::Lost)
    );
    for row in matte.as_chunks_mut::<720>().0 {
        row[360..].fill(255);
    }
    let result = tracker.track_masked(&twins, &matte).unwrap();
    assert_eq!(result.recovered_after, 1);
    for m in &result.matches {
        if let Some(p) = m.observed {
            let error = p.distance(m.reference + vec2(360., 0.));
            assert!(error < 0.35, "id {} displaced {error} px", m.id);
        }
    }
    assert!(result.inliers > 260);
}

#[test]
fn extraction_preserves_the_rest_texture_and_clears_outside_pixels() {
    let mut source = Frame::new(2, 2).unwrap();
    source
        .replace_rgba(&[
            217, 11, 8, 255, 11, 15, 20, 128, 230, 40, 25, 192, 15, 16, 17, 255,
        ])
        .unwrap();
    let mesh = SurfaceMesh::new(
        [2, 2],
        vec![vec2(-1., 0.), vec2(2., 0.), vec2(-1., 2.), vec2(2., 2.)],
    )
    .unwrap();
    let mut texture = Frame::new(3, 2).unwrap();
    texture.replace_rgba(&[255; 24]).unwrap();
    texture.enable_linear();
    let lighting = Lighting {
        tone_map: ToneMap::Clip,
        ..Default::default()
    };
    mesh.extract(&source, &mut texture, &lighting);
    assert_eq!(&texture.rgba()[..4], &[0; 4]);
    assert_eq!(&texture.rgba()[4..12], &source.rgba()[..8]);
    assert_eq!(&texture.rgba()[16..], &source.rgba()[8..]);
    assert!(texture.linear().unwrap()[1].x > 0.6);
}
