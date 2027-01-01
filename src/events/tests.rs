use super::*;

fn row(frame: u32, picture: u32, speed_sign: i32) -> Row {
    Row {
        frame,
        picture: Some(picture),
        comp_frame: None,
        speed_sign,
        pts_ns: Some(99_000_000),
    }
}

#[test]
fn held_and_reversed_pictures_count_every_displayed_frame() {
    let source = json!([{
        "id":"foot.left","kind":"step","picture":4,"sub_frame_ppm":250000,
        "world_pos_mm":[-2,20,40],"uv_ppm":[400000,0],"intensity_ppm":1000000,
        "tags":["wood"],"meta":{"boot":true}
    }]);
    let rows = [
        row(9, 4, -1),
        Row {
            picture: None,
            ..row(10, 4, 1)
        },
        Row {
            comp_frame: Some(13),
            ..row(1, 4, 1)
        },
        row(3, 4, 0),
    ];
    let (hits, trimmed) = resolve(
        &source,
        &rows,
        FrameRate::new(24, 1).unwrap(),
        1001,
        None,
        None,
    )
    .unwrap();
    assert_eq!(trimmed, json!([]));
    assert_eq!(hits.as_array().unwrap().len(), 3);
    assert_eq!(
        hits[0],
        json!({
            "id":"foot.left","kind":"step","picture":4,"source_frame":1005,"frame":1,
            "comp_frame":13,"occurrence":0,"occurrences":3,"sub_frame_ppm":250000,
            "sample_offset":0,"sample_48k":2500,"tags":["wood"],
            "world_pos_mm":[-2,20,40],"uv_ppm":[400000,0],"intensity_ppm":1000000
        })
    );
    assert_eq!(hits[1]["sample_48k"], 6500);
    assert_eq!(hits[2]["sample_48k"], 19500);
    assert_eq!(hits[2]["occurrence"], 2);
    assert!(hits[2].get("comp_frame").is_none());
}

#[test]
fn signed_offsets_override_subframes_and_ties_sort_by_id() {
    let events = json!([
        {"id":"z","kind":"hit","picture":0,"sample_offset":15,"sub_frame_ppm":900000},
        {"id":"n","kind":"hit","picture":0,"sample_offset":-480000},
        {"id":"a","kind":"hit","picture":0,"sample_offset":15},
        {"id":"start","kind":"hit","picture":0},
    ]);
    let (hits, _) = resolve(
        &events,
        &[row(0, 0, -1)],
        FrameRate::new(24, 1).unwrap(),
        -10,
        None,
        None,
    )
    .unwrap();
    let order: Vec<_> = hits
        .as_array()
        .unwrap()
        .iter()
        .map(|hit| {
            (
                hit["id"].as_str().unwrap(),
                hit["sample_48k"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(order, [("n", -480000), ("start", 0), ("a", 15), ("z", 15)]);
    assert_eq!(hits[0]["source_frame"], -10);
    assert_eq!(hits[0]["tags"], json!([]));
}

#[test]
fn round_absolute_boundaries_then_the_fraction_to_even() {
    let events = json!([{"id":"mid","kind":"echo","picture":2,"sub_frame_ppm":500000}]);
    let rows = [row(1, 2, 1), row(2, 2, -1)];
    let (hits, _) = resolve(
        &events,
        &rows,
        FrameRate::new(256, 3).unwrap(),
        0,
        None,
        None,
    )
    .unwrap();
    // Boundaries are 562, 1125 and 1688. The reverse fraction is 499999 ppm.
    assert_eq!(hits[0]["sample_48k"], 844);
    assert_eq!(hits[1]["sample_48k"], 1406);
    let (hits, _) = resolve(
        &events,
        &rows,
        FrameRate::new(30000, 1001).unwrap(),
        0,
        None,
        None,
    )
    .unwrap();
    // Boundaries are 1602, 3203 and 4805. Half of 1601 rounds down to 800.
    assert_eq!(hits[0]["sample_48k"], 2402);
    assert_eq!(hits[1]["sample_48k"], 4004);
}

#[test]
fn wide_products_keep_the_last_frame_and_cross_picture_order_exact() {
    let events = json!([
        {"id":"late","kind":"hit","picture":0,"sample_offset":1},
        {"id":"early","kind":"hit","picture":1,"sample_offset":-1},
    ]);
    // Near 1 fps with a deliberately large coprime fraction. At the last
    // u32 frame the exact time in seconds is the denominator.
    let rate = FrameRate::new(u32::MAX, u32::MAX - 1).unwrap();
    let rows = [row(u32::MAX, 0, 1), row(u32::MAX, 1, 1)];
    let (hits, _) = resolve(&events, &rows, rate, 0, None, None).unwrap();
    let start = i64::from(u32::MAX - 1) * 48_000;
    assert_eq!(hits[0]["sample_48k"], start - 1);
    assert_eq!(hits[1]["sample_48k"], start + 1);
}

#[test]
fn trimmed_ids_follow_source_order_after_combining_filters() {
    let events = json!([
        {"id":"earlier","kind":"hit","picture":2,"sample_offset":-5},
        {"id":"first","kind":"hit","picture":1},
        {"id":"later","kind":"hit","picture":2,"sub_frame_ppm":1,"sample_offset":-100},
        {"id":"other","kind":"cut","picture":0},
        {"id":"shown","kind":"hit","picture":3},
    ]);
    let rate = FrameRate::new(24, 1).unwrap();
    let (hits, trimmed) = resolve(&events, &[row(1, 3, 1)], rate, 0, None, Some("hit")).unwrap();
    assert_eq!(hits.as_array().unwrap().len(), 1);
    assert_eq!(trimmed, json!(["first", "earlier", "later"]));
    assert_eq!(
        resolve(&events, &[], rate, 0, Some("other"), Some("hit")).unwrap(),
        (json!([]), json!([]))
    );
    assert_eq!(
        resolve(&events, &[], rate, 0, Some("shown"), None)
            .unwrap()
            .1,
        json!(["shown"])
    );
}

#[test]
fn schema_and_row_validation_apply_before_filtering() {
    let good =
        json!({"id":"a.1-x_b","kind":"鉄 音","picture":1,"meta":{"x":true,"y":-3,"z":"tag"}});
    validate(&json!([good]), Some(2)).unwrap();
    assert!(validate(&json!([good]), Some(1)).is_err());
    assert!(validate(&json!([good, good]), None).is_err());
    for (name, value) in [
        ("id", json!("bad id")),
        ("kind", json!("a\u{200b}b")),
        ("kind", json!("x".repeat(65))),
        ("tags", json!(["x", "x"])),
        ("tags", json!([""])),
        ("meta", json!({"x":1.5})),
        ("meta", json!({"":true})),
        ("picture", json!(1.0)),
        ("picture", json!(-1)),
        ("sample_offset", json!(480001)),
        ("sub_frame_ppm", json!(1000000)),
        ("world_pos_mm", json!([1, 2])),
        ("uv_ppm", json!([-1, 1])),
        ("intensity_ppm", json!(null)),
        ("unknown", json!(true)),
    ] {
        let mut event = good.clone();
        event[name] = value;
        assert!(validate(&json!([event]), None).is_err(), "{name}");
    }
    let rate = FrameRate::new(24, 1).unwrap();
    assert!(resolve(&json!([]), &[row(0, 0, 2)], rate, 0, None, None).is_err());
    assert!(resolve(&json!([good]), &[row(0, 1, 1)], rate, i64::MAX, None, None).is_err());
    assert!(resolve(&json!([good, good]), &[], rate, 0, Some("missing"), None).is_err());
}
