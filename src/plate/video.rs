//! FFmpeg streams one self-describing RGBA PAM per sampled frame. A decoder
//! stays alive while the clip plays forward and is re-created for a seek.
mod color;

use std::{
    io::{BufRead, BufReader, Read},
    path::PathBuf,
    process::{Child, ChildStdout, Command, Stdio},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use ironshot::{animation::FrameRate, shading::srgb};

use super::{Pixels, check_size, timing::PictureTimes};
use color::Color;

const FORMATS: &str = "mov,matroska,avi,gif";

pub(super) struct Decoder {
    pictures: bool,
    times: Option<PictureTimes>,
    path: PathBuf,
    fps: FrameRate,
    color: Option<Arc<Color>>,
    stream: Option<Stream>,
}

impl Decoder {
    pub fn new(path: PathBuf, fps: FrameRate, pictures: bool) -> Self {
        Self {
            pictures,
            times: None,
            path,
            fps,
            color: None,
            stream: None,
        }
    }

    pub fn release(&mut self) {
        self.stream = None;
    }

    pub(super) fn index_at(&mut self, time: std::time::Duration) -> Result<u64> {
        // Preserve native explicit resampling at a separate plate frame rate.
        if !self.pictures {
            return Ok(self.fps.frame_at(time));
        }
        let times = match &self.times {
            Some(times) => times,
            None => self.times.insert(PictureTimes::probe(&self.path)?),
        };
        Ok(times.ordinal(time))
    }

    pub(super) fn read(&mut self, index: u64) -> Result<Pixels> {
        // A faster source cadence can skip a few frames per output sample.
        // Drain these from the pipe without allocating or converting pixels.
        if self
            .stream
            .as_ref()
            .is_none_or(|s| index < s.next || index - s.next > 8)
        {
            self.release();
            self.stream = Some(self.seek(index)?);
        }
        let stream = self.stream.as_mut().unwrap();
        while stream.next < index {
            let (w, h) = stream.header()?;
            let bytes = (w * h * stream.color.bytes_per_pixel()) as u64;
            let skipped = std::io::copy(
                &mut stream.reader.by_ref().take(bytes),
                &mut std::io::sink(),
            )?;
            ensure!(skipped == bytes, "short frame in {}", self.path.display());
            stream.next += 1;
        }
        let pixels = stream.frame().with_context(|| {
            format!(
                "decoding {} at frame {index} ({} fps)",
                self.path.display(),
                self.fps
            )
        })?;
        stream.next += 1;
        Ok(pixels)
    }

    fn seek(&mut self, index: u64) -> Result<Stream> {
        // Delay probing until the first visible frame and reuse the same
        // transfer, matrix and range on every subsequent seek.
        let color = match &self.color {
            Some(color) => Arc::clone(color),
            None => {
                let profile = color::probe(&self.path)
                    .with_context(|| format!("probing video plate {}", self.path.display()))?;
                Arc::clone(self.color.insert(Arc::new(profile)))
            }
        };
        // Seek to an output boundary with preroll, then trim in integer output
        // frames. Keeping timestamps avoids drifting onto a different cadence.
        let fps = self.fps;
        let step = u64::from(fps.numerator());
        let start_index = if self.pictures {
            0
        } else if fps.denominator() == 1 {
            (index / step).saturating_sub(2) * step
        } else {
            index.saturating_sub((fps.as_f64() * 2.).ceil() as u64)
        };
        let skip = index - start_index;
        let start = fps.time(start_index).as_secs_f64();
        let mut filter = if self.pictures {
            format!("trim=start_frame={index}")
        } else {
            format!("fps=fps={fps}:start_time={start}:round=near,trim=start_frame={skip}")
        };
        let format = match color.as_ref() {
            Color::Sdr => "rgba",
            Color::Hdr(hdr) => {
                filter.push_str(&hdr.filter);
                "rgba64be"
            }
        };
        let mut cmd = Command::new("ffmpeg");
        cmd.args([
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "file,pipe",
            "-format_whitelist",
            FORMATS,
            "-copyts",
            "-start_at_zero",
        ]);
        if start > 0. {
            cmd.arg("-ss").arg(start.to_string());
        }
        let mut child = cmd
            .arg("-i")
            .arg(&self.path)
            .args([
                "-map",
                "0:v:0",
                "-an",
                "-sn",
                "-dn",
                "-vf",
                &filter,
                "-fps_mode",
                "passthrough",
                "-c:v",
                "pam",
                "-pix_fmt",
                format,
                "-f",
                "image2pipe",
                "pipe:1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .context("video plates require ffmpeg on PATH")?;
        let reader = BufReader::new(child.stdout.take().unwrap());
        Ok(Stream {
            child,
            reader,
            color,
            next: index,
        })
    }
}

struct Stream {
    child: Child,
    reader: BufReader<ChildStdout>,
    color: Arc<Color>,
    next: u64,
}

impl Stream {
    fn header(&mut self) -> Result<(usize, usize)> {
        let mut header = String::new();
        loop {
            let n = self.reader.read_line(&mut header)?;
            if n == 0 && matches!(*self.color, Color::Hdr(_)) {
                let status = self.child.wait()?;
                ensure!(
                    status.success(),
                    "FFmpeg could not decode HDR video ({status}). HDR YUV plates require the zscale filter and RGBA64 PAM support"
                );
            }
            ensure!(
                n != 0,
                "video ended or ffmpeg could not decode the requested frame"
            );
            ensure!(header.len() <= 512, "unexpected video frame header");
            if header.ends_with("ENDHDR\n") {
                break;
            }
        }
        ensure!(header.starts_with("P7\n"), "expected PAM video frame");
        let field = |key| -> Result<usize> {
            Ok(header
                .lines()
                .find_map(|line| line.strip_prefix(key))
                .context("missing PAM field")?
                .trim()
                .parse()?)
        };
        let width = field("WIDTH ")?;
        let height = field("HEIGHT ")?;
        check_size(width, height)?;
        let bits = self.color.bytes_per_pixel() * 2;
        ensure!(
            field("MAXVAL ")? == (1 << bits) - 1 && field("DEPTH ")? == 4,
            "expected {bits}-bit RGBA video from FFmpeg"
        );
        Ok((width, height))
    }

    fn frame(&mut self) -> Result<Pixels> {
        let (width, height) = self.header()?;
        let mut row = vec![0; width * self.color.bytes_per_pixel()];
        let mut data = Vec::with_capacity(width * height);
        for _ in 0..height {
            self.reader.read_exact(&mut row)?;
            match self.color.as_ref() {
                Color::Sdr => data.extend(row.as_chunks::<4>().0.iter().map(|&[r, g, b, a]| {
                    let a = f32::from(a) / 255.;
                    (srgb([r, g, b]) * a).extend(a)
                })),
                Color::Hdr(hdr) => {
                    data.extend(row.as_chunks::<8>().0.iter().map(|p| hdr.decode(p)))
                }
            }
        }
        Ok(Pixels {
            width,
            height,
            data,
        })
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
