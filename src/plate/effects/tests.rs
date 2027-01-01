use super::*;
use serde_json::json;

fn render(size: [u32; 2], pixels: &[Vec4], effects: &[Value], time: f64) -> Frame {
    let [w, h] = size;
    let mut f = Frame::new(w, h).unwrap();
    f.enable_linear();
    let planes = f.planes_mut();
    for ((c, a), v) in planes
        .linear
        .unwrap()
        .iter_mut()
        .zip(planes.rgba.as_chunks_mut::<4>().0)
        .zip(pixels)
    {
        *c = v.truncate();
        a[3] = (255. * v.w).round() as u8;
    }
    validate(effects, 10, &Luts::new()).unwrap();
    apply(
        &mut f,
        effects,
        None,
        time,
        [0., 0., w as f32, h as f32],
        size,
        Affine2::IDENTITY,
        1.,
        &Luts::new(),
        None,
    )
    .unwrap();
    f
}

#[test]
fn curves_order_and_transactional_validation() {
    let grade =
        json!({"type":"grade","stops":[{"at":-1,"value":0,"ease":"smooth"},{"at":3,"value":2}]});
    let input = Vec4::splat(0.25).with_w(1.);
    let invert = json!({"type":"invert"});
    let out = render([1, 1], &[input], &[grade.clone(), invert.clone()], 1.);
    assert_eq!(out.linear().unwrap()[0], Vec3::splat(0.5));
    let mut out = render([1, 1], &[input], &[invert, grade.clone()], 1.);
    let original = out.linear().unwrap()[0];
    assert_eq!(original, Vec3::splat(1.5));
    let invalid = json!({"type":"mask"});
    assert!(
        apply(
            &mut out,
            &[grade, invalid],
            None,
            2.,
            [0., 0., 1., 1.],
            [1, 1],
            Affine2::IDENTITY,
            1.,
            &Luts::new(),
            None,
        )
        .is_err()
    );
    assert_eq!(original, out.linear().unwrap()[0]);
    for v in [
        json!({"type":"blur","radius":251}),
        json!({"type":"grade","stops":[{"at":1,"value":0},{"at":1,"value":1}]}),
        json!({"type":"grade","stops":[{"at":1,"value":0,"ease":"bezier"}]}),
        json!({"type":"grade","extraneous":1}),
        json!({"type":"lut","src":"missing","space":"linear"}),
        json!({"type":"corner_pin","corners":[[0,0],[1,1],[0,1],[1,0]]}),
    ] {
        assert!(validate(&[v], 10, &Luts::new()).is_err());
    }
    assert!(validate(&vec![json!({"type":"invert"}); 17], 10, &Luts::new()).is_err());
}

#[test]
fn outgoing_bezier_and_boolean_hold() {
    let g = json!({"type":"grade","stops":[{"at":0,"value":0,"ease":"bezier","bezier":[0.25,0,0.75,1]},{"at":1,"value":2}]});
    let out = render([1, 1], &[Vec4::ONE], &[g], 0.5);
    assert!((out.linear().unwrap()[0].x - 2.).abs() < 1e-5);
    let key =
        json!({"type":"hsl_secondary","matte":[{"at":0,"value":false},{"at":2,"value":true}]});
    let red = Vec3::X.extend(1.);
    let before = render([1, 1], &[red], std::slice::from_ref(&key), 1.99);
    let after = render([1, 1], &[red], &[key], 2.);
    assert_eq!(before.linear().unwrap()[0], Vec3::X);
    assert_eq!(after.linear().unwrap()[0], Vec3::ONE);
}

#[test]
fn key_blur_and_shadow_keep_coverage_separate_from_straight_color() {
    let key = json!({"type":"chroma_key"});
    let red = Vec3::X.extend(1.);
    let green = Vec3::Y.extend(1.);
    let keyed = render([3, 1], &[green, red, green], std::slice::from_ref(&key), 0.);
    assert_eq!(keyed.rgba()[3], 0);
    assert_eq!(keyed.rgba()[7], 255);
    let blur = json!({"type":"blur","radius":2});
    let blurred = render([3, 1], &[green, red, green], &[key, blur], 0.);
    assert!(blurred.rgba()[3] > 0 && blurred.rgba()[7] < 255);
    assert_eq!(blurred.linear().unwrap(), &[Vec3::X; 3]);
    let shadow = json!({"type":"drop_shadow","radius":0,"dx":1,"dy":0,"tint":[0,0,1,0.5]});
    let o = render([2, 1], &[red, Vec4::ZERO], &[shadow], 0.);
    assert_eq!(o.linear().unwrap(), &[Vec3::X, Vec3::Z]);
    assert_eq!(o.rgba()[7], 128);
}

