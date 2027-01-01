//! Decode a single linear pass. Keep its premultiplied float pixels in Wasm
//! across frames, avoiding the clamping and transfer function of Canvas2D.
use exr::prelude::{MetaData, read, traits::*};
use image::{ImageDecoder, codecs::hdr::HdrDecoder};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Cursor,
};

pub(crate) struct Image {
    pub width: usize,
    pub pixels: Vec<[f32; 4]>,
}

enum Pass {
    Radiance,
    Scalar,
    Group([String; 4]),
}

struct Layout {
    width: usize,
    height: usize,
    passes: BTreeMap<String, Pass>,
}

fn check_size(w: usize, h: usize) -> Result<(), String> {
    if w == 0 || h == 0 || w > 8192 || h > 8192 || w * h > 8_388_608 {
        return Err(
            "Linear plates must fit 8,192 pixels per side and 8,388,608 pixels total.".into(),
        );
    }
    Ok(())
}

impl Layout {
    fn open(kind: &str, bytes: &[u8]) -> Result<Self, String> {
        if bytes.is_empty() || bytes.len() > 64 << 20 {
            return Err("Use a nonempty HDR or EXR file up to 64 MiB.".into());
        }
        if kind == "hdr" {
            let (w, h) = HdrDecoder::new(bytes)
                .map_err(|e| format!("Invalid Radiance HDR. {e}"))?
                .dimensions();
            check_size(w as usize, h as usize)?;
            return Ok(Self {
                width: w as usize,
                height: h as usize,
                passes: BTreeMap::from([(String::new(), Pass::Radiance)]),
            });
        }
        if kind != "exr" {
            return Err("Expected HDR or EXR.".into());
        }
        let headers = MetaData::read_from_buffered(bytes, false)
            .map_err(|e| format!("Invalid EXR. {e}"))?
            .headers;
        let size = headers
            .first()
            .ok_or("EXR has no image layers.")?
            .layer_size;
        check_size(size.width(), size.height())?;
        if headers.len() > 32 || headers.iter().any(|h| h.layer_size != size || h.deep) {
            return Err("Use a flat EXR with up to 32 equally sized parts.".into());
        }
        let mut passes = BTreeMap::new();
        let mut combined = BTreeSet::new();
        for header in headers {
            let list = &header.channels;
            let block = header.max_block_pixel_size();
            let block_bytes = block
                .width()
                .saturating_mul(block.height())
                .saturating_mul(list.bytes_per_pixel);
            if list.list.len() > 512
                || block_bytes == 0
                || block_bytes > 128 << 20
                || list.bytes_per_pixel.saturating_mul(size.area()) > 2_147_483_648
                || header.chunk_count > 1_048_576
            {
                return Err("EXR has too many channels or chunks. Export fewer passes.".into());
            }
            let names = list
                .list
                .iter()
                .map(|ch| ch.name.to_string())
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 255
                        && s.bytes().all(|c| c.is_ascii_graphic() || c == b' ')
                })
                .collect::<BTreeSet<_>>();
            for name in &names {
                // The native reader resolves exact channel names first.
                passes.insert(name.clone(), Pass::Scalar);
                let (base, suffix) = name.rsplit_once('.').unwrap_or(("", name.as_str()));
                if suffix != "R" && (suffix != "X" || base.is_empty()) {
                    continue;
                }
                let group = if suffix == "R" {
                    ["R", "G", "B", "A"]
                } else {
                    ["X", "Y", "Z", "A"]
                };
                let channels = group.map(|key| {
                    if base.is_empty() {
                        key.to_owned()
                    } else {
                        format!("{base}.{key}")
                    }
                });
                if !channels[..3].iter().all(|ch| names.contains(ch)) {
                    continue;
                }
                if base.ends_with("Combined") && suffix == "R" {
                    combined.insert(base.to_owned());
                }
                passes
                    .entry(base.to_owned())
                    .or_insert(Pass::Group(channels));
            }
        }
        // Native film JSON without exr_pass resolves root RGB or the
        // lexicographically first Combined.R group from a multilayer file.
        if !passes.contains_key("")
            && let Some(base) = combined.first()
            && let Some(Pass::Group(channels)) = passes.get(base)
        {
            passes.insert(String::new(), Pass::Group(channels.clone()));
        }
        if passes.is_empty() || passes.len() > 1024 {
            return Err("Use an EXR with 1 to 1,024 selectable ASCII passes and channels.".into());
        }
        Ok(Self {
            width: size.width(),
            height: size.height(),
            passes,
        })
    }
}

