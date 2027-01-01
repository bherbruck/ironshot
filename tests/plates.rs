#![cfg(feature = "cli")]

use std::{fs, path::Path, process::Command};

fn render(dir: &Path, project: &str, output: &str, args: &[&str]) {
    let nested = dir.join("edit");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("project.json"), project).unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_ironshot"))
        .current_dir(dir)
        .args([
            "--width",
            "4",
            "--height",
            "4",
            "--project",
            "edit/project.json",
            "-o",
            output,
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
}

fn swatch(path: &Path, color: [u8; 4]) {
    image::RgbaImage::from_pixel(4, 4, image::Rgba(color))
        .save(path)
        .unwrap();
}

fn pixel(path: &Path) -> [u8; 4] {
    image::open(path).unwrap().to_rgba8().get_pixel(2, 2).0
}

#[test]
fn independent_tracks_mix_straight_alpha_in_linear_light() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    swatch(&dir.join("red.png"), [255, 0, 0, 255]);
    swatch(&dir.join("blue.png"), [0, 0, 255, 128]);
    let project = r#"{"tracks":[
        [{"plate":"../red.png","start":0,"end":2}],
        [{"plate":"../blue.png","start":1,"end":3}]
    ]}"#;
    render(dir, project, "frames", &[]);
    assert_eq!(pixel(&dir.join("frames/f000000.png")), [255, 0, 0, 255]);
    let [r, g, b, a] = pixel(&dir.join("frames/f000001.png"));
    assert!(r.abs_diff(187) <= 1 && b.abs_diff(188) <= 1);
    assert_eq!((g, a), (0, 255));
    assert_eq!(pixel(&dir.join("frames/f000002.png")), [0, 0, 255, 128]);
}

#[test]
fn seek_is_identical_across_gap_reverse_and_hold() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    for (i, value) in [48, 112, 203].into_iter().enumerate() {
        swatch(
            &dir.join(format!("shot{:04}.png", i + 7)),
            [value, 0, 0, 205],
        );
    }
    let project = r#"{"tracks":[[
        {"plate":"../shot####.png","first":7,"start":1,"end":5,
         "keys":[[0,0.5],[2,0],[4,0]]}
    ]]}"#;
    render(dir, project, "frames", &[]);
    assert_eq!(pixel(&dir.join("frames/f000000.png")), [0; 4]);
    for (i, red) in [203, 112, 48, 48].into_iter().enumerate() {
        let path = dir.join(format!("frames/f{:06}.png", i + 1));
        assert_eq!(pixel(&path), [red, 0, 0, 205]);
    }
    render(dir, project, "seek.png", &["--at", "2"]);
    assert_eq!(
        pixel(&dir.join("seek.png")),
        pixel(&dir.join("frames/f000002.png"))
    );
}

#[test]
fn exr_roundtrips_hdr_and_premultiplied_alpha() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    exr::prelude::write_rgba_file(dir.join("light.exr"), 4, 4, |_, _| {
        (2.0f32, 0.5f32, 0.125f32, 0.5f32)
    })
    .unwrap();
    render(
        dir,
        r#"{"tracks":[[{"plate":"../light.exr","start":0,"end":1}]]}"#,
        "out.exr",
        &[],
    );
    let image = exr::prelude::read_first_rgba_layer_from_file(
        dir.join("out.exr"),
        |_, _| [0f32; 4],
        |dst, _, (r, g, b, a): (f32, f32, f32, f32)| *dst = [r, g, b, a],
    )
    .unwrap();
    let [r, g, b, a] = image.layer_data.channel_data.pixels;
    assert!((a - 0.5).abs() < 0.003 && (r / a - 4.).abs() < 1e-5);
    assert!((g / a - 1.).abs() < 1e-5 && (b / a - 0.25).abs() < 1e-5);
}

#[test]
fn contain_fit_leaves_bars_clear_and_resampling_avoids_fringes() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    image::RgbaImage::from_raw(2, 1, vec![255, 0, 0, 0, 0, 255, 0, 255])
        .unwrap()
        .save(dir.join("wide.png"))
        .unwrap();
    render(
        dir,
        r#"{"tracks":[[{"plate":"../wide.png","start":0,"end":1}]]}"#,
        "out.png",
        &[],
    );
    let image = image::open(dir.join("out.png")).unwrap().to_rgba8();
    assert_eq!(image.get_pixel(2, 0).0, [0; 4]);
    assert_eq!(image.get_pixel(1, 1).0, [0, 255, 0, 64]);
}

#[test]
#[ignore = "requires ffmpeg on PATH"]
fn movie_frames_match_direct_seeks_with_preroll() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    for i in 0..20 {
        swatch(&dir.join(format!("{i:02}.png")), [10 * i, 0, 0, 160]);
    }
    let built = Command::new("ffmpeg")
        .current_dir(dir)
        .args([
            "-v",
            "error",
            "-framerate",
            "4",
            "-i",
            "%02d.png",
            "-c:v",
            "ffv1",
            "-pix_fmt",
            "bgra",
            "clip.mkv",
        ])
        .status()
        .unwrap();
    assert!(built.success());
    let project = r#"{"tracks":[[{"plate":"../clip.mkv","offset":0.25,"start":0,"end":19}]]}"#;
    render(dir, project, "frames", &["--fps", "4"]);
    render(dir, project, "seek.png", &["--fps", "4", "--at", "15"]);
    for i in 0..19 {
        assert_eq!(
            pixel(&dir.join(format!("frames/f{i:06}.png"))),
            [10 * (i + 1), 0, 0, 160]
        );
    }
    assert_eq!(pixel(&dir.join("seek.png")), [160, 0, 0, 160]);
    let half_rate = r#"{"tracks":[[{"plate":"../clip.mkv","plate_fps":4,"start":0,"end":10}]]}"#;
    render(dir, half_rate, "sampled", &["--fps", "2"]);
    for i in 0..10 {
        assert_eq!(
            pixel(&dir.join(format!("sampled/f{i:06}.png"))),
            [20 * i, 0, 0, 160]
        );
    }
}
