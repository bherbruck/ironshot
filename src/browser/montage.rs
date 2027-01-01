//! Stream a stack of shots through a premultiplied linear-light compositor.
//! CPU raster frames retain scene radiance until the final grade. GPU canvas
//! captures are already graded and need only the inverse display transfer.
use crate::shading::{Lighting, ToneMap, srgb};
use crate::{Camera, Frame, Rasterizer, Scene};
use glam::{Vec2, Vec3, Vec4};
use std::sync::OnceLock;

pub(super) mod linear;

struct Transfer {
    linear: [u16; 256],
    encoded: [u8; 4096],
}

fn transfer() -> &'static Transfer {
    static TABLE: OnceLock<Transfer> = OnceLock::new();
    TABLE.get_or_init(|| {
        let screen = Lighting {
            tone_map: ToneMap::Clip,
            exposure: 0.,
            ..Default::default()
        };
        Transfer {
            linear: std::array::from_fn(|i| (srgb([i as u8; 3]).x * 4095.).round() as u16),
            encoded: std::array::from_fn(|i| screen.rgba(Vec3::splat(i as f32 / 4095.))[0]),
        }
    })
}

/// The pair being dissolved is separate from completed lower tracks. We
/// never retain the pixels of every track, even for a long stack of models.
#[derive(Default)]
struct Stack {
    width: usize,
    output: Vec<Vec4>,
    held: Vec<Vec4>,
    pending: bool,
}

enum Operation {
    Over,
    Hold,
    Dissolve(f32),
    Wipe(usize),
    Black(f32),
}

impl Stack {
    fn begin(&mut self, width: u32, height: u32) -> Result<(), String> {
        let count = width.saturating_mul(height);
        if count == 0 || count > 8_388_608 {
            return Err("Choose a positive frame up to eight megapixels.".into());
        }
        self.width = width as usize;
        self.output.clear();
        self.output.resize(count as usize, Vec4::ZERO);
        self.pending = false;
        Ok(())
    }

