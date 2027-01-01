//! Decode local user-selected audio. The video encoder reads a private
//! PCM file so picture frames can still stream over its standard input.
use super::Args;
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    process::Command,
};
use tempfile::TempDir;

const RATE: u32 = 48_000;

pub(super) fn prepare(args: &Args, encoder: &mut Command, prores: bool) -> Result<Option<TempDir>> {
    if args.audio.is_empty() {
        encoder.arg("-an");
        return Ok(None);
    }
    let dir = tempfile::tempdir()?;
    let mut decode = Command::new("ffmpeg");
    decode.args(["-nostdin", "-v", "error"]);
    for path in &args.audio {
        ensure!(
            path.is_file(),
            "audio input must be a local file: {}",
            path.display()
        );
        let source = path.canonicalize()?;
        ensure!(
            args.output.canonicalize().ok().as_ref() != Some(&source),
            "audio input and output must be different files"
        );
        decode
            .args(["-protocol_whitelist", "file,pipe", "-i"])
            .arg(std::path::absolute(path)?);
    }
    let n = args.audio.len();
    let count = (u64::from(args.frames) * u64::from(RATE)).div_ceil(u64::from(args.fps));
    let offset = u64::from(args.at) * u64::from(RATE) / u64::from(args.fps);
    let end = offset + count;
    let inputs = (0..n).map(|i| format!("[{i}:a:0]")).collect::<String>();
    // Pad with silence or cut at the video end. Resample before trimming.
    let mix = format!(
        "{inputs}amix=inputs={n}:duration=longest:normalize=1,aresample={RATE},apad,atrim=start_sample={offset}:end_sample={end},asetpts=PTS-STARTPTS[mix]"
    );
    let path = dir.path().join("stereo.f32le");
    let status = decode
        .args([
            "-filter_complex",
            &mix,
            "-map",
            "[mix]",
            "-ac",
            "2",
            "-ar",
            "48000",
            "-f",
            "f32le",
        ])
        .arg(&path)
        .status()
        .context("audio input requires ffmpeg on PATH")?;
    ensure!(
        status.success(),
        "could not decode audio with FFmpeg ({status})"
    );
    ensure!(
        fs::metadata(&path)?.len() == count * 8,
        "incorrect audio frame count"
    );
    if let Some(target) = args.lufs {
        let raw = fs::read(&path)?;
        let mut samples: Vec<_> = raw
            .as_chunks::<8>()
            .0
            .iter()
            .map(|pair| {
                let (l, r) = pair.split_at(4);
                [
                    f32::from_le_bytes(l.try_into().unwrap()),
                    f32::from_le_bytes(r.try_into().unwrap()),
                ]
            })
            .collect();
        drop(raw);
        let report = ironshot::master::normalize(&mut samples, target, -1.)?;
        eprintln!(
            "Mastered {} stereo samples at {}, {:.2} dBTP",
            samples.len(),
            report
                .after
                .integrated_lufs
                .map_or_else(|| "below gate".into(), |v| format!("{v:.2} LUFS")),
            report.after.true_peak_dbtp
        );
        let mut out = BufWriter::new(File::create(&path)?);
        for sample in samples.into_iter().flatten() {
            out.write_all(&sample.to_le_bytes())?;
        }
        out.flush()?;
    }
    encoder
        .args(["-f", "f32le", "-ar", "48000", "-ac", "2", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-map", "1:a:0"]);
    if prores {
        encoder.args(["-c:a", "pcm_s24le"]);
    } else {
        encoder.args(["-c:a", "aac", "-b:a", "192k"]);
    }
    Ok(Some(dir))
}
