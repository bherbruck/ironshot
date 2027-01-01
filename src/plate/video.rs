//! FFmpeg streams one self-describing RGBA PAM per sampled frame. A decoder
//! stays alive while the clip plays forward and is re-created for a seek.
use std::{
    io::{BufRead, BufReader, Read},
    path::PathBuf,
    process::{Child, ChildStdout, Command, Stdio},
};

use anyhow::{Context, Result, ensure};
use ironshot::shading::srgb;

use super::{Pixels, check_size};

pub(super) struct Decoder {
    path: PathBuf,
    fps: u32,
    stream: Option<Stream>,
}

impl Decoder {
    pub fn new(path: PathBuf, fps: u32) -> Self {
        Self {
            path,
            fps,
            stream: None,
        }
    }

    pub fn release(&mut self) {
        self.stream = None;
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
            let bytes = (w * h * 4) as u64;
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

    fn seek(&self, index: u64) -> Result<Stream> {
        // Seek to whole seconds with preroll, then trim in integer output
        // frames. Keeping timestamps avoids drifting onto a different cadence.
        let fps = self.fps;
        let start = (index / u64::from(fps)).saturating_sub(2);
        let skip = index - start * u64::from(fps);
        let filter = format!("fps=fps={fps}:start_time={start}:round=near,trim=start_frame={skip}");
        let mut cmd = Command::new("ffmpeg");
        cmd.args([
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "file,pipe",
            "-format_whitelist",
            "mov,matroska,avi,gif",
            "-copyts",
            "-start_at_zero",
        ]);
        if start > 0 {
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
                "rgba",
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
            next: index,
        })
    }
}

struct Stream {
    child: Child,
    reader: BufReader<ChildStdout>,
    next: u64,
}

impl Stream {
    fn header(&mut self) -> Result<(usize, usize)> {
        let mut header = String::new();
        loop {
            let n = self.reader.read_line(&mut header)?;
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
        ensure!(
            field("MAXVAL ")? == 255 && field("DEPTH ")? == 4,
            "expected RGBA8 video"
        );
        Ok((width, height))
    }

    fn frame(&mut self) -> Result<Pixels> {
        let (width, height) = self.header()?;
        let mut row = vec![0; width * 4];
        let mut data = Vec::with_capacity(width * height);
        for _ in 0..height {
            self.reader.read_exact(&mut row)?;
            data.extend(row.as_chunks::<4>().0.iter().map(|&[r, g, b, a]| {
                let a = f32::from(a) / 255.;
                (srgb([r, g, b]) * a).extend(a)
            }));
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
