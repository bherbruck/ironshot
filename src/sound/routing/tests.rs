use super::*;

fn compile(text: &str, count: usize) -> Result<Routing> {
    serde_json::from_str::<Mix>(text)?.compile(FrameRate::new(29, 1).unwrap(), count, 0)
}

#[test]
fn unknown_routes_and_feedback_are_errors_before_decode() {
    for text in [
        r#"{"routes":["missing"]}"#,
        r#"{"routes":["master","master"]}"#,
        r#"{"buses":[{"name":"a"},{"name":"a"}]}"#,
        r#"{"buses":[{"name":"a","effects":[{"type":"compressor","sidechain":"master"}]}]}"#,
        r#"{"buses":[{"name":"master","pan":2}]}"#,
        r#"{"buses":[{"name":"a","gain_db":[[2,-1],[1,-2]]}]}"#,
        r#"{"buses":[{"name":"a","effects":[{"type":"delay","time_ms":0}]}]}"#,
        r#"{"buses":[{"name":"a","effects":[{"type":"reverb","dampng":0.2}]}]}"#,
    ] {
        assert!(compile(text, 1).is_err(), "accepted {text}");
    }
}

#[test]
fn strip_keys_and_override_use_the_absolute_sample_boundary() {
    let route = compile(r#"{"routes":["a"],"buses":[{"name":"a"},{"name":"b"}]}"#, 1).unwrap();
    let mut strip: Strip = serde_json::from_str(
        r#"{
        "input":"fixture.wav", "start":1, "end":6, "bus":"b",
        "gain_keys":[[0,0],[1,-20]],"pan_keys":[[0,-1],[1,1]]
    }"#,
    )
    .unwrap();
    assert_eq!(route.destination(0, &strip).unwrap(), 1);
    let fader = strip_fader(&strip, FrameRate::new(29, 1).unwrap()).unwrap();
    assert_eq!(
        fader.apply(boundary(1, FrameRate::new(29, 1).unwrap()), [1., 1.]),
        [1., 0.]
    );
    let right = fader.apply(boundary(2, FrameRate::new(29, 1).unwrap()), [1., 1.]);
    assert_eq!(right[0], 0.);
    assert!((right[1] - 0.1).abs() < 1e-6);
    strip.bus = None;
    assert_eq!(route.destination(0, &strip).unwrap(), 0);
    strip.gain_keys.push((6, 0.));
    assert!(strip_fader(&strip, FrameRate::new(29, 1).unwrap()).is_err());
}

#[test]
fn bus_automation_processes_pre_fader_sends_at_full_sample_rate() {
    let mut routing = compile(
        r#"{
        "routes":["feed"],
        "buses":[{"name":"feed","send_only":true,"pan":1,
            "sends":[{"bus":"aux","pre_fader":true,
                "gain_db":{"curve":"hold","keys":[[0,-20],[1,0]]}}]},
            {"name":"aux","output":"master","pan":{"curve":"smooth","keys":[[0,-1],[1,1]]}}]
    }"#,
        1,
    )
    .unwrap();
    for i in 0..=boundary(1, FrameRate::new(29, 1).unwrap()) {
        routing.inputs[0] = if i == 0 || i == boundary(1, FrameRate::new(29, 1).unwrap()) {
            [1.; 2]
        } else {
            [0.; 2]
        };
        let out = routing.output().unwrap();
        if i == 0 {
            assert!((out[0] - 0.1).abs() < 1e-6);
            assert_eq!(out[1], 0.);
        } else if i == boundary(1, FrameRate::new(29, 1).unwrap()) {
            assert_eq!(out, [0., 1.]);
        } else {
            assert_eq!(out, [0.; 2]);
        }
    }
}
