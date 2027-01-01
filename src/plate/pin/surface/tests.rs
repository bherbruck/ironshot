use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::json;

fn rectangle() -> Value {
    let points = json!([[0, 0], [128, 0], [0, 128], [128, 128]]);
    json!({
        "model":"surface","version":1,"width":200,"height":200,"from":0,"to":2,
        "reference_frame":0,
        "grid":{"cols":2,"rows":2,"coordinates":"pixel_centers_0_based",
            "order":"row_major_top_down","diagonal":"tl_br","reference":points},
        "frames":[
            {"status":"reference","vertices":points},
            {"status":"tracked","vertices":[[2,0],[130,0],[2,128],[130,128]]}
        ]
    })
}

#[test]
fn translation_preserves_centers_and_excludes_outside_pixels() {
    let track = rectangle();
    validate(&track).unwrap();
    let m = Map::new(&track, 0, 0.5, 1.).unwrap();
    let [a, b] = m.bounds();
    assert_eq!(a, Vec2::new(1.5, 0.5));
    assert_eq!(b, Vec2::new(129.5, 128.5));
    assert_eq!(m.resolve(a), Some((Vec2::ZERO, Vec3::new(1., 0., 1.))));
    assert_eq!(m.resolve(b).unwrap().0, Vec2::ONE);
    assert!(m.resolve(a - Vec2::X).is_none());
    assert!(m.resolve(Vec2::NAN).is_none());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn perspective_and_bent_interior_round_trip() {
    let mut track = rectangle();
    track["frames"][1]["vertices"] = json!([[0, 0], [120, 0], [0, 120], [60, 120]]);
    validate(&track).unwrap();
    let m = Map::new(&track, 1, 0., 1.).unwrap();
    let p = Vec2::new(40.5, 80.5);
    assert!(DVec2::from(m.project([0.5, 0.5]).unwrap()).abs_diff_eq(p.as_dvec2(), 1e-9));
    assert!(m.resolve(p).unwrap().0.abs_diff_eq(Vec2::splat(0.5), 1e-6));
    assert!(m.resolve(Vec2::splat(118.)).is_none());

    let mut track = rectangle();
    let reference: Vec<[i32; 2]> = (0..9).map(|i| [(i % 3) * 64, (i / 3) * 64]).collect();
    track["grid"]["rows"] = 3.into();
    track["grid"]["cols"] = 3.into();
    track["grid"]["reference"] = json!(reference);
    track["frames"][0]["vertices"] = json!(reference);
    track["frames"][1]["vertices"] = json!(reference);
    track["frames"][1]["vertices"][4] = json!([80, 48]);
    validate(&track).unwrap();
    let m = Map::new(&track, 0, 0.5, 1.).unwrap();
    assert_eq!(m.project([0.5, 0.5]), Some([72.5, 56.5]));
    for i in 0..=16 {
        for j in 0..=16 {
            let uv = DVec2::new(f64::from(i), f64::from(j)) / 16.;
            let p = DVec2::from(m.project(uv.to_array()).unwrap());
            assert!(
                m.resolve(p.as_vec2())
                    .unwrap()
                    .0
                    .abs_diff_eq(uv.as_vec2(), 1e-6)
            );
        }
    }
}

#[test]
fn a_back_face_writes_depth_and_wins_exact_ties() {
    let mut track = rectangle();
    track["grid"]["cols"] = 3.into();
    track["grid"]["reference"] =
        json!([[0, 0], [64, 0], [128, 0], [0, 128], [64, 128], [128, 128]]);
    for frame in track["frames"].as_array_mut().unwrap() {
        frame["vertices"] = json!([[0, 0], [8, 0], [0, 0], [0, 8], [8, 8], [0, 8]]);
    }
    track["depths"] = json!([[1, 0.5, 0, 1, 0.5, 0], [0, 0.5, 1, 0, 0.5, 1]]);
    validate(&track).unwrap();
    let front = Map::new(&track, 0, 0.25, 1.).unwrap();
    let p = Vec2::new(2.5, 4.5);
    assert_eq!(front.resolve(p).unwrap().0, Vec2::new(0.125, 0.5));
    #[cfg(not(target_arch = "wasm32"))]
    assert_eq!(front.project([0.875, 0.5]), None);
    for phase in [0.5, 0.75, 1.] {
        let m = Map::new(&track, 0, phase, 1.).unwrap();
        assert!(m.resolve(p).is_none());
        #[cfg(not(target_arch = "wasm32"))]
        assert_eq!(m.project([0.125, 0.5]), None);
    }
}

#[test]
fn cloth_interpolates_uv_sheen_visibility_and_dense_light() {
    let mut track = rectangle();
    let field = |x| {
        let mut values = [0, 0, 2048, 512, 1024, 0].repeat(81);
        values[40 * 6] = x;
        values
    };
    let heights = STANDARD.encode([0u8; 200]);
    let gains = STANDARD.encode([192u8; 100]);
    track["cloth"] = json!({
        "axis":9,"height_axis":10,"source":"depth",
        "fields":[field(0),field(1024)],"heights":[heights,heights],"gains":[gains,gains]
    });
    validate(&track).unwrap();
    let m = Map::new(&track, 0, 0.5, 0.5).unwrap();
    let (uv, light) = m.resolve(Vec2::new(65.5, 64.5)).unwrap();
    assert_eq!(light, Vec3::new(1., 0.125, 0.25));
    assert_eq!(uv, Vec2::new(0.5 + 1. / 128., 0.5));
    #[cfg(not(target_arch = "wasm32"))]
    {
        let p = m.project(uv.as_dvec2().to_array()).unwrap();
        assert!(DVec2::from(p).abs_diff_eq(DVec2::new(65.5, 64.5), 1e-6));
    }
    track["cloth"]["fields"][1] = json!(field(4096));
    assert!(validate(&track).is_err());
    track["cloth"]["fields"][1] = json!(field(0));
    track["cloth"]["gains"][1] = json!("not base64");
    assert!(validate(&track).is_err());
}

#[test]
fn invalid_geometry_and_mid_interval_collapse_are_rejected() {
    let mut track = rectangle();
    track["frames"][1]["vertices"] = json!([[128, 128], [0, 128], [128, 0], [0, 0]]);
    assert!(validate(&track).is_err());
    assert!(Map::new(&track, 0, 0.5, 1.).is_err());
    for (path, bad) in [
        ("/grid/cols", json!(1)),
        ("/grid/rows", json!(18)),
        ("/grid/diagonal", json!("bl_tr")),
        ("/grid/reference/1", json!([10, 20])),
        ("/frames/1/vertices", json!([])),
        ("/frames/0/vertices/1", json!([65537, 10])),
    ] {
        let mut track = rectangle();
        *track.pointer_mut(path).unwrap() = bad;
        assert!(validate(&track).is_err(), "{path}");
    }
    let mut track = rectangle();
    track["depths"] = json!([[0, 0, 0, 0], [0, 0, 0, 2]]);
    assert!(validate(&track).is_err());
    assert!(Map::new(&track, 1, 0.1, 1.).is_err());
}

fn print_track() -> Value {
    let mut track = rectangle();
    let samples = [0, 0, 4096, 1024, 2048, 0].repeat(81);
    let heights = |sign: i16| {
        let bytes: Vec<_> = (0i16..121)
            .flat_map(|i| (sign * (i % 11 - 5) * 3000).to_le_bytes())
            .collect();
        STANDARD.encode(bytes)
    };
    let gains = STANDARD.encode([192u8; 121]);
    track["cloth"] = json!({
        "axis":9,"height_axis":11,"source":"depth+normals",
        "fields":[samples,samples],"heights":[heights(1),heights(-1)],"gains":[gains,gains]
    });
    track
}

#[test]
fn strength_blends_rendered_color_without_changing_coverage() {
    use ironshot::glam::Vec4;
    let track = print_track();
    validate(&track).unwrap();
    let m = Map::new(&track, 0, 0., 1.).unwrap();
    let ink = Vec4::new(0.15, 0.08, 0.02, 0.5);
    let p = Vec2::splat(64.5);
    let uv = m.resolve(p).unwrap().0;
    let plain = ink * 0.5;
    let mut colors = Vec::new();
    for finish in ["ink", "embroidery", "vinyl", "foil"] {
        let render = |strength: f32| {
            let controls = Print::new(&json!({"material":{"finish":finish,"strength":strength}}))
                .unwrap()
                .with_size(Vec2::new(80., 128.));
            m.print(p, uv, ink, &controls, |_| ink)
        };
        let full = render(1.);
        assert!(full.is_finite());
        assert_eq!(full.w, plain.w);
        assert!(full.truncate().max_element() < full.w);
        assert!(!full.abs_diff_eq(plain, 1e-5));
        assert!(render(0.25).abs_diff_eq(plain.lerp(full, 0.25), 1e-6));
        assert!(!colors.contains(&full));
        colors.push(full);
    }
    assert!(Print::new(&json!({"material":{"finish":"foil","strength":0}})).is_none());
    assert!(Print::new(&json!({})).is_none());
}

#[test]
fn dense_relief_interpolates_before_shading_and_recedes_at_distance() {
    use ironshot::glam::Vec4;
    let track = print_track();
    let sample = |t: f64, relief: f32| {
        let map = Map::new(&track, 0, t, 1.).unwrap();
        let settings = Print::new(&json!({
            "cloth":{"relief":relief,"deformation":0},
            "material":{"finish":"vinyl","light":180}
        }))
        .unwrap();
        let p = Vec2::new(64.5 + 2. * t as f32, 64.5);
        let uv = map.resolve(p).unwrap().0;
        let ink = Vec4::new(0.1, 0.1, 0.1, 1.);
        map.print(p, uv, ink, &settings, |_| ink)
    };
    let flat = sample(0., 0.);
    assert_eq!(flat.w, 1.);
    assert!(sample(0., 1.).x > flat.x + 0.04);
    assert!(sample(1., 1.).x < flat.x - 0.02);
    assert!(sample(0.5, 1.).abs_diff_eq(flat, 1e-6));
    let map = Map::new(&track, 0, 0., 1.).unwrap();
    let field = map.cloth.as_ref().unwrap();
    let uv = DVec2::splat(0.5);
    assert!(field.slope(uv, 0., 1.).x < -0.9);
    assert_eq!(field.slope(uv, 1., 1.), Vec2::ZERO);
}

#[test]
fn artwork_alpha_drives_only_the_lit_bevel() {
    use ironshot::glam::Vec4;
    let map = Map::new(&print_track(), 0, 0., 1.).unwrap();
    let p = Vec2::splat(64.5);
    let uv = map.resolve(p).unwrap().0;
    let settings = Print::new(&json!({"material":{"finish":"embroidery","light":0}}))
        .unwrap()
        .with_size(Vec2::new(128., 64.));
    let ink = Vec4::new(0.1, 0.08, 0.05, 0.5);
    let left = map.print(p, uv, ink, &settings, |q| {
        if q.x <= uv.x { ink } else { Vec4::ZERO }
    });
    let right = map.print(p, uv, ink, &settings, |q| {
        if q.x >= uv.x { ink } else { Vec4::ZERO }
    });
    assert_eq!(left.w, right.w);
    assert!(left.x > right.x);
    assert_eq!(
        map.print(p, uv, Vec4::ZERO, &settings, |_| panic!(
            "unnecessary bevel sample"
        )),
        Vec4::ZERO
    );
}

#[test]
fn screen_print_threads_average_out_when_smaller_than_two_pixels() {
    use ironshot::glam::Vec4;
    let render = |size: u32| {
        let mut track = print_track();
        let points = json!([[0, 0], [size, 0], [0, size], [size, size]]);
        track["frames"][0]["vertices"] = points;
        let map = Map::new(&track, 0, 0., 1.).unwrap();
        let p = Vec2::splat(0.5 + size as f32 * 0.5);
        let uv = map.resolve(p).unwrap().0;
        let ink = Vec4::new(0.1, 0.1, 0.1, 1.);
        let settings = Print::new(&json!({"material":{"finish":"ink"},"cloth":{"occlusion":0}}))
            .unwrap()
            .with_size(Vec2::splat(128.));
        map.print(p, uv, ink, &settings, |_| ink).x
    };
    let average = 0.1 * 0.96 + 0.004 + 0.018 * 0.25;
    assert!((render(128) - average).abs() < 1e-6);
    assert!((render(2048) - (average + 0.1 * 0.144)).abs() < 1e-6);
}
