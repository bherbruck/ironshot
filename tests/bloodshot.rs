#![cfg(feature = "cli")]
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
fn run(dir: &Path, args: &[&str], ok: bool) -> Output {
    let result = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        result.status.success(),
        ok,
        "{args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    result
}
fn sample(dir: &Path, name: &str, x: u32, y: u32) -> [u8; 4] {
    let img = image::open(dir.join(name)).unwrap().to_rgba8();
    assert_eq!(img.dimensions(), (32, 16));
    img.get_pixel(x, y).0
}
fn edit() -> Value {
    json!({
        "version":1,"size":[32,16],"rate":"30000/1001",
        "media":{"back":{"type":"solid","color":"#1B3555"},"front":{"type":"solid","color":"#E82127"}},
        "clips":[
            {"id":"a","src":"front","track":2,"at":2,"in":0,"duration":3,"rect":[4,4,18,8]},
            {"id":"b","src":"back","track":0,"at":0,"in":0,"duration":6}
        ],
        "markers":{"last":{"clip":"a","edge":"end","offset":-1}}
    })
}
#[test]
fn v1_solids_use_pixel_rectangles_and_half_open_marker_seeks() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path();
    fs::write(dir.join("in.json"), edit().to_string()).unwrap();
    run(dir, &["project", "validate", "in.json"], true);
    run(
        dir,
        &[
            "project", "still", "in.json", "--at", "@last", "-o", "last.png",
        ],
        true,
    );
    assert_eq!(sample(dir, "last.png", 4, 4), [232, 33, 39, 255]);
    assert_eq!(sample(dir, "last.png", 22, 4), [27, 53, 85, 255]);
    run(
        dir,
        &["--project", "in.json", "--at", "5", "-o", "out.png"],
        true,
    );
    assert_eq!(sample(dir, "out.png", 4, 4), [27, 53, 85, 255]);
    run(
        dir,
        &["project", "inspect", "in.json", "--at", "100ms"],
        true,
    );
}
#[test]
fn convert_and_relocate_negative_origins_hold_and_reverse() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path();
    fs::create_dir(dir.join("assets")).unwrap();
    let colors = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]];
    for (i, color) in colors.iter().enumerate() {
        let name = format!("assets/c{:03}.png", i as i32 - 1);
        image::RgbaImage::from_pixel(4, 4, image::Rgba(*color))
            .save(dir.join(name))
            .unwrap();
    }
    let mut doc = edit();
    doc["media"]["front"] = json!({"type":"image_sequence","pattern":"c%03d.png","count":3,"frame_origin":-1,"rate":"30000/1001"});
    let c = &mut doc["clips"][0];
    c["in"] = json!(2);
    c["speed"] = json!("-1");
    c["audio"] = json!(false);
    c["fit"] = json!("cover");
    fs::write(dir.join("assets/in.json"), doc.to_string()).unwrap();
    run(
        dir,
        &["project", "convert", "assets/in.json", "-o", "film.json"],
        true,
    );
    run(
        dir,
        &["project", "convert", "assets/in.json", "-o", "film.json"],
        false,
    );
    for i in 0..3 {
        run(
            dir,
            &[
                "project",
                "still",
                "film.json",
                "--at",
                &format!("f{}", i + 2),
                "-o",
                "frame.png",
            ],
            true,
        );
        assert_eq!(sample(dir, "frame.png", 5, 5), colors[2 - i]);
        assert_eq!(sample(dir, "frame.png", 5, 2), [27, 53, 85, 255]);
    }
    run(
        dir,
        &[
            "--project",
            "assets/in.json",
            "--set",
            "clips.0.speed=0",
            "--at",
            "4",
            "-o",
            "hold.png",
        ],
        true,
    );
    assert_eq!(sample(dir, "hold.png", 4, 4), colors[2]);
}
#[test]
fn unsupported_edits_fail_before_writing_output() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path();
    for (key, value) in [
        ("effects", json!([{"type":"unknown_effect"}])),
        ("track", json!(0)),
        ("blend", json!("unknown_blend")),
        ("id", json!("b")),
        ("fade_out", json!(4)),
        ("rect", json!([0, 1, 4, 4])),
        ("unknown", json!(true)),
    ] {
        let mut doc = edit();
        doc["clips"][0][key] = value;
        fs::write(dir.join("in.json"), doc.to_string()).unwrap();
        run(dir, &["--project", "in.json", "-o", "bad.png"], false);
        assert!(!dir.join("bad.png").exists());
    }
}
#[test]
fn plate_exposure_applies_in_linear_light() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path();
    let doc = json!({"size":[32,16],"tracks":[[{"solid":[0.25,0.125,0.0625,1],"start":0,"end":1,"plate_exposure":2,"fit":"stretch"}]]});
    fs::write(dir.join("in.json"), doc.to_string()).unwrap();
    run(dir, &["--project", "in.json", "-o", "out.png"], true);
    assert_eq!(sample(dir, "out.png", 0, 0), [255, 188, 137, 255]);
    run(
        dir,
        &[
            "--project",
            "in.json",
            "--set",
            "tracks.0.0.plate_exposure=33",
            "-o",
            "bad.png",
        ],
        false,
    );
}
#[test]
#[ignore = "requires FFmpeg and ffprobe"]
fn ntsc_streams_retain_video_cadence_and_exact_audio_boundaries() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path();
    let built = Command::new("ffmpeg")
        .current_dir(dir)
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=32x16:rate=30000/1001:duration=4",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=4",
            "-c:v",
            "ffv1",
            "-pix_fmt",
            "bgr0",
            "-c:a",
            "pcm_s16le",
            "in.mkv",
        ])
        .status()
        .unwrap();
    assert!(built.success());
    let doc = json!({"version":1,"size":[32,16],"rate":"30000/1001","media":{"av":"in.mkv"},"clips":[{"id":"shot","src":"av","track":0,"at":0,"in":1,"duration":100}]});
    fs::write(dir.join("in.json"), doc.to_string()).unwrap();
    run(dir, &["--project", "in.json", "-o", "frames"], true);
    run(
        dir,
        &[
            "project", "still", "in.json", "--at", "92", "-o", "seek.png",
        ],
        true,
    );
    assert_eq!(
        fs::read(dir.join("frames/f000092.png")).unwrap(),
        fs::read(dir.join("seek.png")).unwrap()
    );
    let probe = |file: &str, entry: &str| {
        let out = Command::new("ffprobe")
            .current_dir(dir)
            .args([
                "-v",
                "error",
                "-select_streams",
                "0",
                "-show_entries",
                entry,
                "-of",
                "csv=p=0",
                file,
            ])
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    run(
        dir,
        &[
            "project", "render", "in.json", "--at", "1", "--limit", "7", "-o", "trim.wav",
        ],
        true,
    );
    assert_eq!(probe("trim.wav", "stream=duration_ts"), "11211");
    let mut cut = doc;
    cut["clips"][0]["in"] = json!(0);
    cut["clips"][0]["speed"] = json!("5/4");
    for (frames, ok) in [(96, true), (97, false)] {
        cut["clips"][0]["duration"] = json!(frames);
        fs::write(dir.join("speed.json"), cut.to_string()).unwrap();
        run(dir, &["project", "validate", "speed.json"], ok);
    }
    run(
        dir,
        &["--project", "in.json", "--limit", "9", "-o", "test.mp4"],
        true,
    );
    assert_eq!(probe("test.mp4", "stream=r_frame_rate"), "30000/1001");
}

