//! Scalar patterns and embedded image samplers for Blender material graphs.

use super::ShaderError;
use crate::texture::{Filter, Texture, TextureMap, Wrap};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use glam::{Vec2, Vec3, Vec4};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use std::{f32::consts::TAU, io::Cursor};

fn smooth(t: f32) -> f32 {
    t * t * (3. - 2. * t)
}

pub(super) fn gradient(kind: &str, vector: Vec3) -> Option<f32> {
    let x = vector.x.clamp(0., 1.);
    let factor = match kind {
        "LINEAR" => x,
        "QUADRATIC" => x * x,
        "EASING" => smooth(x),
        "DIAGONAL" => 0.5 * (vector.x + vector.y),
        "RADIAL" => crate::math::atan2(vector.y, vector.x) / TAU + 0.5,
        "SPHERICAL" | "QUADRATIC_SPHERE" => {
            // The one-part-per-million inset keeps the unit shell black.
            let radius = (0.999_999 - vector.length()).max(0.);
            if kind == "SPHERICAL" {
                radius
            } else {
                radius * radius
            }
        }
        _ => return None,
    };
    Some(factor.clamp(0., 1.))
}

/// True selects Color1. The origin is in Color2.
pub(super) fn checker(vector: Vec3, scale: f32) -> bool {
    // Match Cycles' treatment of coordinates on cell boundaries. Parity of
    // a signed floor is the same as parity of its absolute value.
    let cell = ((vector * scale + Vec3::splat(1e-6)) * 0.999_999)
        .floor()
        .as_ivec3();
    (cell.x ^ cell.y ^ cell.z) & 1 != 0
}

pub(super) fn map_range(
    value: f32,
    from: [f32; 2],
    to: [f32; 2],
    kind: &str,
    steps: f32,
    clamp: bool,
) -> Option<f32> {
    let span = from[1] - from[0];
    let t = if span == 0. {
        0.
    } else {
        (value - from[0]) / span
    };
    let factor = match kind {
        "LINEAR" => t,
        "STEPPED" if steps > 0. => (t * (steps + 1.)).floor() / steps,
        "STEPPED" => 0.,
        "SMOOTHSTEP" => smooth(t.clamp(0., 1.)),
        "SMOOTHERSTEP" => {
            let u = t.clamp(0., 1.);
            u * u * u * (10. + u * (6. * u - 15.))
        }
        _ => return None,
    };
    // A collapsed source range yields zero before the optional output clamp.
    let result = if span == 0. {
        0.
    } else {
        to[0] + factor * (to[1] - to[0])
    };
    Some(if clamp {
        result.max(to[0].min(to[1])).min(to[0].max(to[1]))
    } else {
        result
    })
}

const MAX_PIXELS: u64 = 4 * 1024 * 1024;
const MAX_BASE64: usize = 48 << 20;

#[derive(Clone, Debug)]
pub(super) struct Image {
    map: TextureMap,
    srgb: bool,
    clip: bool,
}

