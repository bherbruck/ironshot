use super::Args;
use anyhow::{Context, Result, bail, ensure};
use ironshot::Frame;
use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    path::Path,
};

pub enum Output<'a> {
    Still(&'a Path),
    Exr(&'a Path),
    Video(Video),
    Gif(Box<gif::Encoder<BufWriter<File>>>),
    Sequence(&'a Path, bool),
    Bench,
}

impl<'a> Output<'a> {
    pub fn new(args: &'a Args) -> Result<Self> {
        if args.bench {
            return Ok(Self::Bench);
        }
        let path = &args.output;
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase);
        ensure!(
            !args.hevc || ext.as_deref() == Some("mp4"),
            "--hevc requires an MP4 output"
        );
        match ext.as_deref() {
            Some("exr") => {
                ensure!(args.outline.is_none(), "outlines are display-only, use PNG");
                Ok(Self::Exr(path))
            }
            Some("mp4" | "mov") => {
                ensure!(
                    !args.transparent && !args.shadow_catcher,
                    "use PNG or EXR for transparency"
                );
                Ok(Self::Video(Video::start(
                    args,
                    ext.as_deref() == Some("mov"),
                )?))
            }
            Some("png") => Ok(Self::Still(path)),
            Some("gif") => {
                ensure!(
                    args.rate()?.as_f64() <= 50.,
                    "use a PNG sequence for rates over 50 fps"
                );
                let mut encoder = gif::Encoder::new(
                    BufWriter::new(File::create(path)?),
                    args.width as u16,
                    args.height as u16,
                    &[],
                )?;
                encoder.set_repeat(gif::Repeat::Infinite)?;
                Ok(Self::Gif(Box::new(encoder)))
            }
            None => {
                fs::create_dir_all(path)?;
                Ok(Self::Sequence(path, args.exr_sequence))
            }
            _ => bail!("use .png, .exr, .gif, .mp4, .mov, or a directory without an extension"),
        }
    }
    pub fn write(
        &mut self,
        frame: &Frame,
        index: u64,
        fps: ironshot::animation::FrameRate,
    ) -> Result<()> {
        match self {
            Self::Exr(path) => save_exr(path, frame)?,
            Self::Video(video) => video.write(frame)?,
            Self::Still(path) => save_png(path, frame)?,
            Self::Sequence(dir, exr) => {
                let tmp = tempfile::NamedTempFile::new_in(*dir)?;
                let ext = if *exr {
                    save_exr(tmp.path(), frame)?;
                    "exr"
                } else {
                    save_png(tmp.path(), frame)?;
                    "png"
                };
                tmp.persist(dir.join(format!("f{index:06}.{ext}")))?;
            }
            Self::Gif(encoder) => {
                let mut pixels = frame.rgba().to_vec();
                let mut image = gif::Frame::from_rgba_speed(
                    frame.width() as u16,
                    frame.height() as u16,
                    &mut pixels,
                    10,
                );
                let time = |i: u64| {
                    (i * 100 * u64::from(fps.denominator()) + u64::from(fps.numerator() / 2))
                        / u64::from(fps.numerator())
                };
                image.delay = (time(index + 1) - time(index)) as u16;
                encoder.write_frame(&image)?;
            }
            Self::Bench => {}
        }
        Ok(())
    }
    pub fn layers(
        &self,
        frame: &Frame,
        index: u64,
        passes: &ironshot::trace::passes::Passes,
        lights: Option<&ironshot::trace::passes::LightPasses>,
    ) -> Result<()> {
        let path = match self {
            Self::Exr(path) => path.to_path_buf(),
            Self::Sequence(dir, true) => dir.join(format!("f{index:06}.exr")),
            _ => bail!("multilayer passes require EXR output"),
        };
        let directory = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let tmp = tempfile::NamedTempFile::new_in(directory)?;
        let mut writer = ironshot::trace::passes::Multilayer::new(frame, passes)?;
        if let Some(lights) = lights {
            writer.lighting(lights)?;
        }
        writer.write(tmp.path())?;
        tmp.persist(path)?;
        Ok(())
    }
    pub fn finish(self) -> Result<()> {
        match self {
            Self::Gif(encoder) => encoder.into_inner()?.flush()?,
            Self::Video(video) => video.finish()?,
            _ => {}
        }
        Ok(())
    }
}
fn save_png(path: &Path, frame: &Frame) -> Result<()> {
    let mut file = BufWriter::new(File::create(path)?);
    let mut encoder = png::Encoder::new(&mut file, frame.width(), frame.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(frame.rgba())?;
    writer.finish()?;
    file.flush()?;
    Ok(())
}

fn save_exr(path: &Path, frame: &Frame) -> Result<()> {
    use exr::prelude::{Image, SpecificChannels, WritableImage};
    let linear = frame.linear().context("EXR requires linear output")?;
    let size = (frame.width() as usize, frame.height() as usize);
    let pixels = SpecificChannels::build()
        .with_channel("R")
        .with_channel("G")
        .with_channel("B")
        .with_channel("A")
        .with_channel("Depth.NDC")
        .with_channel("Part.ID")
        .with_channel("Face.ID")
        .with_pixel_fn(|pos| {
            let i = pos.1 * size.0 + pos.0;
            let a = f32::from(frame.rgba()[4 * i + 3]) / 255.;
            // EXR color is premultiplied. Identity channels retain all 32 bits.
            let rgb = linear[i] * a;
            (
                rgb.x,
                rgb.y,
                rgb.z,
                a,
                frame.depth()[i],
                frame.ids()[i],
                frame.faces()[i],
            )
        });
    Image::from_channels(size, pixels).write().to_file(path)?;
    Ok(())
}

/// Stream frames to FFmpeg. Optional decoded audio lives in a temporary directory.
pub struct Video {
    child: std::process::Child,
    _audio: Option<tempfile::TempDir>,
}
impl Video {
    fn start(args: &Args, prores: bool) -> Result<Self> {
        use std::process::{Command, Stdio};
        ensure!(
            args.width.is_multiple_of(2) && args.height.is_multiple_of(2),
            "video dimensions must be even"
        );
        let mut ffmpeg = Command::new("ffmpeg");
        ffmpeg
            .args([
                "-nostdin",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "rawvideo",
                "-pixel_format",
                "rgba",
                "-video_size",
            ])
            .arg(format!("{}x{}", args.width, args.height))
            .arg("-framerate")
            .arg(args.rate()?.to_string())
            .args(["-i", "pipe:0"]);
        let audio = super::audio::prepare(args, &mut ffmpeg, prores)?;
        if prores {
            ffmpeg.args([
                "-c:v",
                "prores_ks",
                "-profile:v",
                "3",
                "-pix_fmt",
                "yuv422p10le",
            ]);
        } else if args.hevc {
            ensure!(
                args.width >= 16 && args.height >= 16,
                "HEVC needs at least 16 × 16 pixels"
            );
            ffmpeg.args([
                "-c:v",
                "libx265",
                "-x265-params",
                "log-level=error",
                "-tag:v",
                "hvc1",
                "-crf",
                "19",
                "-pix_fmt",
                "yuv420p",
                "-movflags",
                "+faststart",
            ]);
        } else {
            ffmpeg.args([
                "-c:v",
                "libx264",
                "-crf",
                "17",
                "-pix_fmt",
                "yuv420p",
                "-movflags",
                "+faststart",
            ]);
        }
        let path = std::path::absolute(&args.output)?;
        Ok(Self {
            _audio: audio,
            child: ffmpeg
                .arg(path)
                .stdin(Stdio::piped())
                .spawn()
                .context("video output requires ffmpeg on PATH")?,
        })
    }
    fn write(&mut self, frame: &Frame) -> Result<()> {
        self.child
            .stdin
            .as_mut()
            .context("video input closed")?
            .write_all(frame.rgba())
            .context("writing raw frame to ffmpeg")
    }
    fn finish(mut self) -> Result<()> {
        let status = self.child.wait()?;
        ensure!(status.success(), "ffmpeg failed with {status}");
        Ok(())
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        // Reap the encoder even on an early render or I/O error.
        let _ = self.child.wait();
    }
}
