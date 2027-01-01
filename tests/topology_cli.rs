#![cfg(feature = "cli")]

use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Output},
};

// Two visible parts share one position buffer. The first is a tetrahedron
// mirrored and stretched in X. The second is a single sheet well outside it.
fn topology(args: &[&str]) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let mut bytes = Vec::new();
    for c in [0_f32, 0., 0., 1., 0., 0., 0., 1., 0., 0., 0., 1.] {
        bytes.extend(c.to_le_bytes());
    }
    for i in [0_u16, 2, 1, 0, 1, 3, 0, 3, 2, 1, 2, 3] {
        bytes.extend(i.to_le_bytes());
    }
    fs::write(dir.path().join("shape.bin"), bytes).unwrap();
    let path = dir.path().join("assembly.gltf");
    let model = json!({
        "asset":{"version":"2.0"},
        "scene":0,
        "scenes":[{"nodes":[0,1]}],
        "nodes":[{"mesh":0,"scale":[-2,1,1]},{"mesh":1,"translation":[4,0,0]}],
        "buffers":[{"uri":"shape.bin","byteLength":72}],
        "bufferViews":[{"buffer":0,"byteLength":48},{"buffer":0,"byteOffset":48,"byteLength":24}],
        "accessors":[
            {"bufferView":0,"componentType":5126,"count":4,"type":"VEC3","min":[0,0,0],"max":[1,1,1]},
            {"bufferView":1,"componentType":5123,"count":12,"type":"SCALAR"},
            {"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}
        ],
        "meshes":[
            {"primitives":[{"attributes":{"POSITION":0},"indices":1}]},
            {"primitives":[{"attributes":{"POSITION":0},"indices":2}]}
        ]
    });
    fs::write(&path, model.to_string()).unwrap();
    Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .arg("topology")
        .arg(path)
        .args(args)
        .output()
        .unwrap()
}

fn report(args: &[&str], success: bool) -> Value {
    let out = topology(args);
    assert_eq!(out.status.success(), success, "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {out:?}"))
}

#[test]
fn reflected_instance_reports_outward_world_volume() {
    let v = report(&["--part", "1", "--require-printable"], true);
    assert_eq!(v["part"], 1);
    assert_eq!(v["printable"], true);
    assert_eq!(v["report"]["inverted_shells"], 0);
    assert!((v["report"]["signed_volume"].as_f64().unwrap() - 1. / 3.).abs() < 1e-12);
}

#[test]
fn selection_distinguishes_a_sheet_from_an_absent_part() {
    let v = report(&["--part", "2"], true);
    assert_eq!(v["part"], 2);
    assert_eq!(v["manifold"], true);
    assert_eq!(v["watertight"], false);
    assert_eq!(v["printable"], false);
    assert_eq!(v["report"]["boundary_edges"], 3);
    let missing = topology(&["--part", "99"]);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("selection"));
}

#[test]
fn assembly_printability_gate_still_emits_the_report_on_failure() {
    let v = report(&["--require-printable"], false);
    assert!(v["part"].is_null());
    assert_eq!(v["printable"], false);
    assert_eq!(v["report"]["triangles"], 5);
    assert_eq!(v["report"]["shells"].as_array().unwrap().len(), 2);
}

#[test]
fn minimum_wall_reports_and_gates_the_mirrored_part() {
    let pass = report(
        &["--part", "1", "--min-wall", "0.15", "--require-printable"],
        true,
    );
    assert_eq!(pass["printable"], true);
    assert_eq!(pass["walls"]["samples"], 16);
    let minimum = pass["walls"]["minimum"]["thickness"].as_f64().unwrap();
    assert!((minimum - 1. / 6.).abs() < 1e-12);
    let fail = report(
        &["--part", "1", "--min-wall", "0.2", "--require-printable"],
        false,
    );
    assert_eq!(fail["watertight"], true);
    assert_eq!(fail["printable"], false);
    assert!(fail["walls"]["thin_samples"].as_u64().unwrap() > 0);
    let dense = report(
        &["--part", "1", "--min-wall", "0.15", "--wall-spacing", "1"],
        true,
    );
    assert_eq!(dense["printable"], false);
    assert_eq!(dense["walls"]["samples"], 31);
}

#[test]
fn wall_sampling_requires_a_valid_threshold_and_printable_topology() {
    let skipped = report(&["--part", "2", "--min-wall", "0.1"], true);
    assert_eq!(skipped["printable"], false);
    assert_eq!(skipped.get("walls"), Some(&Value::Null));
    assert_eq!(skipped["report"]["boundary_edges"], 3);
    assert!(!topology(&["--min-wall", "0"]).status.success());
    assert!(!topology(&["--wall-spacing", "1"]).status.success());
}
