//! Composite the viewer's opaque sRGB renders in display-linear light.
use crate::shading::{Lighting, ToneMap, srgb};
use glam::Vec3;
use std::sync::OnceLock;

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

/// Blend two equal, opaque RGBA renders in place. Use the same compositor
/// for interactive playback, stills and encoded frames on either backend.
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