#[test]
fn geometry_and_resolution() {
    let mask = json!({"type":"mask","shape":"rounded_box","center_x":0.5,"center_y":0.5,"half_width":0.5,"half_height":0.5});
    let mut out = render([4, 2], &[Vec4::ONE; 8], &[], 0.);
    apply(
        &mut out,
        &[mask],
        None,
        0.,
        [0., 0., 4., 2.],
        [2, 1],
        Affine2::IDENTITY,
        1.,
        &Luts::new(),
        None,
    )
    .unwrap();
    let a = out
        .rgba()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| p[3])
        .collect::<Vec<_>>();
    assert_eq!(a, [255, 255, 0, 0, 255, 255, 0, 0]);
    let pin = json!({"type":"corner_pin","corners":[[1,0],[3,0],[3,1],[1,1]]});
    let out = render([2, 1], &[Vec4::ONE; 2], &[pin], 0.);
    assert_eq!(out.rgba()[3], 0);
    assert_eq!(out.rgba()[7], 255);
}

#[test]
fn bounded_spatial_and_seeded_effects() {
    let pixels = [Vec4::splat(0.5); 35];
    let effects = [
        json!({"type":"fractal_noise","seed":4294967295u32}),
        json!({"type":"turbulent_displace","dx":2,"dy":3,"ramp":{"start":0,"end":3,"end_strength":0}}),
        json!({"type":"film_grain","seed":45}),
        json!({"type":"frame","radius":3,"shadow_alpha":0.3}),
        json!({"type":"directional_blur","length":3.5,"angle":25,"edge":"transparent"}),
        json!({"type":"luma_key","level":0.1}),
        json!({"type":"matte_cleanup","choke":-1.5,"feather":2}),
        json!({"type":"glow","threshold":0,"intensity":12}),
    ];
    let a = render([7, 5], &pixels, &effects, 2.);
    let b = render([7, 5], &pixels, &effects, 2.);
    assert_eq!(a.linear(), b.linear());
    assert_eq!(a.rgba(), b.rgba());
    assert!(a.linear().unwrap().iter().all(|c| c.is_finite()));
    assert!(a.linear().unwrap().iter().any(|c| c.x > 0.));
}

#[test]
fn directional_exposure_integrates_bilinear_tent_and_preserves_constant_edges() {
    let mut pixels = [Vec4::ZERO; 5];
    pixels[2] = Vec4::ONE;
    let fx = json!({"type":"directional_blur","length":2,"edge":"transparent"});
    let out = render([5, 1], &pixels, &[fx], 0.);
    let alpha = out
        .rgba()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|v| v[3])
        .collect::<Vec<_>>();
    assert_eq!(alpha, [0, 64, 128, 64, 0]);
    let fx = json!({"type":"directional_blur","length":50,"angle":71,"bias":0.45});
    let out = render([3, 3], &[Vec4::ONE; 9], &[fx], 0.);
    assert!(out.rgba().as_chunks::<4>().0.iter().all(|v| v[3] == 255));
}

#[test]
fn fractional_frame_and_bloom_guard_pixels() {
    let fx = json!({"type":"frame","rect":[0.5,0.5,1,1]});
    let f = render([2, 2], &[Vec4::ONE; 4], &[fx], 0.);
    assert!(f.rgba().as_chunks::<4>().0.iter().all(|v| v[3] == 64));
    let mut pixels = [Vec4::ZERO; 9];
    pixels[0] = Vec4::ONE;
    let glow = json!({"type":"glow","radius":5,"threshold":0,"intensity":8});
    let f = render([3, 3], &pixels, &[glow], 0.);
    assert!(f.rgba()[7] > 0 && f.rgba()[7] < 255);
    assert_eq!(f.rgba()[7], f.rgba()[15]);
    assert!((f.linear().unwrap()[1] - Vec3::ONE).length() < 1e-5);
}

#[test]
fn lut_interpolates_in_requested_space_with_straight_rgb() {
    let swap =
        Lut::parse("LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 0 1\n1 0 1\n0 1 0\n1 1 0\n0 1 1\n1 1 1\n")
            .unwrap();
    let tables = Luts::from([("swap".to_owned(), swap)]);
    for (space, intensity) in [("srgb", 0.21404114), ("linear", 0.5)] {
        let fx = json!({"type":"lut","src":"swap","space":space,"strength":[{"at":0,"value":0},{"at":1,"value":1}]});
        let mut clip = render([1, 1], &[Vec3::Z.extend(0.5)], &[], 0.);
        apply(
            &mut clip,
            &[fx],
            None,
            0.5,
            [0., 0., 1., 1.],
            [1, 1],
            Affine2::IDENTITY,
            1.,
            &tables,
            None,
        )
        .unwrap();
        assert_eq!(clip.rgba()[3], 128);
        let expected = vec3(0., intensity, intensity);
        assert!((clip.linear().unwrap()[0] - expected).length() < 2e-6);
    }
    for bad in [
        json!({"type":"lut","src":"swap"}),
        json!({"type":"lut","src":"swap","space":"display"}),
        json!({"type":"lut","src":"swap","space":"linear","strength":2}),
        json!({"type":"light_wrap","only_lighten":[{"at":0,"value":true,"ease":"smooth"}]}),
        json!({"type":"light_wrap","radius":65}),
    ] {
        assert!(validate(&[bad], 10, &tables).is_err());
    }
}

