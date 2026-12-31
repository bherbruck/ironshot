use super::Args;
use anyhow::{Result, bail, ensure};
use bloodshot::Frame;
use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    path::Path,
};

pub enum Output<'a> {
    Still(&'a Path),
    Gif(Box<gif::Encoder<BufWriter<File>>>),
    Sequence(&'a Path),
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
        match ext.as_deref() {
            Some("png") => Ok(Self::Still(path)),
            Some("gif") => {
                ensure!(args.fps <= 50, "use a PNG sequence for rates over 50 fps");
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
                Ok(Self::Sequence(path))
            }
            _ => bail!("use a .png or .gif file, or a directory without an extension"),
        }
    }
    pub fn write(&mut self, frame: &Frame, index: u64, fps: u32) -> Result<()> {
        match self {
            Self::Still(path) => save_png(path, frame)?,
            Self::Sequence(dir) => save_png(&dir.join(format!("f{index:06}.png")), frame)?,
            Self::Gif(encoder) => {
                let mut pixels = frame.rgba().to_vec();
                let mut image = gif::Frame::from_rgba_speed(
                    frame.width() as u16,
                    frame.height() as u16,
                    &mut pixels,
                    10,
                );
                let time = |i: u64| (i * 100 + u64::from(fps / 2)) / u64::from(fps);
                image.delay = (time(index + 1) - time(index)) as u16;
                encoder.write_frame(&image)?;
            }
            Self::Bench => {}
        }
        Ok(())
    }
    pub fn finish(self) -> Result<()> {
        if let Self::Gif(encoder) = self {
            encoder.into_inner()?.flush()?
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
