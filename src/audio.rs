//! Decode local user-selected audio. The video encoder reads a private
//! PCM file so picture frames can still stream over its standard input.
use super::Args;
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    path::Path,
    process::Command,
};
use tempfile::TempDir;

use super::sound::RATE;

pub(super) fn wave(args: &Args) -> Result<()> {
    ensure!(
        !args.audio.is_empty() || !args.sound.is_empty(),
        "WAV export requires --audio or project sound tracks"
    );
    if let Some(report) = &args.qa_report {
        ensure!(
            !report.try_exists()?,
            "choose a new path for the audio QA report"
        );
    }
    let dir = render(args)?;
    let file = dir.path().join("stereo.f32le");
    let status = Command::new("ffmpeg")
        .args([
            "-nostdin", "-v", "error", "-y", "-f", "f32le", "-ar", "48000", "-ac", "2", "-i",
        ])
        .arg(file)
        .args(["-c:a", "pcm_s24le", "-rf64", "auto", "-f", "wav"])
        .arg(std::path::absolute(&args.output)?)
        .status()?;
    ensure!(status.success(), "could not write WAV output");
    if let Some(report) = &args.qa_report {
        let data = decoded_report(&args.output)?;
        let mut file = File::create_new(report)
            .context("QA report needs a new path distinct from all media")?;
        serde_json::to_writer_pretty(&mut file, &data)?;
        writeln!(file)?;
    }
    Ok(())
}

/// Decode the delivered file again so encoder changes are included in QA.
pub(super) fn decoded_report(path: &Path) -> Result<serde_json::Value> {
    ensure!(path.is_file(), "expected a local file with an audio stream");
    let dir = tempfile::tempdir()?;
    let mut budget = 512 * 1024 * 1024 / 8;
    let samples = super::sound::decode(path, dir.path(), &mut budget)?;
    ensure!(!samples.is_empty(), "audio stream has no decoded samples");
    let meter = ironshot::master::measure(&samples)?;
    let frames = samples.len() as f64;
    let mut sum = [0_f64; 2];
    let mut energy = [0_f64; 2];
    let mut cross = 0.;
    let mut first_signal = None;
    let mut largest_step = 0_f32;
    let mut step_index = None;
    for (i, frame) in samples.iter().enumerate() {
        for channel in 0..2 {
            let value = f64::from(frame[channel]);
            sum[channel] += value;
            energy[channel] += value * value;
            if value.abs() >= 0.001 {
                first_signal.get_or_insert(i);
            }
            if i > 0 {
                let step = (frame[channel] - samples[i - 1][channel]).abs();
                if step > largest_step {
                    largest_step = step;
                    step_index = Some(i);
                }
            }
        }
        cross += f64::from(frame[0]) * f64::from(frame[1]);
    }
    let dc = sum.map(|s| s / frames);
    let sigma = |i: usize| (energy[i] / frames - dc[i].powi(2)).max(0.).sqrt();
    let denominator = sigma(0) * sigma(1);
    let correlation = (denominator > 1e-18)
        .then(|| ((cross / frames - dc[0] * dc[1]) / denominator).clamp(-1., 1.));
    let seam = |i: usize| (samples[0][i] - samples[samples.len() - 1][i]).abs();
    Ok(serde_json::json!({
        "sample_rate": RATE,
        "frames": samples.len(),
        "seconds": frames / f64::from(RATE),
        "integrated_lufs": meter.integrated_lufs,
        "sample_peak_dbfs": meter.sample_peak_dbfs,
        "true_peak_dbtp": meter.true_peak_dbtp,
        "clipped_samples": meter.clipped_samples,
        "rms_dbfs": energy.map(|e| 10. * (e / frames).log10()),
        "dc_offset": dc,
        "stereo_correlation": correlation,
        "first_signal_sample": first_signal,
        "largest_step": largest_step,
        "largest_step_sample": step_index,
        "loop_seam_delta": seam(0).max(seam(1)),
    }))
}

pub(super) fn prepare(args: &Args, encoder: &mut Command, prores: bool) -> Result<Option<TempDir>> {
    if args.audio.is_empty() && args.sound.is_empty() {
        encoder.arg("-an");
        return Ok(None);
    }
    let dir = render(args)?;
    encoder
        .args(["-f", "f32le", "-ar", "48000", "-ac", "2", "-i"])
        .arg(dir.path().join("stereo.f32le"))
        .args(["-map", "0:v:0", "-map", "1:a:0"]);
    if prores {
        encoder.args(["-c:a", "pcm_s24le"]);
    } else {
        encoder.args(["-c:a", "aac", "-b:a", "192k"]);
    }
    Ok(Some(dir))
}

fn render(args: &Args) -> Result<TempDir> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("stereo.f32le");
    let rate = args.rate()?;
    let boundary = |frame: u64| rate.first_sample(frame, RATE);
    let offset = boundary(u64::from(args.at));
    let end = boundary(u64::from(args.at) + u64::from(args.frames));
    let count = end - offset;
    if !args.sound.is_empty() || args.sound_mix.is_some() {
        super::sound::compose(args, dir.path(), &path, offset, count)?;
    } else {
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
        let inputs = (0..n).map(|i| format!("[{i}:a:0]")).collect::<String>();
        // Pad with silence or cut at the video end. Resample before trimming.
        let mix = format!(
            "{inputs}amix=inputs={n}:duration=longest:normalize=1,aresample={RATE},apad,atrim=start_sample={offset}:end_sample={end},asetpts=PTS-STARTPTS[mix]"
        );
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
    }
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
    Ok(dir)
}