impl Image {
    pub(super) fn new(
        data: &str,
        space: &str,
        extension: &str,
        interpolation: &str,
    ) -> Result<Self, ShaderError> {
        let srgb = match space {
            "SRGB" => true,
            "LINEAR" => false,
            _ => {
                return Err(ShaderError::new(
                    "expected SRGB or LINEAR image color space",
                ));
            }
        };
        let wrap = match extension {
            "REPEAT" => Wrap::Repeat,
            "MIRROR" => Wrap::Mirror,
            "EXTEND" | "CLIP" => Wrap::Clamp,
            _ => return Err(ShaderError::new("unsupported image extension mode")),
        };
        let filter = match interpolation {
            "Linear" => Filter::Linear,
            "Closest" => Filter::Nearest,
            _ => {
                return Err(ShaderError::new(
                    "expected Linear or Closest image interpolation",
                ));
            }
        };
        if data.len() > MAX_BASE64 {
            return Err(ShaderError::new("base64 image exceeds 48 MiB"));
        }
        let bytes = STANDARD
            .decode(data)
            .map_err(|_| ShaderError::new("invalid base64 image"))?;
        let format = match image::guess_format(&bytes) {
            Ok(format @ (ImageFormat::Png | ImageFormat::Jpeg)) => format,
            _ => return Err(ShaderError::new("expected an embedded PNG or JPEG image")),
        };
        let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
        let mut limits = Limits::default();
        limits.max_alloc = Some(64 << 20);
        limits.max_image_width = Some(MAX_PIXELS as u32);
        limits.max_image_height = Some(MAX_PIXELS as u32);
        reader.limits(limits);
        let decoder = reader
            .into_decoder()
            .map_err(|_| ShaderError::new("invalid image header"))?;
        let (width, height) = decoder.dimensions();
        if !(1..=MAX_PIXELS).contains(&(u64::from(width) * u64::from(height))) {
            return Err(ShaderError::new("image must have 1 to 4194304 pixels"));
        }
        let mut pixels = DynamicImage::from_decoder(decoder)
            .map_err(|_| ShaderError::new("could not decode embedded image"))?
            .into_rgba8();
        // Store Blender's bottom row first. Flipping v at sample time
        // would select the wrong row on exact nearest-filter boundaries.
        image::imageops::flip_vertical_in_place(&mut pixels);
        let texture = Texture::from_rgba8(width, height, pixels.into_raw())?;
        let mut map = TextureMap::new(texture);
        map.wrap_u = wrap;
        map.wrap_v = wrap;
        map.filter = filter;
        Ok(Self {
            map,
            srgb,
            clip: extension == "CLIP",
        })
    }

    pub(super) fn pixels(&self) -> usize {
        self.map.texture.rgba().len() / 4
    }