#[test]
#[ignore = "requires FFmpeg and ffprobe"]
fn picture_clock_indexes_original_vfr_frames() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let colors = [
        [240u8, 20, 20, 255],
        [20, 240, 20, 255],
        [20, 20, 240, 255],
        [240, 240, 20, 255],
    ];
    for (i, pixel) in colors.into_iter().enumerate() {
        image::RgbaImage::from_pixel(32, 16, image::Rgba(pixel))
            .save(dir.join(format!("{i}.png")))
            .unwrap();
    }
    assert!(
        Command::new("ffmpeg")
            .current_dir(dir)
            .args([
                "-v",
                "error",
                "-framerate",
                "10",
                "-i",
                "%d.png",
                "-vf",
                r"setpts=if(lt(N\,2)\,N\,N+5)",
                "-fps_mode",
                "passthrough",
                "-c:v",
                "ffv1",
                "-pix_fmt",
                "bgr0",
                "clip.mkv"
            ])
            .status()
            .unwrap()
            .success()
    );
    let mut doc = json!({"version":1,"size":[32,16],"rate":"24/1","media":{"movie":"clip.mkv"},
        "clips":[{"id":"cut","src":"movie","track":0,"at":0,"in":1,"duration":3,"clock":"pictures","audio":false}]});
    fs::write(dir.join("cut.json"), doc.to_string()).unwrap();
    run(
        dir,
        &["project", "render", "cut.json", "-o", "frames"],
        true,
    );
    for i in 0..3 {
        let c = sample(dir, &format!("frames/f{i:06}.png"), 4, 4);
        assert!(
            c.into_iter()
                .zip(colors[i + 1])
                .all(|(x, y)| x.abs_diff(y) <= 2),
            "{i} {c:?}"
        );
    }
    run(
        dir,
        &[
            "project", "still", "cut.json", "--at", "2", "-o", "seek.png",
        ],
        true,
    );
    assert_eq!(
        sample(dir, "seek.png", 4, 4),
        sample(dir, "frames/f000002.png", 4, 4)
    );
    doc["clips"][0]["duration"] = json!(4);
    fs::write(dir.join("cut.json"), doc.to_string()).unwrap();
    run(dir, &["project", "validate", "cut.json"], false);
}

