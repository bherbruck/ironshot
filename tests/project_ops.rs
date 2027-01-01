#![cfg(feature = "cli")]

use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn run(dir: &Path, path: &str, ops: &str, args: &[&str], ok: bool) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(dir)
        .args(["project", "apply", path, "--ops", ops])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        out.status.success(),
        ok,
        "ops {ops} {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    if ok {
        serde_json::from_slice(&out.stdout).unwrap()
    } else {
        assert!(!String::from_utf8_lossy(&out.stderr).contains("panicked"));
        Value::Null
    }
}

fn write(dir: &Path, file: &str, value: &Value) {
    fs::write(dir.join(file), serde_json::to_vec(value).unwrap()).unwrap();
}

fn bin() -> Value {
    json!({"version":1,"size":[32,16],"rate":"24","media":{},"clips":[]})
}
fn single() -> Value {
    let mut project = bin();
    project["media"] = json!({"red":{"type":"solid","color":"#ee2200"}});
    project["clips"] = json!([{"id":"a","src":"red","track":0,"at":0,"duration":20,"in":2}]);
    project
}

#[test]
fn guarded_apply_round_trip_from_an_empty_bin() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let rev = "f58f65e5f63b86e2c2382f4d2047fa906c681d3f47908798a3e8f8d1700c44a4";
    write(dir, "in.json", &bin());
    write(
        dir,
        "ops.json",
        &json!([
            {"op":"generate","id":"red","source":{"type":"solid","color":"#ee2200"}},
            {"op":"add","clip":single()["clips"][0]},
            {"op":"split","id":"a","new_id":"b","at":8},
            {"op":"marker","name":"cut","at":8},
            {"op":"shutter","degrees":90,"samples":3}
        ]),
    );
    let reply = run(
        dir,
        "in.json",
        "ops.json",
        &["--base", rev, "--with-undo", "--out", "edit.json"],
        true,
    );
    assert_eq!(reply["base"], rev);
    assert_eq!(reply["changes"]["added"], json!(["a", "b"]));
    assert_eq!(reply["changes"]["dirty"], json!([[0, 20]]));
    assert_eq!(reply["project"]["clips"][1]["in"], 10);
    assert_eq!(reply["undo"][0]["revision"], reply["revision"]);
    write(dir, "receipt.json", &reply);
    let restored = run(
        dir,
        "edit.json",
        "receipt.json",
        &["-o", "restore.json"],
        true,
    );
    assert_eq!(restored["revision"], rev);
    assert_eq!(restored["project"], bin());
    run(dir, "edit.json", "[]", &["--dry-run", "--base", rev], false);
    run(dir, "restore.json", "receipt.json", &["--dry-run"], false);
}

#[test]
fn linked_composition_split_preserves_source_clock_fades_keys_and_bindings() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut child = single();
    child["clips"][0]["duration"] = json!(48);
    child["rate"] = json!("48");
    write(dir, "child.json", &child);
    let mut doc = single();
    doc["media"]["red"] = json!({"type":"comp","path":"child.json"});
    doc["clips"][0]["speed"] = json!("1/2");
    doc["clips"][0]["audio"] = json!(false);
    doc["clips"][0]["fade_in"] = json!(2);
    doc["clips"][0]["fade_out"] = json!(3);
    doc["clips"][0]["transform"] =
        json!({"tx":[{"at":0,"value":0,"ease":"smooth"},{"at":20,"value":8}]});
    doc["markers"] = json!({"last":{"clip":"a","edge":"end","offset":-1},"first":{"clip":"a"}});
    write(dir, "in.json", &doc);
    let ops = json!([
        {"op":"split","id":"a","new_id":"b","at":8},
        {"op":"slip","id":"b","delta":1},
        {"op":"set","id":"b","fields":{"at":12,"track":2,"opacity":0.625}},
        {"op":"marker","name":"first","at":10}
    ]);
    let preview = run(
        dir,
        "in.json",
        &ops.to_string(),
        &["--dry-run", "--out", "sub/edit.json"],
        true,
    );
    assert!(!dir.join("sub").exists());
    let out = run(
        dir,
        "in.json",
        &ops.to_string(),
        &["--with-undo", "-o", "sub/edit.json"],
        true,
    );
    assert_eq!(preview["revision"], out["revision"]);
    let p = &out["project"];
    assert_eq!(
        p["media"]["red"],
        json!({"type":"comp","path":"../child.json"})
    );
    assert_eq!(p["clips"][1]["in"], 7);
    assert_eq!(p["clips"][1]["transform"]["tx"][0]["at"], -8);
    assert!(p["clips"][1].get("fade_in").is_none());
    assert!(p["clips"][0].get("fade_out").is_none());
    assert_eq!(p["clips"][0]["curve_handles"], json!([0, 12]));
    assert_eq!(p["clips"][1]["curve_handles"], json!([8, 0]));
    assert_eq!(p["markers"]["last"]["clip"], "b");
    assert_eq!(out["markers"]["last"], 23);
    let restored = run(
        dir,
        "sub/edit.json",
        &out["undo"].to_string(),
        &["--dry-run"],
        true,
    );
    doc["media"]["red"]["path"] = json!("../child.json");
    assert_eq!(restored["project"], doc);
}