    pub(super) fn sample(&self, vector: Vec3) -> Vec4 {
        let uv = vector.truncate();
        if !uv.is_finite() {
            return Vec4::ZERO;
        }
        let rgb = if self.srgb {
            self.map.sample_color(uv)
        } else {
            self.map.sample_data(uv)
        };
        let color = rgb.extend(self.map.sample_alpha(uv));
        if !self.clip {
            return color;
        }
        // CLIP uses transparent black border texels. Bilinear sampling
        // reduces to an extended edge sample times its in-bounds weight.
        if self.map.filter == Filter::Nearest {
            return if uv.min_element() >= 0. && uv.max_element() < 1. {
                color
            } else {
                Vec4::ZERO
            };
        }
        let edge = uv.min(Vec2::ONE - uv);
        let image = &self.map.texture;
        let size = Vec2::new(image.width() as f32, image.height() as f32);
        let coverage = (edge * size + Vec2::splat(0.5)).clamp(Vec2::ZERO, Vec2::ONE);
        color * (coverage.x * coverage.y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{vec3, vec4};
    use image::{GrayImage, RgbImage, RgbaImage};

    #[test]
    fn gradient_modes_saturate_and_respect_axes() {
        let p = vec3(0.25, 0.75, 0.);
        assert_eq!(gradient("LINEAR", -p), Some(0.));
        assert_eq!(gradient("QUADRATIC", p), Some(0.0625));
        assert_eq!(gradient("QUADRATIC", -p), Some(0.));
        assert_eq!(gradient("EASING", p), Some(0.15625));
        assert_eq!(gradient("DIAGONAL", p), Some(0.5));
        assert_eq!(gradient("RADIAL", Vec3::Y), Some(0.75));
        assert_eq!(gradient("SPHERICAL", Vec3::Z), Some(0.));
        let r = gradient("SPHERICAL", Vec3::Z * 0.5).unwrap();
        assert!((r - 0.5).abs() < 2e-6);
        assert_eq!(gradient("QUADRATIC_SPHERE", Vec3::Z * 0.5), Some(r * r));
        assert_eq!(gradient("UNKNOWN", p), None);
    }

    #[test]
    fn checker_uses_all_three_axes_and_signed_cells() {
        assert!(!checker(Vec3::ZERO, 4.));
        assert!(!checker(Vec3::X, 1.));
        assert!(checker(-0.25 * Vec3::Y, 1.));
        assert!(!checker(vec3(0.75, 0.75, 0.25), 2.));
        assert!(checker(Vec3::splat(0.75), 2.));
    }

    #[test]
    fn map_range_handles_inverted_and_collapsed_intervals() {
        let unit = [0., 1.];
        let reversed = [4., 2.];
        assert_eq!(map_range(2., unit, reversed, "LINEAR", 0., false), Some(0.));
        assert_eq!(map_range(2., unit, reversed, "LINEAR", 0., true), Some(2.));
        assert_eq!(
            map_range(1., [2., 2.], reversed, "LINEAR", 0., false),
            Some(0.)
        );
        assert_eq!(map_range(1., unit, unit, "STEPPED", 4., false), Some(1.25));
        assert_eq!(map_range(0.5, unit, unit, "STEPPED", 0., false), Some(0.));
        assert_eq!(
            map_range(3.5, reversed, unit, "SMOOTHSTEP", 0., false),
            Some(0.15625)
        );
        assert_eq!(
            map_range(0.25, unit, unit, "SMOOTHERSTEP", 0., false),
            Some(53. / 512.)
        );
        assert_eq!(map_range(1., unit, unit, "UNKNOWN", 1., true), None);
    }

    fn encode(image: impl Into<DynamicImage>, format: ImageFormat) -> String {
        let mut file = Cursor::new(Vec::new());
        image.into().write_to(&mut file, format).unwrap();
        STANDARD.encode(file.into_inner())
    }

    #[test]
    fn bottom_left_uv_origin_and_extension_modes() {
        let image = RgbaImage::from_raw(
            2,
            2,
            vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ],
        )
        .unwrap();
        let data = encode(image, ImageFormat::Png);
        let sample = |mode| Image::new(&data, "LINEAR", mode, "Closest").unwrap();
        let repeat = sample("REPEAT");
        assert_eq!(repeat.pixels(), 4);
        let blue = Vec3::Z.extend(1.);
        let left = vec3(-0.25, 0.25, 0.);
        assert_eq!(repeat.sample(Vec3::ZERO), blue);
        assert_eq!(repeat.sample(left), Vec4::ONE);
        assert_eq!(repeat.sample(vec3(0.25, 0.5, 0.)), Vec3::X.extend(1.));
        assert_eq!(
            sample("EXTEND").sample(vec3(3., 4., 0.)),
            Vec3::Y.extend(1.)
        );
        assert_eq!(sample("MIRROR").sample(left), blue);
        assert_eq!(sample("CLIP").sample(left), Vec4::ZERO);
        let clipped = Image::new(&data, "LINEAR", "CLIP", "Linear").unwrap();
        assert_eq!(clipped.sample(Vec3::ZERO), blue * 0.25);
        assert_eq!(clipped.sample(Vec3::splat(0.5)), vec4(0.5, 0.5, 0.5, 1.));
    }

    #[test]
    fn color_conversion_precedes_filtering_and_leaves_alpha_linear() {
        let pixels = RgbaImage::from_raw(2, 1, vec![128, 0, 0, 128, 0, 0, 0, 0]).unwrap();
        let data = encode(pixels, ImageFormat::Png);
        let sample = |space| {
            Image::new(&data, space, "EXTEND", "Linear")
                .unwrap()
                .sample(Vec3::splat(0.5))
        };
        let color = sample("SRGB");
        let data = sample("LINEAR");
        assert!((color.x - 0.10793).abs() < 1e-5);
        assert!((data.x - 64. / 255.).abs() < 1e-6);
        assert_eq!(color.w, data.x);
        assert_eq!(color.w, data.w);
    }

    #[test]
    fn jpeg_and_bounded_image_validation() {
        let data = encode(RgbImage::new(2, 2), ImageFormat::Jpeg);
        let load = |data: &str| Image::new(data, "LINEAR", "EXTEND", "Closest");
        assert_eq!(load(&data).unwrap().sample(Vec3::ZERO), Vec4::W);
        assert!(Image::new(&data, "LAB", "EXTEND", "Closest").is_err());
        assert!(Image::new(&data, "SRGB", "EXTEND", "Cubic").is_err());
        assert!(Image::new(&data, "SRGB", "UNKNOWN", "Linear").is_err());
        assert!(load("not base64!").is_err());
        assert!(load(&STANDARD.encode(b"not an image")).is_err());
        let oversized = encode(GrayImage::new(2049, 2048), ImageFormat::Png);
        assert!(load(&oversized).is_err());
    }
}