impl Image {
    /// A child frame stores straight scene RGB and coverage separately.
    /// Associate once before any filtering or placement in the parent.
    pub(crate) fn from_frame(frame: crate::Frame) -> Result<Self, String> {
        let width = frame.width;
        let count = width * frame.height;
        if frame.linear.len() != count {
            return Err("Missing linear child picture.".into());
        }
        // A 4K child has almost 100 MiB of depth and picking buffers.
        // Release those before allocating its packed floating-point plate.
        drop((frame.depth, frame.ids, frame.faces));
        let pixels = frame
            .linear
            .into_iter()
            .zip(frame.rgba.as_chunks::<4>().0)
            .map(|(rgb, rgba)| {
                let alpha = f32::from(rgba[3]) / 255.;
                (rgb * alpha).extend(alpha).to_array()
            })
            .collect();
        Ok(Self { width, pixels })
    }

    pub fn inspect(kind: &str, bytes: &[u8]) -> Result<String, String> {
        let layout = Layout::open(kind, bytes)?;
        let (channels, groups): (Vec<_>, Vec<_>) = layout
            .passes
            .keys()
            .partition(|key| matches!(layout.passes[*key], Pass::Scalar));
        Ok(serde_json::json!({
            "width": layout.width,
            "height": layout.height,
            "groups": groups,
            "channels": channels,
        })
        .to_string())
    }

    pub fn decode(kind: &str, bytes: &[u8], pass: &str) -> Result<Self, String> {
        let Layout {
            width,
            height,
            passes,
        } = Layout::open(kind, bytes)?;
        let load = read()
            .no_deep_data()
            .largest_resolution_level()
            .specific_channels();
        let allocate = || vec![[0.; 4]; width * height];
        let source = Cursor::new(bytes);
        let pixels = match passes
            .get(pass)
            .ok_or_else(|| format!("Missing EXR pass “{pass}”."))?
        {
            Pass::Radiance => {
                let mut pixels = allocate();
                let flat = bytemuck::cast_slice_mut::<_, f32>(&mut pixels);
                // Expand packed RGB in reverse to avoid another full-frame allocation.
                HdrDecoder::new(bytes)
                    .map_err(|e| e.to_string())?
                    .read_image(bytemuck::cast_slice_mut(&mut flat[..width * height * 3]))
                    .map_err(|e| format!("Cannot decode Radiance HDR. {e}"))?;
                for i in (0..width * height).rev() {
                    flat.copy_within(i * 3..i * 3 + 3, i * 4);
                    flat[i * 4 + 3] = 1.;
                }
                pixels
            }
            Pass::Scalar => {
                load.required(pass)
                    .collect_pixels(
                        |_, _| allocate(),
                        move |pixels, p, (v,): (f32,)| {
                            pixels[p.y() * width + p.x()] = [v, v, v, 1.]
                        },
                    )
                    .first_valid_layer()
                    .all_attributes()
                    .non_parallel()
                    .from_buffered(source)
                    .map_err(|e| format!("Cannot read EXR channel “{pass}”. {e}"))?
                    .layer_data
                    .channel_data
                    .pixels
            }
            Pass::Group([r, g, b, a]) => {
                load.required(r.as_str())
                    .required(g.as_str())
                    .required(b.as_str())
                    .optional(a.as_str(), 1.)
                    .collect_pixels(
                        |_, _| allocate(),
                        move |pixels, p, (r, g, b, a): (f32, f32, f32, f32)| {
                            pixels[p.y() * width + p.x()] =
                                if a == 0. { [0.; 4] } else { [r, g, b, a] };
                        },
                    )
                    .first_valid_layer()
                    .all_attributes()
                    .non_parallel()
                    .from_buffered(source)
                    .map_err(|e| format!("Cannot read EXR color pass “{pass}”. {e}"))?
                    .layer_data
                    .channel_data
                    .pixels
            }
        };
        if pixels
            .iter()
            .any(|p| !(0.0..=1.0).contains(&p[3]) || !p.iter().all(|v| v.is_finite()))
        {
            return Err("The plate contains nonfinite samples or alpha outside 0–1.".into());
        }
        Ok(Self { width, pixels })
    }
}

#[cfg(test)]
mod tests {
    use super::{Cursor, Image, check_size};
    use crate::browser::montage::Mixer;