#[test]
fn light_wrap_uses_forward_pose_and_ignores_occluded_donors() {
    let size = [5, 1];
    let blue = Vec3::Z.extend(1.);
    let red = Vec3::X.extend(0.5);
    let green = Vec3::Y.extend(1.);
    // The foreground shifts right by a pixel at composite time. The only
    // exposed donor touching the receiver is now the translucent red site.
    let back = render(size, &[green, red, green, green, green], &[], 0.);
    let front = [Vec4::ZERO, blue, blue, blue, blue];
    let amount = (9. / 17.) * (128. / 255.);
    let cases = [
        (0., Vec3::Z + Vec3::X * amount),
        (1., Vec3::Z.lerp(Vec3::X, amount)),
        (2., Vec3::splat(amount)),
    ];
    for (time, expected) in cases {
        let fx = json!({"type":"light_wrap","radius":1,"edge_width":1,"strength":1,
            "only_lighten":[{"at":0,"value":true},{"at":1,"value":false}],
            "matte":[{"at":0,"value":false},{"at":2,"value":true}]});
        let mut clip = render(size, &front, &[], 0.);
        apply(
            &mut clip,
            &[fx],
            None,
            time,
            [0., 0., 5., 1.],
            size,
            Affine2::from_translation(-Vec2::X),
            1.,
            &Luts::new(),
            Some(&back),
        )
        .unwrap();
        let c = clip.linear().unwrap()[2];
        assert!((c - expected).length() < 1e-5, "{time}: {c:?}");
        assert_eq!(clip.rgba()[4 * 2 + 3], 255);
        assert_eq!(clip.rgba()[4 + 3], 0);
    }
}

#[test]
fn missing_backdrop_is_an_error_before_frame_commit() {
    let mut clip = render([1, 1], &[Vec4::ONE], &[], 0.);
    let effects = [json!({"type":"invert"}), json!({"type":"light_wrap"})];
    assert!(
        apply(
            &mut clip,
            &effects,
            None,
            0.,
            [0., 0., 1., 1.],
            [1, 1],
            Affine2::IDENTITY,
            1.,
            &Luts::new(),
            None
        )
        .is_err()
    );
    assert_eq!(clip.linear().unwrap()[0], Vec3::ONE);
}

#[test]
fn light_wrap_has_no_seam_between_filtered_strips() {
    let n = 531;
    let mut pixels = vec![Vec4::ZERO; n];
    for y in [70, 256, 512] {
        pixels[y] = Vec3::Z.extend(1.);
    }
    let size = [1, n as u32];
    let mut clip = render(size, &pixels, &[], 0.);
    let back = render(size, &vec![Vec3::X.extend(1.); n], &[], 0.);
    let fx = json!({"type":"light_wrap","radius":64,"edge_width":8});
    apply(
        &mut clip,
        &[fx],
        None,
        0.,
        [0., 0., 1., n as f32],
        size,
        Affine2::IDENTITY,
        1.,
        &Luts::new(),
        Some(&back),
    )
    .unwrap();
    let colors = clip.linear().unwrap();
    assert!(colors[70].x > 0.);
    assert_eq!(colors[70], colors[256]);
    assert_eq!(colors[70], colors[512]);
}

#[test]
fn signed_hdr_lut_outputs_and_domain_clamps_survive_the_clip_stack() {
    let cube = Lut::parse(&format!(
        "DOMAIN_MIN -1 -1 -1\nDOMAIN_MAX 2 2 2\nLUT_3D_SIZE 2\n{}",
        "-0.25 2 0.5\n".repeat(8)
    ))
    .unwrap();
    let tables = Luts::from([("look".to_owned(), cube)]);
    let mut clip = render([1, 1], &[vec3(-2., 4., 0.).extend(1.)], &[], 0.);
    let fx = json!({"type":"lut","src":"look","space":"srgb"});
    apply(
        &mut clip,
        &[fx],
        None,
        0.,
        [0., 0., 1., 1.],
        [1, 1],
        Affine2::IDENTITY,
        1.,
        &tables,
        None,
    )
    .unwrap();
    let c = clip.linear().unwrap()[0];
    assert!(
        (c - vec3(-0.05087609, 4.953846, 0.21404114))
            .abs()
            .max_element()
            < 1e-5,
        "{c}"
    );
}
