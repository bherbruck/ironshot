use super::*;
use serde_json::json;

#[test]
fn conflicting_and_nonfinite_links_are_rejected() {
    for bad in [
        json!({"op":"value","value":{"node":0}}),
        json!({"op":"uv","fake":true}),
        json!({"op":"value","value":1e300}),
        json!({"op":"mapping","kind":"WRONG","vector":[1,2,3]}),
        json!({"op":"separate","value":0,"channel":4}),
    ] {
        assert!(Graph::from_json(&json!({"version":1,"size":[32,32],"nodes":[bad]})).is_err());
    }
}

#[test]
fn shared_socket_feeds_distinct_channels_in_linear_space() {
    let graph=Graph::from_json(&json!({
        "version":1,"size":[8,8],
        "nodes":[{"op":"uv"},{"op":"separate","value":{"node":0},"channel":1},
        {"op":"math","operation":"MULTIPLY","a":{"node":1},"b":0.5,"c":0,"clamp":false}],
        "outputs":{"base_color":{"node":0},"roughness":{"node":2},"emission":{"node":1},"emission_strength":4}
    })).unwrap();
    let s = graph.sample(Vec2::new(0.25, 0.75)).unwrap();
    assert_eq!(s.base_color, Vec3::new(0.25, 0.75, 0.));
    assert_eq!(s.roughness, 0.375);
    assert_eq!(s.emission, Vec3::splat(3.));
    assert!(graph.sample(Vec2::NAN).is_err());
}
