#![cfg(feature = "cli")]
use serde_json::Value;
use std::process::Command;

fn search(args: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .args(["catalog", "--json"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn qualified_symbols_and_guides_work_outside_a_checkout() {
    let data = search(&["Camera::fit", "--limit", "1"]);
    let entries = data["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["name"], "ironshot::Camera::fit");
    assert!(
        entries[0]["signature"]
            .as_str()
            .unwrap()
            .starts_with("fn fit(")
    );
    assert!(
        search(&["geometry::cuboid"])["entries"][0]["examples"]
            .as_array()
            .is_some_and(|s| !s.is_empty())
    );
    let all = search(&[]);
    let index = all["entries"].as_array().unwrap();
    assert_eq!(all["total"], index.len());
    for name in [
        "ironshot::Frame",
        "ironshot::trace::passes::Multilayer::lighting",
        "ironshot::geometry::Profile",
        "example::guiding",
        "guide::passes",
        "ironshot --lighting-passes",
        "ironshot catalog",
    ] {
        assert!(index.iter().any(|e| e["name"] == name), "missing {name}");
    }
    assert!(!index.iter().any(|e| e["name"] == "ironshot::frame::Frame"));
    assert_eq!(search(&["unmatched-query-415"])["total"], 0);
}