#[test]
#[ignore = "requires FFmpeg and ffprobe"]
fn scalar_movie_time_uses_source_pts_but_picture_clock_audio_uses_project_seconds() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let colors = [
        [240u8, 20, 20, 255],
        [20, 240, 20, 255],
        [20, 20, 240, 255],
        [240, 240, 20, 255],
        [20, 240, 240, 255],
        [240, 20, 240, 255],
    ];
    for (i, pixel) in colors.into_iter().enumerate() {
        image::RgbaImage::from_pixel(32, 16, image::Rgba(pixel))
            .save(dir.join(format!("{i}.png")))
            .unwrap();
    }
    assert!(
        Command::new("ffmpeg")
            .current_dir(dir)
            .args([
                "-v",
                "error",
                "-framerate",
                "48",
                "-i",
                "%d.png",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=stereo:d=1",
                "-c:v",
                "ffv1",
                "-pix_fmt",
                "bgr0",
                "-c:a",
                "pcm_s16le",
                "movie.mkv"
            ])
            .status()
            .unwrap()
            .success()
    );

    let mut doc = json!({"version":1,"size":[32,16],"rate":"24/1","media":{"movie":"movie.mkv"},
        "clips":[{"id":"cut","src":"movie","track":0,"at":0,"in":0,"duration":4,"speed":"1/2","audio":false}]});
    for (out, first, speed, expected) in [
        ("forward", 0, "1/2", [0, 1, 2, 3]),
        ("reverse", 2, "-1/2", [4, 3, 2, 1]),
    ] {
        doc["clips"][0]["in"] = json!(first);
        doc["clips"][0]["speed"] = json!(speed);
        fs::write(dir.join("cut.json"), doc.to_string()).unwrap();
        run(dir, &["project", "render", "cut.json", "-o", out], true);
        for (frame, source) in expected.into_iter().enumerate() {
            let c = sample(dir, &format!("{out}/f{frame:06}.png"), 4, 4);
            assert!(
                c.into_iter()
                    .zip(colors[source])
                    .all(|(x, y)| x.abs_diff(y) <= 2),
                "{out} {frame} {c:?}"
            );
        }
    }

    doc["clips"][0] = json!({"id":"cut","src":"movie","track":0,"at":0,"in":1,
        "duration":3,"clock":"pictures","audio":true,"video":false,"audio_offset_samples":123});
    fs::write(dir.join("cut.json"), doc.to_string()).unwrap();
    run(
        dir,
        &["project", "convert", "cut.json", "-o", "sound.json"],
        true,
    );
    let film: Value = serde_json::from_slice(&fs::read(dir.join("sound.json")).unwrap()).unwrap();
    let sound = &film["sound"][0][0];
    assert_eq!(sound["audio_offset_samples"], 123);
    let keys = sound["keys"].as_array().unwrap();
    assert_eq!(keys.len(), 2);
    for (key, frame) in keys.iter().zip([0, 3]) {
        assert_eq!(key[0], frame);
        assert!((key[1].as_f64().unwrap() - f64::from(1 + frame) / 24.).abs() < 1e-12);
    }
}