    fn push(
        &mut self,
        operation: &str,
        amount: f32,
        opacity: f32,
        pixel: impl Fn(usize) -> Vec4,
    ) -> Result<(), String> {
        if self.output.is_empty()
            || !(0.0..=1.0).contains(&opacity)
            || !(0.0..=1.0).contains(&amount)
        {
            return Err("Invalid layer dimensions or opacity.".into());
        }
        let mode = match (operation, self.pending) {
            ("over", false) => Operation::Over,
            ("hold", false) => Operation::Hold,
            ("dissolve", true) => Operation::Dissolve(amount),
            ("wipe", true) => Operation::Wipe((amount * self.width as f32).round() as usize),
            ("black", true) => Operation::Black(amount),
            _ => return Err("Missing layer or unexpected transition.".into()),
        };
        if matches!(mode, Operation::Hold) {
            self.held.resize(self.output.len(), Vec4::ZERO);
        }
        self.pending = matches!(mode, Operation::Hold);
        for (i, back) in self.output.iter_mut().enumerate() {
            let sample = pixel(i);
            let coverage = sample.w * opacity;
            let front = sample.truncate().extend(1.) * coverage;
            let mixed = match mode {
                Operation::Over => front,
                Operation::Hold => {
                    self.held[i] = front;
                    continue;
                }
                Operation::Dissolve(t) => self.held[i].lerp(front, t),
                Operation::Wipe(edge) => {
                    if i % self.width < edge {
                        front
                    } else {
                        self.held[i]
                    }
                }
                Operation::Black(t) if t < 0.5 => self.held[i].lerp(Vec4::W, 2. * t),
                Operation::Black(t) => Vec4::W.lerp(front, 2. * t - 1.),
            };
            *back = mixed + *back * (1. - mixed.w);
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Mixer {
    stack: Stack,
    scratch: Option<Frame>,
    grade: Option<Lighting>,
    exposure: f32,
    pub(super) output: Vec<u8>,
}

impl Mixer {
    pub fn begin(&mut self, width: u32, height: u32) -> Result<(), String> {
        self.grade = None;
        self.stack.begin(width, height)
    }

    pub fn grade(&mut self, name: &str) -> Result<(), String> {
        self.grade = Some(Lighting {
            tone_map: match name {
                "agx" => ToneMap::AgX,
                "clip" => ToneMap::Clip,
                _ => return Err("Unknown plate display transform.".into()),
            },
            exposure: 0.,
            ..Default::default()
        });
        Ok(())
    }

    /// Decode the four neighboring source pixels before interpolation.
    /// Filtering unassociated sRGB would darken edges and leak hidden RGB.
    pub fn plate(
        &mut self,
        rgba: &[u8],
        width: usize,
        fit: &str,
        placement: &[f32],
        operation: &str,
    ) -> Result<(), String> {
        let (pixels, tail) = rgba.as_chunks::<4>();
        if !tail.is_empty()
            || !(1..=8192).contains(&width)
            || !pixels.len().is_multiple_of(width)
            || !(1..=8192).contains(&(pixels.len() / width))
            || pixels.len() > 33_554_432
        {
            return Err("Invalid plate dimensions.".into());
        }
        static LINEAR: OnceLock<[f32; 256]> = OnceLock::new();
        let linear = LINEAR.get_or_init(|| std::array::from_fn(|i| srgb([i as u8; 3]).x));
        self.sample_plate(
            [width, pixels.len() / width],
            fit,
            placement,
            operation,
            |index| {
                let [r, g, b, a] = pixels[index];
                Vec3::new(linear[r as usize], linear[g as usize], linear[b as usize]).extend(1.)
                    * (f32::from(a) / 255.)
            },
        )
    }

    pub fn linear_plate(
        &mut self,
        image: &linear::Image,
        fit: &str,
        placement: &[f32],
        operation: &str,
    ) -> Result<(), String> {
        self.sample_plate(
            [image.width, image.pixels.len() / image.width],
            fit,
            placement,
            operation,
            |index| Vec4::from_array(image.pixels[index]),
        )
    }

    fn sample_plate(
        &mut self,
        [width, height]: [usize; 2],
        fit: &str,
        placement: &[f32],
        operation: &str,
        decode: impl Fn(usize) -> Vec4,
    ) -> Result<(), String> {
        let (placement, rect) = match placement {
            [args @ .., x, y, w, h] if args.len() == 6 => {
                if ![*x, *y, *w, *h].into_iter().all(f32::is_finite) || *w <= 0. || *h <= 0. {
                    return Err("Invalid plate rectangle.".into());
                }
                (args, [*x, *y, *w, *h])
            }
            args => (args, [0., 0., 1., 1.]),
        };
        let [cx, cy, scale, amount, opacity, ev] = match *placement {
            [x, y, s, t, a] => [x, y, s, t, a, 0.],
            [x, y, s, t, a, ev] if (-32.0..=32.0).contains(&ev) => [x, y, s, t, a, ev],
            _ => {
                return Err(
                    "Expected center, scale, blend, opacity and exposure within ±32 EV.".into(),
                );
            }
        };
        if self.stack.output.is_empty() {
            return Err("Call begin before compositing a plate.".into());
        }
        let gain = ev.exp2();
        let w = self.stack.width;
        let h = self.stack.output.len() / w;
        let output = Vec2::new(w as f32, h as f32);
        let source = Vec2::new(width as f32, height as f32);
        let [x, y, rw, rh] = rect;
        let corner = output * Vec2::new(x, y);
        let area = output * Vec2::new(rw, rh);
        let ratio = area / source;
        let extent = scale
            * match fit {
                "contain" => source * ratio.min_element(),
                "cover" => source * ratio.max_element(),
                "stretch" => area,
                _ => return Err("Unknown plate fit.".into()),
            };
        let origin = corner + area * Vec2::new(cx, cy) - 0.5 * extent;
        if !extent.is_finite() || extent.min_element() <= 0. || !origin.is_finite() {
            return Err("Invalid plate scale or position.".into());
        }
        self.stack.push(operation, amount, opacity, |i| {
            let center = Vec2::new((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
            if center.cmplt(corner).any() || center.cmpge(corner + area).any() {
                return Vec4::ZERO;
            }
            let uv = (center - origin) / extent;
            if uv.min_element() < 0. || uv.max_element() >= 1. {
                return Vec4::ZERO;
            }
            let p = (uv * source - Vec2::splat(0.5)).clamp(Vec2::ZERO, source - Vec2::ONE);
            let [x, y] = p.as_uvec2().to_array().map(|v| v as usize);
            let f = p.fract();
            let row = |j: usize| {
                let i = j * width;
                decode(i + x).lerp(decode(i + (x + 1).min(width - 1)), f.x)
            };
            let sample = row(y).lerp(row((y + 1).min(height - 1)), f.y);
            if sample.w > 0. {
                (sample.truncate() * gain / sample.w).extend(sample.w)
            } else {
                Vec4::ZERO
            }
        })
    }
    pub fn render(
        &mut self,
        raster: &mut Rasterizer,
        scene: &Scene,
        camera: &Camera,
        transparent: bool,
    ) -> Result<(), String> {
        if self.stack.output.is_empty() {
            return Err("Call begin before rendering.".into());
        }
        let width = self.stack.width as u32;
        let height = (self.stack.output.len() / self.stack.width) as u32;
        if self
            .scratch
            .as_ref()
            .is_none_or(|f| f.width() != width || f.height() != height)
        {
            let mut scratch = Frame::new(width, height).map_err(|error| error.to_string())?;
            scratch.enable_linear();
            self.scratch = Some(scratch);
        }
        let frame = self.scratch.as_mut().expect("prepared frame");
        if transparent {
            raster.render_transparent(scene, camera, frame);
        } else {
            raster.render(scene, camera, frame);
        }
        self.exposure = scene.lighting.exposure.exp2();
        self.grade.get_or_insert_with(|| Lighting {
            tone_map: scene.lighting.tone_map,
            exposure: 0.,
            ..Default::default()
        });
        Ok(())
    }
    pub fn submit(&mut self, operation: &str, amount: f32, opacity: f32) -> Result<(), String> {
        let frame = self.scratch.as_ref().ok_or("Missing CPU render.")?;
        self.stack.push(operation, amount, opacity, |i| {
            (frame.linear[i] * self.exposure).extend(f32::from(frame.rgba[4 * i + 3]) / 255.)
        })
    }
    pub fn capture(
        &mut self,
        rgba: &[u8],
        operation: &str,
        amount: f32,
        opacity: f32,
    ) -> Result<(), String> {
        if rgba.len() != self.stack.output.len() * 4 {
            return Err("Canvas and sequence sizes disagree.".into());
        }
        let channels = &transfer().linear;
        let (pixels, _) = rgba.as_chunks::<4>();
        self.stack.push(operation, amount, opacity, |i| {
            let [r, g, b, a] = pixels[i];
            let decode = |v: u8| f32::from(channels[usize::from(v)]) / 4095.;
            Vec4::new(decode(r), decode(g), decode(b), f32::from(a) / 255.)
        })
    }
    pub fn finish(&mut self, flatten: bool) -> Result<&[u8], String> {
        if self.stack.output.is_empty() || self.stack.pending {
            return Err("Incomplete layer stack.".into());
        }
        let encoded = &transfer().encoded;
        self.output.resize(self.stack.output.len() * 4, 0);
        for (&pixel, out) in self
            .stack
            .output
            .iter()
            .zip(self.output.as_chunks_mut::<4>().0)
        {
            let alpha = pixel.w.clamp(0., 1.);
            let rgb = if alpha > 0. {
                pixel.truncate() / alpha
            } else {
                Vec3::ZERO
            };
            let mut color = if let Some(grade) = &self.grade {
                grade.rgba(rgb)
            } else {
                let [r, g, b] = rgb
                    .to_array()
                    .map(|v| encoded[((v * 4095.).round() as usize).min(4095)]);
                [r, g, b, 255]
            };
            // Match the canvas's black CSS backing in opaque movie codecs.
            if flatten {
                for channel in &mut color[..3] {
                    *channel = (f32::from(*channel) * alpha).round() as u8;
                }
            } else {
                color[3] = (alpha * 255.).round() as u8;
            }
            *out = color;
        }
        Ok(&self.output)
    }
}

/// Blend two equal, opaque RGBA renders in place for external callers.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen::prelude::wasm_bindgen)]
pub fn blend_frames(
    outgoing: &mut [u8],
    incoming: &[u8],
    width: u32,
    transition: &str,
    amount: f32,
) -> Result<(), String> {
    let stride = (width as usize)
        .checked_mul(4)
        .ok_or("Invalid frame width")?;
    if stride == 0
        || outgoing.is_empty()
        || outgoing.len() > 8_388_608 * 4
        || incoming.len() != outgoing.len()
        || !outgoing.len().is_multiple_of(stride)
        || !(0.0..=1.0).contains(&amount)
    {
        return Err("Invalid transition frames or weight".into());
    }
    if transition == "wipe" {
        let edge = (width as f32 * amount).round() as usize * 4;
        for (a, b) in outgoing
            .chunks_exact_mut(stride)
            .zip(incoming.chunks_exact(stride))
        {
            a[..edge].copy_from_slice(&b[..edge]);
        }
        return Ok(());
    }
    let (left, right) = match transition {
        "dissolve" => (1. - amount, amount),
        "black" => ((1. - 2. * amount).max(0.), (2. * amount - 1.).max(0.)),
        _ => return Err("Unknown transition".into()),
    };
    let left = (left * 4096.).round() as u32;
    let right = (right * 4096.).round() as u32;
    let table = transfer();
    let (outgoing, _) = outgoing.as_chunks_mut::<4>();
    let (incoming, _) = incoming.as_chunks::<4>();
    for (a, b) in outgoing.iter_mut().zip(incoming) {
        for i in 0..3 {
            let x = u32::from(table.linear[a[i] as usize]);
            let y = u32::from(table.linear[b[i] as usize]);
            let index = (x * left + y * right + 2048) >> 12;
            a[i] = table.encoded[index.min(4095) as usize];
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plate_rect_clips_cover_and_preserves_straight_alpha() {
        let mut mixer = Mixer::default();
        mixer.begin(4, 1).unwrap();
        let image = linear::Image {
            width: 4,
            pixels: vec![[0., 0.5, 0., 0.5]; 4],
        };
        let mut placement = [0.5, 0.5, 1., 0., 1., 0., 0.25, 0., 0.5, 1.];
        mixer
            .linear_plate(&image, "cover", &placement, "over")
            .unwrap();
        assert_eq!(
            mixer.finish(false).unwrap(),
            [0, 0, 0, 0, 0, 255, 0, 128, 0, 255, 0, 128, 0, 0, 0, 0]
        );
        placement[8] = 0.;
        assert!(
            mixer
                .linear_plate(&image, "cover", &placement, "over")
                .is_err()
        );
    }

    #[test]
    fn plates_resample_linear_premultiplied_color_and_leave_margins_clear() {
        let mut mix = Mixer::default();
        let center = [0.5, 0.5, 1., 0., 1.];
        let mut input = [255, 0, 0, 255, 0, 0, 255, 255];
        mix.begin(1, 1).unwrap();
        mix.grade("clip").unwrap();
        mix.plate(&input, 2, "stretch", &center, "over").unwrap();
        assert_eq!(mix.finish(false).unwrap(), [188, 0, 188, 255]);
        input[7] = 0;
        mix.begin(1, 3).unwrap();
        mix.plate(&input, 2, "contain", &center, "over").unwrap();
        assert_eq!(
            mix.finish(false).unwrap(),
            [0, 0, 0, 0, 255, 0, 0, 128, 0, 0, 0, 0]
        );
        mix.begin(2, 1).unwrap();
        mix.plate(&input, 2, "cover", &[0.75, 0.5, 0.5, 0., 0.5], "over")
            .unwrap();
        assert_eq!(mix.finish(false).unwrap(), [0, 0, 0, 0, 255, 0, 0, 64]);
        assert!(mix.plate(&input, 3, "cover", &center, "over").is_err());
        assert!(mix.plate(&input, 2, "unknown", &center, "over").is_err());
        assert!(mix.plate(&input, 2, "contain", &[0.; 5], "over").is_err());
        assert!(mix.grade("bad").is_err());
    }

    #[test]
    fn track_opacity_respects_coverage_and_an_empty_gap_stays_clear() {
        let mut mixer = Mixer::default();
        assert!(mixer.begin(0, 1).is_err());
        assert!(mixer.begin(4096, 4096).is_err());
        mixer.begin(1, 1).unwrap();
        assert_eq!(mixer.finish(false).unwrap(), [0; 4]);
        assert_eq!(mixer.finish(true).unwrap(), [0, 0, 0, 255]);
        mixer.capture(&[255, 0, 0, 128], "over", 0., 0.5).unwrap();
        assert_eq!(mixer.finish(false).unwrap(), [255, 0, 0, 64]);
        assert_eq!(mixer.finish(true).unwrap(), [64, 0, 0, 255]);
        mixer.capture(&[0, 0, 255, 255], "over", 0., 0.5).unwrap();
        let pixel = mixer.finish(false).unwrap();
        assert_eq!(pixel[3], 160);
        assert!(pixel[2] > 225 && pixel[0] > 120);
    }

    #[test]
    fn transition_mixes_a_pair_before_compositing_it_over_lower_layers() {
        let mut mixer = Mixer::default();
        mixer.begin(1, 1).unwrap();
        mixer.capture(&[0, 255, 0, 255], "over", 0., 1.).unwrap();
        mixer.capture(&[255, 0, 0, 255], "hold", 0., 1.).unwrap();
        assert!(mixer.finish(false).is_err());
        mixer.capture(&[0, 0, 255, 0], "dissolve", 0.5, 1.).unwrap();
        assert_eq!(mixer.finish(false).unwrap(), [188, 188, 0, 255]);
        mixer.capture(&[0, 0, 0, 0], "hold", 0., 0.).unwrap();
        mixer.capture(&[0, 0, 0, 0], "black", 0.5, 0.).unwrap();
        assert_eq!(mixer.finish(false).unwrap(), [0, 0, 0, 255]);
        assert!(mixer.capture(&[0; 4], "wipe", 0.5, 1.).is_err());
        assert!(mixer.capture(&[0; 4], "over", 0., f32::NAN).is_err());
    }

    #[test]
    fn cpu_scene_luminance_survives_until_after_layer_blending() {
        let mut mixer = Mixer::default();
        let mut raster = Rasterizer::default();
        let mut scene = Scene::default();
        scene.lighting.tone_map = ToneMap::Clip;
        scene.lighting.exposure = 0.;
        scene.lighting.background = Vec3::X * 4.;
        mixer.begin(2, 2).unwrap();
        mixer
            .render(&mut raster, &scene, &Camera::default(), false)
            .unwrap();
        mixer.submit("over", 0., 1.).unwrap();
        scene.lighting.background = Vec3::Y * 0.125;
        scene.lighting.exposure = 2.;
        mixer
            .render(&mut raster, &scene, &Camera::default(), false)
            .unwrap();
        mixer.submit("over", 0., 0.75).unwrap();
        assert_eq!(&mixer.finish(false).unwrap()[..4], &[255, 165, 0, 255]);
        mixer.begin(2, 2).unwrap();
        mixer
            .render(&mut raster, &scene, &Camera::default(), true)
            .unwrap();
        mixer.submit("over", 0., 1.).unwrap();
        assert_eq!(mixer.finish(false).unwrap(), [0; 16]);
    }

    #[test]
    fn dissolve_is_linear_light_and_dip_reaches_opaque_black() {
        let mut red = [255, 0, 0, 255];
        let blue = [0, 0, 255, 255];
        blend_frames(&mut red, &blue, 1, "dissolve", 0.5).unwrap();
        assert_eq!(red, [188, 0, 188, 255]);
        blend_frames(&mut red, &blue, 1, "black", 0.5).unwrap();
        assert_eq!(red, [0, 0, 0, 255]);
        blend_frames(&mut red, &blue, 1, "black", 1.).unwrap();
        assert_eq!(red, blue);
    }

    #[test]
    fn wipe_crosses_every_scanline_and_bad_inputs_leave_output_untouched() {
        let mut pixels = [0, 0, 0, 255].repeat(8);
        let white = [255; 32];
        blend_frames(&mut pixels, &white, 4, "wipe", 0.5).unwrap();
        for row in pixels.as_chunks::<16>().0 {
            assert_eq!(&row[..8], &[255; 8]);
            assert_eq!(&row[8..], &[0, 0, 0, 255, 0, 0, 0, 255]);
        }
        let before = pixels.clone();
        assert!(blend_frames(&mut pixels, &white, 3, "wipe", 0.5).is_err());
        assert!(blend_frames(&mut pixels, &white, 4, "wipe", f32::NAN).is_err());
        assert!(blend_frames(&mut pixels, &white, 4, "bogus", 0.5).is_err());
        assert_eq!(pixels, before);
    }

    #[test]
    fn all_srgb_values_survive_a_transition_endpoint() {
        let original: Vec<u8> = (0..=255u8).flat_map(|i| [i, i, i, 255]).collect();
        let mut image = original.clone();
        blend_frames(&mut image, &vec![0; original.len()], 256, "dissolve", 0.).unwrap();
        assert_eq!(image, original);
    }
}