#[test]
fn reverse_and_freeze_rejoin_keep_exact_source_frames() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut doc = single();
    write(dir, "child.json", &doc);
    doc["media"]["red"] = json!({"type":"comp","path":"child.json"});
    doc["clips"][0]["speed"] = json!("-1");
    doc["clips"][0]["in"] = json!(19);
    doc["clips"][0]["audio"] = json!(false);
    write(dir, "in.json", &doc);
    let batch = json!([
        {"op":"split","id":"a","new_id":"resume","at":10},
        {"op":"set","id":"a","fields":{"speed":"0","in":10}},
        {"op":"slip","id":"a","delta":2,"rejoin":"resume"},
        {"op":"trim","id":"resume","start":12}
    ]);
    let out = run(dir, "in.json", &batch.to_string(), &["--dry-run"], true);
    let clips = &out["project"]["clips"];
    assert_eq!(clips[0]["in"], 12);
    assert_eq!(clips[1]["at"], 12);
    assert_eq!(clips[1]["in"], 9);
    assert_eq!(clips[1]["duration"], 8);
}

#[test]
fn splice_roll_slide_ripple_and_restore_authored_order() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut doc = single();
    doc["clips"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"tail","src":"red","track":0,"at":25,"duration":10,"in":0}));
    write(dir, "in.json", &doc);
    let ops = json!([
        {"op":"duplicate","id":"a","new_id":"overlay","track":1,"at":3},
        {"op":"insert","clip":{"id":"b","src":"red","track":0,"at":10,"duration":5,"in":0},"right_id":"c"},
        {"op":"slide","id":"b","delta":2},
        {"op":"roll","left":"a","right":"b","delta":1},
        {"op":"trim","id":"c","start":19,"end":24,"ripple":true},
        {"op":"remove","id":"a","ripple":true},
        {"op":"lift","track":0,"start":4,"end":6,"ripple":true},
        {"op":"set","id":"tail","fields":{"opacity":0.5}}
    ]);
    let out = run(
        dir,
        "in.json",
        &ops.to_string(),
        &["--with-undo", "-o", "edit.json"],
        true,
    );
    let clips = out["project"]["clips"].as_array().unwrap();
    let spans: Vec<_> = clips
        .iter()
        .map(|c| json!([c["id"], c["at"], c["in"], c["duration"]]))
        .collect();
    assert_eq!(
        json!(spans),
        json!([
            ["b", 0, 1, 4],
            ["c", 4, 18, 3],
            ["tail", 12, 0, 10],
            ["overlay", 3, 2, 20]
        ])
    );
    let restored = run(
        dir,
        "edit.json",
        &out["undo"].to_string(),
        &["--dry-run"],
        true,
    );
    assert_eq!(restored["project"], doc);
}

#[test]
fn invalid_batches_and_existing_destinations_are_never_published() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut doc = single();
    doc["clips"][0]["speed"] = json!("1/2");
    doc["clips"][0]["fade_in"] = json!(4);
    write(dir, "in.json", &doc);
    for op in [
        json!({"op":"split","id":"a","at":7,"new_id":"b"}),
        json!({"op":"split","id":"a","at":2,"new_id":"b"}),
        json!({"op":"trim","id":"a","start":12,"end":10}),
        json!({"op":"slip","id":"a","delta":-3}),
        json!({"op":"set","id":"a","fields":{"id":"new"}}),
        json!({"op":"duplicate","id":"a","at":4,"track":0,"new_id":"b"}),
        json!({"op":"marker","name":"bad","clip":"x","at":3}),
        json!({"op":"remove","id":"a","bogus":true}),
        json!({"op":"delta","clip_order":{"a":0}}),
        json!({"op":"unknown"}),
    ] {
        let batch = json!([{"op":"marker","name":"m","at":1},op]);
        run(
            dir,
            "in.json",
            &batch.to_string(),
            &["--out", "invalid.json"],
            false,
        );
        assert!(!dir.join("invalid.json").exists());
    }
    run(dir, "in.json", "[]", &["-o", "in.json"], false);
    let dry = run(
        dir,
        "in.json",
        "[]",
        &["--dry-run", "--compact", "-o", "preview.json"],
        true,
    );
    assert_eq!(dry["base"], dry["revision"]);
    assert!(dry.get("project").is_none());
    assert!(!dir.join("preview.json").exists());
    assert_eq!(
        fs::read(dir.join("in.json")).unwrap(),
        serde_json::to_vec(&doc).unwrap()
    );
}
