#![cfg(feature = "cli")]

use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn scene() -> Value {
    json!({
        "version":1,"rate":"24","size":[32,16],
        "media":{"background":{"type":"solid","color":"#202020"}},
        "clips":[{"id":"bg","src":"background","at":0,"in":0,"duration":6,"track":0}]
    })
}

fn project(dir: &Path, doc: &Value, verb: &str, args: &[&str], success: bool) {
    fs::write(dir.join("mix.json"), doc.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(dir)
        .args(["project", verb, "mix.json"])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.success(), success, "{doc} {out:?}");
}

#[test]
fn validation_includes_signed_and_offscreen_audio_keys() {
    let temp = tempfile::tempdir().unwrap();
    let mut doc = scene();
    doc["clips"][0]["gain_db"] = json!([
        {"at":-3,"value":-40,"ease":"bezier","bezier":[0.1,0.2,0.6,1],"audio_range":{"quiet":-80,"loud":0}},
        {"at":20,"value":0}
    ]);
    project(temp.path(), &doc, "validate", &[], true);
    for invalid in [
        json!([{"at":0,"value":0},{"at":1000,"value":37}]),
        json!([{"at":1,"value":0},{"at":1,"value":0}]),
        json!([{"at":0,"value":0,"ease":"bezier"}]),
        json!([]),
        json!(null),
    ] {
        doc["clips"][0]["gain_db"] = invalid;
        project(temp.path(), &doc, "validate", &[], false);
    }
    doc["clips"][0]["gain_db"] = json!(0);
    doc["clips"][0]["audio_offset_samples"] = json!(1);
    project(temp.path(), &doc, "validate", &[], false);
}

#[test]
#[ignore = "requires ffmpeg and ffprobe on PATH"]
fn rendered_envelope_fades_and_silent_offset_are_seek_invariant() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    // A low-level DC measurement fixture, identical on both channels.
    fs::write(dir.join("level.raw"), 4096i16.to_le_bytes().repeat(48_000)).unwrap();
    assert!(
        Command::new("ffmpeg")
            .current_dir(dir)
            .args([
                "-v",
                "error",
                "-f",
                "s16le",
                "-ac",
                "2",
                "-ar",
                "48000",
                "-i",
                "level.raw",
                "level.wav"
            ])
            .status()
            .unwrap()
            .success()
    );
    let mut doc = scene();
    doc["media"]["level"] = json!("level.wav");
    doc["clips"].as_array_mut().unwrap().push(
        json!({"id":"sound","at":0,"in":0,"src":"level","track":1,
            "duration":6,"audio_offset_samples":-12,"fade_in":1,"fade_out":1,
            "gain_db":[{"at":1,"value":-20},{"at":3,"value":0,"ease":"hold"},{"at":4,"value":-6}]
        }),
    );
    let render = |scene: &Value, name: &str, at: &str, count: &str| {
        project(
            dir,
            scene,
            "render",
            &["--at", at, "--limit", count, "-o", name],
            true,
        );
        let output = Command::new("ffmpeg")
            .current_dir(dir)
            .args(["-v", "error", "-i", name, "-f", "f32le", "-"])
            .output()
            .unwrap();
        assert!(output.status.success());
        output
            .stdout
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&s| f32::from_le_bytes(s))
            .collect::<Vec<_>>()
    };
    let full = render(&doc, "all.wav", "0", "6");
    assert_eq!(full.len(), 24_000);
    assert_eq!(render(&doc, "excerpt.wav", "1", "3"), full[4000..16000]);
    let check = |i: usize, amplitude: f32| {
        assert!(
            (full[i * 2] - amplitude).abs() < 2e-5,
            "sample {i}: {}",
            full[i * 2]
        )
    };
    check(11, 0.);
    check(1000, 0.0125 * std::f32::consts::FRAC_1_SQRT_2);
    check(4000, 0.125 * 10f32.powf(-0.5));
    check(7999, 0.125);
    check(8000, 0.125 * 10f32.powf(-0.3));
    check(11999, 0.);

    // Source speed never retimes the gain envelope. Offsets require 1x.
    doc["clips"][1]["speed"] = json!("2");
    project(dir, &doc, "validate", &[], false);
    doc["clips"][1]
        .as_object_mut()
        .unwrap()
        .remove("audio_offset_samples");
    let faster = render(&doc, "faster.wav", "1", "3");
    assert_eq!(faster, full[4000..16000]);
}
