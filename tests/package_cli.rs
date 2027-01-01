#![cfg(feature = "cli")]

use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn run(root: &Path, args: &[&str], success: bool) -> Output {
    let result = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(root)
        .arg("project")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        result.status.success(),
        success,
        "{args:?} {}",
        String::from_utf8_lossy(&result.stderr)
    );
    result
}

fn still(path: &Path) {
    image::RgbaImage::from_pixel(8, 8, image::Rgba([80, 120, 180, 255]))
        .save(path)
        .unwrap();
}

fn verify(root: &Path, expected: bool) {
    run(root, &["verify-package", "bundle"], expected);
}

#[test]
fn package_resolves_v1_overrides_and_stays_renderable_after_moving() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let src = root.join("source");
    fs::create_dir(&src).unwrap();
    still(&src.join("a.png"));
    fs::copy(src.join("a.png"), src.join("b.png")).unwrap();
    let doc = json!({
        "version":1,"size":[32,16],"rate":"30000/1001",
        "media":{"frames":{"type":"image_sequence","rate":"30000/1001","files":["a.png","b.png"]}},
        "clips":[{"id":"shot","src":"frames","track":1,"at":0,"in":0,"duration":2,"fit":"cover"}],
        "markers":{"last":{"clip":"shot","edge":"end","offset":-1}}
    });
    fs::write(src.join("v1.json"), doc.to_string()).unwrap();
    let args = [
        "package",
        "source/v1.json",
        "--set",
        "size=[64,32]",
        "-o",
        "new",
    ];
    let result = run(root, &args, true);
    assert_eq!(
        serde_json::from_slice::<Value>(&result.stdout).unwrap()["assets"],
        1
    );
    run(root, &args, false);
    fs::rename(root.join("new"), root.join("bundle")).unwrap();
    fs::rename(&src, root.join("originals")).unwrap();
    verify(root, true);
    run(
        root,
        &[
            "still",
            "bundle/film.json",
            "--at",
            "@last",
            "-o",
            "check.png",
        ],
        true,
    );
    let img = image::open(root.join("check.png")).unwrap().to_rgba8();
    assert_eq!(img.dimensions(), (64, 32));
    assert_eq!(img.get_pixel(25, 15).0, [80, 120, 180, 255]);
}

#[test]
fn verify_checks_each_byte_and_the_complete_file_list() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    still(&root.join("back.png"));
    let doc = json!({"tracks":[[{"start":0,"end":1,"plate":"back.png"}]],"sound":[[{"input":"audio.wav","start":0,"end":1}]]});
    fs::write(root.join("audio.wav"), b"opaque waveform bytes").unwrap();
    fs::write(root.join("edit.json"), doc.to_string()).unwrap();
    run(root, &["package", "edit.json", "-o", "bundle"], true);
    let dir = root.join("bundle");
    let film = dir.join("film.json");
    let original = fs::read(&film).unwrap();
    let doc: Value = serde_json::from_slice(&original).unwrap();
    let wav = dir.join(doc["sound"][0][0]["input"].as_str().unwrap());
    fs::write(root.join("audio.wav"), b"changed original").unwrap();
    verify(root, true);
    fs::write(&film, b"{}").unwrap();
    verify(root, false);
    fs::write(&film, original).unwrap();
    let extra = dir.join("assets/extra.txt");
    fs::write(&extra, b"extra").unwrap();
    verify(root, false);
    fs::remove_file(extra).unwrap();
    verify(root, true);
    fs::write(&wav, b"opaque waveform byte!").unwrap();
    verify(root, false);
    fs::remove_file(&wav).unwrap();
    verify(root, false);
}

#[test]
fn package_refuses_escapes_patterns_and_sidecars() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("edit");
    fs::create_dir(&src).unwrap();
    still(&dir.path().join("outside.png"));
    fs::write(
        src.join("part.gltf"),
        json!({"asset":{"version":"2.0"},"buffers":[{"uri":"mesh.bin","byteLength":4}]})
            .to_string(),
    )
    .unwrap();
    fs::write(src.join("part.obj"), "mtllib paint.mtl\n").unwrap();
    for spec in [
        json!({"plate":"../outside.png"}),
        json!({"plate":"..\\outside.png"}),
        json!({"plate":"f####.png"}),
        json!({"input":"part.gltf"}),
        json!({"input":"part.obj"}),
    ] {
        let mut clip = json!({"start":0,"end":1});
        clip.as_object_mut()
            .unwrap()
            .extend(spec.as_object().unwrap().clone());
        fs::write(
            src.join("film.json"),
            json!({"tracks":[[clip]]}).to_string(),
        )
        .unwrap();
        run(&src, &["package", "film.json", "-o", "bundle"], false);
        assert!(!src.join("bundle").exists());
    }
}

#[cfg(unix)]
#[test]
fn rejects_symlinked_input_and_swapped_package_member() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    still(&root.join("a.png"));
    let doc = json!({"tracks":[[{"plate":"link.png","start":0,"end":2}]]});
    fs::write(root.join("film.json"), doc.to_string()).unwrap();
    let link = root.join("link.png");
    symlink("a.png", &link).unwrap();
    let args = ["package", "film.json", "-o", "bundle"];
    run(root, &args, false);
    fs::remove_file(&link).unwrap();
    fs::copy(root.join("a.png"), &link).unwrap();
    run(root, &args, true);
    let item = fs::read_dir(root.join("bundle/assets"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::remove_file(&item).unwrap();
    symlink(link, item).unwrap();
    verify(root, false);
}

#[test]
fn verification_rejects_outside_assets_even_with_a_matching_manifest() {
    use sha2::{Digest, Sha256};
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let dir = root.join("bundle");
    fs::create_dir_all(dir.join("assets")).unwrap();
    still(&root.join("outside.png"));
    let outside = fs::read(root.join("outside.png")).unwrap();
    let film = json!({"tracks":[[{"start":0,"end":2,"plate":"../outside.png"}]]}).to_string();
    let record =
        |data: &[u8]| json!({"sha256":format!("{:x}",Sha256::digest(data)),"bytes":data.len()});
    let manifest = json!({"format":"ironshot-package","version":1,"files":{
        "film.json":record(film.as_bytes()),"../outside.png":record(&outside)
    }});
    fs::write(dir.join("film.json"), film).unwrap();
    fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
    verify(root, false);
}
