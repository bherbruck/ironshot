//! Estimate word and mouth timings from a local speech recording.
//! Run `cargo run --release --example dialogue -- voice.wav words.txt [face.gif]`.
//! The optional GIF is silent. Tab-separated timings go to standard output.

#[path = "support/puppet.rs"]
mod puppet;

use ironshot::animation::speech;
use std::{error::Error, fs, path::Path, process::Command};

const RATE: u32 = 16_000;

fn decode(path: &Path) -> Result<Vec<f32>, Box<dyn Error>> {
    if !path.is_file() {
        return Err("expected a local recording".into());
    }
    let decoded = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "file,pipe",
            "-i",
        ])
        .arg(std::path::absolute(path)?)
        // Request an extra frame to detect takes beyond the analysis limit.
        .args(["-t", "180.01", "-map", "0:a:0", "-ac", "1", "-ar"])
        .arg(RATE.to_string())
        .args(["-f", "f32le", "pipe:1"])
        .output()
        .map_err(|e| format!("install FFmpeg on PATH to decode speech ({e})"))?;
    if !decoded.status.success() {
        return Err(String::from_utf8_lossy(&decoded.stderr).into_owned().into());
    }
    let (samples, tail) = decoded.stdout.as_chunks::<4>();
    if !tail.is_empty() {
        return Err("incomplete f32 sample from FFmpeg".into());
    }
    Ok(samples.iter().copied().map(f32::from_le_bytes).collect())
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if !(2..=3).contains(&args.len()) {
        return Err("usage: dialogue recording.wav transcript.txt [preview.gif]".into());
    }
    let transcript = fs::read_to_string(&args[1])?;
    let pcm = decode(Path::new(&args[0]))?;
    let result = speech::align(&pcm, RATE, &transcript, Default::default())?;
    eprintln!(
        "Estimated fit {:.2} over {:.3} seconds",
        result.confidence,
        result.duration.as_secs_f64()
    );
    println!("kind\tstart_s\tend_s\tconfidence\tlabel");
    for entry in &result.words {
        let word = entry.word;
        println!(
            "word\t{:.3}\t{:.3}\t{:.3}\t{}",
            word.start.as_secs_f64(),
            word.end.as_secs_f64(),
            entry.confidence,
            word.text
        );
    }
    for gap in &result.pauses {
        println!(
            "pause\t{:.3}\t{:.3}\t\tRest",
            gap.start.as_secs_f64(),
            gap.end.as_secs_f64()
        );
    }
    for cue in result.cues() {
        println!(
            "mouth\t{:.3}\t{:.3}\t\t{:?}",
            cue.start.as_secs_f64(),
            cue.end.as_secs_f64(),
            cue.viseme
        );
    }
    if let Some(path) = args.get(2) {
        if Path::new(path).try_exists()? {
            return Err("choose a new path for the preview".into());
        }
        let track = result.visemes(Default::default())?;
        puppet::render(&track, result.duration, Some(path))?;
    }
    Ok(())
}
