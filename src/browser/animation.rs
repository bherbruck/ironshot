//! Offline animation export. Keep only the current frame and compressed
//! output. Dropping the encoder aborts the job without publishing a file.
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub struct GifEncoder {
    writer: gif::Encoder<Vec<u8>>,
    width: u16,
    height: u16,
    fps: u32,
    frames: u32,
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
impl GifEncoder {
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen(constructor))]
    pub fn new(width: u32, height: u32, fps: u32) -> Result<Self, String> {
        if !(1..=1280).contains(&width) || !(1..=1280).contains(&height) {
            return Err("GIF dimensions must be between 1 and 1280 pixels".into());
        }
        if !(1..=50).contains(&fps) {
            return Err("GIF rate must be between 1 and 50 fps".into());
        }
        let (width, height) = (width as u16, height as u16);
        let mut writer =
            gif::Encoder::new(Vec::new(), width, height, &[]).map_err(|e| e.to_string())?;
        writer
            .set_repeat(gif::Repeat::Infinite)
            .map_err(|e| e.to_string())?;
        Ok(Self {
            writer,
            width,
            height,
            fps,
            frames: 0,
        })
    }

    pub fn push(&mut self, mut rgba: Vec<u8>) -> Result<(), String> {
        if rgba.len() != usize::from(self.width) * usize::from(self.height) * 4 {
            return Err("Expected a full RGBA frame at the requested dimensions".into());
        }
        // Quantization owns the incoming Wasm buffer and can update it in place.
        let mut frame = gif::Frame::from_rgba_speed(self.width, self.height, &mut rgba, 12);
        // GIF durations are integral centiseconds. Round absolute boundaries
        // to avoid cumulative timing drift at 12, 24 and 48 fps.
        let time = |index: u64| (index * 100 + u64::from(self.fps / 2)) / u64::from(self.fps);
        let index = u64::from(self.frames);
        frame.delay = (time(index + 1) - time(index)) as u16;
        self.writer.write_frame(&frame).map_err(|e| e.to_string())?;
        if self.writer.get_ref().len() > 128 * 1024 * 1024 {
            return Err("GIF exceeded 128 MiB. Choose a smaller size or fewer frames.".into());
        }
        self.frames += 1;
        Ok(())
    }

    pub fn finish(self) -> Result<Vec<u8>, String> {
        if self.frames == 0 {
            return Err("Cannot finish an empty animation".into());
        }
        self.writer.into_inner().map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_frames_loop_and_timing_round_trip() {
        for fps in [3, 6, 12, 24, 48] {
            let mut gif = GifEncoder::new(3, 2, fps).unwrap();
            for i in 0..96u8 {
                gif.push([i, 110, 241, 255].repeat(6)).unwrap();
            }
            let bytes = gif.finish().unwrap();
            let mut options = gif::DecodeOptions::new();
            options.set_color_output(gif::ColorOutput::RGBA);
            let mut reader = options.read_info(bytes.as_slice()).unwrap();
            assert_eq!(reader.repeat(), gif::Repeat::Infinite);
            let mut delay = 0;
            for i in 0..96u8 {
                let frame = reader.read_next_frame().unwrap().unwrap();
                assert_eq!(frame.buffer.as_ref(), [i, 110, 241, 255].repeat(6));
                delay += u32::from(frame.delay);
            }
            assert!(reader.read_next_frame().unwrap().is_none());
            assert_eq!(delay, 9600 / fps);
        }
    }

    #[test]
    fn rejects_invalid_dimensions_or_incomplete_frames() {
        assert!(GifEncoder::new(0, 64, 24).is_err());
        assert!(GifEncoder::new(640, 480, 100).is_err());
        let mut encoder = GifEncoder::new(2, 2, 24).unwrap();
        assert!(encoder.push(vec![0; 15]).is_err());
        assert!(encoder.finish().is_err());
    }
}