    #[test]
    fn child_picture_keeps_linear_hdr_and_associates_alpha_once() {
        let mut frame = crate::Frame::new(2, 1).unwrap();
        frame.enable_linear();
        frame.linear[0] = glam::Vec3::new(4.75, 0.012345, -0.06);
        frame.linear[1] = glam::Vec3::splat(20.);
        frame
            .rgba
            .copy_from_slice(&[255, 255, 255, 85, 255, 255, 255, 0]);
        let image = Image::from_frame(frame).unwrap();
        let a = 85_f32 / 255.;
        assert_eq!(image.width, 2);
        assert_eq!(image.pixels[0], [4.75 * a, 0.012345 * a, -0.06 * a, a]);
        assert_eq!(image.pixels[1], [0.; 4]);

        // Reuse the same child with different parent exposures. Tone mapping
        // before this point would irreversibly clip the red highlight.
        let mut parent = Mixer::default();
        for (ev, red) in [(-2., 255), (-4., 148)] {
            parent.begin(2, 1).unwrap();
            parent.grade("clip").unwrap();
            parent
                .linear_plate(&image, "stretch", &[0.5, 0.5, 1., 0., 1., ev], "over")
                .unwrap();
            let result = parent.finish(false).unwrap();
            assert_eq!([result[0], result[3]], [red, 85]);
            assert_eq!(result[4..], [0; 4]);
        }
    }

    fn exr_bytes(alpha: f32) -> Vec<u8> {
        use exr::prelude::*;
        let channels = AnyChannels::sort(
            [
                ("View.Combined.R", 2.),
                ("View.Combined.G", 0.25),
                ("View.Combined.B", 0.),
                ("View.Combined.A", alpha),
                ("Normal.X", 0.5),
                ("Normal.Y", 0.75),
                ("Normal.Z", 1.),
                ("Depth.Z", 8.),
            ]
            .into_iter()
            .map(|(name, value)| AnyChannel::new(name, FlatSamples::F32(vec![value])))
            .collect(),
        );
        let mut cursor = Cursor::new(Vec::new());
        Image::from_channels((1, 1), channels)
            .write()
            .non_parallel()
            .to_buffered(&mut cursor)
            .unwrap();
        cursor.into_inner()
    }

    #[test]
    fn linear_planes_are_sampled_before_exposure_and_display() {
        let bytes = exr_bytes(0.5);
        let info = Image::inspect("exr", &bytes).unwrap();
        assert!(info.contains("View.Combined") && info.contains("Depth.Z"));
        let normal = Image::decode("exr", &bytes, "Normal").unwrap();
        assert_eq!(normal.pixels, [[0.5, 0.75, 1., 1.]]);
        let depth = Image::decode("exr", &bytes, "Depth.Z").unwrap();
        assert_eq!(depth.pixels, [[8., 8., 8., 1.]]);
        let combined = Image::decode("exr", &bytes, "").unwrap();
        assert_eq!(combined.pixels, [[2., 0.25, 0., 0.5]]);
        let mut mix = Mixer::default();
        mix.begin(1, 1).unwrap();
        mix.grade("clip").unwrap();
        let place = [0.5, 0.5, 1., 0., 1., -3.];
        mix.linear_plate(&combined, "stretch", &place, "over")
            .unwrap();
        assert_eq!(mix.finish(false).unwrap(), [188, 71, 0, 128]);
        assert!(
            mix.linear_plate(&depth, "cover", &[0., 0., 1., 1., 1., -33.], "over")
                .is_err()
        );
        assert!(Image::decode("exr", &bytes, "Unknown").is_err());
        assert!(Image::decode("exr", &exr_bytes(2.), "").is_err());
        assert!(Image::decode("exr", &bytes[..24], "").is_err());
        assert!(check_size(8192, 8192).is_err());
    }

    #[test]
    fn radiance_samples_and_multi_frame_compositing_remain_unclipped() {
        let hdr =
            b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 2\n\x80\x00\x00\x83\x00\x40\x20\x82";
        let image = Image::decode("hdr", hdr, "").unwrap();
        assert_eq!(image.pixels, [[4., 0., 0., 1.], [0., 1., 0.5, 1.]]);
        let mut mix = Mixer::default();
        for (ev, red) in [(-2., 188), (-1., 255), (-2., 188)] {
            mix.begin(1, 1).unwrap();
            mix.grade("clip").unwrap();
            mix.linear_plate(&image, "stretch", &[0.5, 0.5, 1., 0., 1., ev], "over")
                .unwrap();
            assert_eq!(mix.finish(false).unwrap()[0], red);
        }
        assert!(Image::decode("hdr", hdr, "Depth").is_err());
        assert!(Image::decode("hdr", &hdr[..hdr.len() - 1], "").is_err());
    }
}
