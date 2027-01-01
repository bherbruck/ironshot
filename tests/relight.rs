#![cfg(feature = "cli")]

use exr::prelude::{FlatSamples, read_first_flat_layer_from_file};
use std::{collections::HashMap, fs, path::Path, process::Command};

fn channels(path: &Path) -> HashMap<String, Vec<f32>> {
    let file = read_first_flat_layer_from_file(path).unwrap();
    file.layer_data
        .channel_data
        .list
        .into_iter()
        .filter_map(|c| {
            let FlatSamples::F32(values) = c.sample_data else {
                return None;
            };
            Some((c.name.to_string(), values))
        })
        .collect()
}

#[test]
fn grouped_light_reconstruction_retiming_and_interactive_export() {
    assert_edit(&[]);
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires a GPU"]
fn gpu_light_and_material_layers_survive_retiming_and_relighting() {
    assert_edit(&["--gpu", "--ray-query"]);
}

fn assert_edit(backend: &[&str]) {
    let tmp = tempfile::tempdir().unwrap();
    let path = |n: &str| tmp.path().join(n);
    let invoke = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ironshot"))
            .current_dir(tmp.path())
            .args(args)
            .output()
            .unwrap()
    };
    let render = |args: &[&str]| {
        let mut cmd = vec!["--width", "72", "--height", "42"];
        if args.contains(&"--lighting-passes") {
            cmd.extend(backend);
        }
        cmd.extend(args);
        let out = invoke(&cmd);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    render(&[
        "--studio",
        "strip",
        "--trace",
        "4",
        "--shutter",
        "3",
        "--scale",
        "2",
        "--transparent",
        "--multilayer",
        "--lighting-passes",
        "--light-group",
        "Key=area:0",
        "--light-group",
        "Fill=area:1",
        "--light-group",
        "Fill=area:2",
        "-o",
        "shot.exr",
    ]);
    let planes = channels(&path("shot.exr"));
    for matte in ["Object", "Material"] {
        let weights = &planes[&format!("ViewLayer.Crypto{matte}00.g")];
        assert!(weights.iter().any(|&v| v > 0. && v < 1.));
    }
    for c in ["R", "G", "B"] {
        let combined = &planes[&format!("ViewLayer.Combined.{c}")];
        let passes = ironshot::trace::passes::LightPass::ALL
            .map(|p| &planes[&format!("ViewLayer.{}.{c}", p.name())]);
        for (i, &value) in combined.iter().enumerate() {
            let sum: f32 = passes.iter().map(|p| p[i]).sum();
            assert!(
                (sum - value).abs() < 1e-4 * (1. + value.abs()),
                "channel {c}, pixel {i}: {sum} vs {value}"
            );
        }
    }
    let channel = |n: &str| &planes[&format!("ViewLayer.Combined{n}")];
    let alpha = channel(".A");
    assert!(alpha.iter().any(|v| *v > 0. && *v < 1.));
    for key in ["_Key.R", "_Fill.R", "_Other.R"] {
        assert!(channel(key).iter().any(|v| *v > 0.), "{key}");
    }
    let out = invoke(&["relight", "shot.exr", "-o", "mixer.html"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let html = fs::read_to_string(path("mixer.html")).unwrap();
    assert!(
        html.contains("DecompressionStream")
            && !html.contains("__PLANES__")
            && !html.contains("__INFO__")
    );
    fs::write(
        path("edit.json"),
        r#"{"fps":30,"tracks":[[{"plate":"shot.exr","start":1,"end":4,
        "keys":[[0,0],[3,0]],
        "relight":{"Key":[[0,[0,0,0]],[2,[2,2,2]]],"Fill":[0.25,1,2]}}]]}"#,
    )
    .unwrap();
    render(&[
        "--project",
        "edit.json",
        "--exr-sequence",
        "--at",
        "1",
        "-o",
        "edit",
    ]);
    for f in 0..3 {
        let result = channels(&path(&format!("edit/f{:06}.exr", f + 1)));
        assert_eq!(*alpha, result["A"]);
        for (c, k) in [("R", 0.25), ("G", 1.), ("B", 2.)] {
            let [key, fill, other] =
                ["Key", "Fill", "Other"].map(|name| channel(&format!("_{name}.{c}")));
            let combined = channel(&format!(".{c}"));
            for (i, value) in result[c].iter().enumerate() {
                let sum = key[i] + fill[i] + other[i];
                assert!((sum - combined[i]).abs() < 1e-4 * (1. + sum.abs()));
                let expected = key[i] * f as f32 + fill[i] * k + other[i];
                assert!(
                    (expected - value).abs() < 1e-4 * (1. + expected.abs()),
                    "frame {f} channel {c}, {expected} vs {value}"
                );
            }
        }
    }
    for spec in [r#"{"Missing":1}"#, r#"{"Key":-1}"#, r#"{"Key":[]}"#] {
        fs::write(
            path("bad.json"),
            r#"{"tracks":[[{"plate":"shot.exr","start":0,"end":1,"relight":GAIN}]]}"#
                .replace("GAIN", spec),
        )
        .unwrap();
        assert!(
            !invoke(&["--project", "bad.json", "-o", "bad.png"])
                .status
                .success()
        );
    }
    assert!(
        !invoke(&[
            "--multilayer",
            "--trace",
            "1",
            "--lighting-passes",
            "--light-group",
            "Key=area:99",
            "-o",
            "bad.exr"
        ])
        .status
        .success()
    );
}
