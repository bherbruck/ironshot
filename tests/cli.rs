#![cfg(feature = "cli")]
use std::{
    fs::{self, File},
    path::Path,
    process::Command,
};

fn render(dir: &Path, args: &[&str]) {
    let run = Command::new(env!("CARGO_BIN_EXE_bloodshot"))
        .current_dir(dir)
        .args(["--width", "96", "--height", "54", "--frames", "6"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
}

#[test]
fn sequence_seeking_gif_timing_and_model_input() {
    let dir = std::env::temp_dir().join(format!(
        "bloodshot-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    render(&dir, &["-o", "frames"]);
    render(&dir, &["--at", "3", "-o", "seek.png"]);
    let png = fs::read(dir.join("seek.png")).unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_eq!(png, fs::read(dir.join("frames/f000003.png")).unwrap());
    assert_ne!(png, fs::read(dir.join("frames/f000000.png")).unwrap());

    render(&dir, &["-o", "loop.gif", "--shutter", "2", "--scale", "2"]);
    let mut reader = gif::DecodeOptions::new()
        .read_info(File::open(dir.join("loop.gif")).unwrap())
        .unwrap();
    assert_eq!((reader.width(), reader.height()), (96, 54));
    let mut delays = Vec::new();
    while let Some(frame) = reader.read_next_frame().unwrap() {
        delays.push(frame.delay)
    }
    drop(reader);
    assert_eq!(delays.len(), 6);
    assert_eq!(delays.iter().sum::<u16>(), 25);

    fs::write(dir.join("test.obj"), "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
    render(
        &dir,
        &[
            "test.obj",
            "--z-up",
            "--ortho",
            "--trace",
            "1",
            "-o",
            "model.png",
        ],
    );
    assert!(dir.join("model.png").is_file());
    fs::remove_dir_all(dir).unwrap();
}
