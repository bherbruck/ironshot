//! Stream color metadata and the BT.2100 transfer functions. Keep encoded
//! RGB at 16 bits until the transfer is inverted. Primaries are transformed
//! only in linear light, leaving out-of-gamut channel values intact.

use super::super::check_size;
use anyhow::{Context, Result, bail, ensure};
use ironshot::glam::{Mat3, Vec3, Vec4, vec3};
use serde::Deserialize;
use std::{path::Path, process::Command, sync::OnceLock};

#[derive(Deserialize)]
struct Probe {
    streams: Vec<Metadata>,
}

#[derive(Deserialize)]
struct Metadata {
    width: usize,
    height: usize,
    pix_fmt: String,
    color_transfer: Option<String>,
    color_primaries: Option<String>,
    color_space: Option<String>,
    color_range: Option<String>,
    #[serde(default)]
    side_data_list: Vec<SideData>,
}

#[derive(Deserialize)]
struct SideData {
    side_data_type: String,
}

pub(super) enum Color {
    Sdr,
    Hdr(Hdr),
}

impl Color {
    pub fn bytes_per_pixel(&self) -> usize {
        match self {
            Self::Sdr => 4,
            Self::Hdr(_) => 8,
        }
    }
}

pub(super) fn probe(path: &Path) -> Result<Color> {
    let result = Command::new("ffprobe")
        .args([
            "-v", "error",
            "-protocol_whitelist", "file,pipe",
            "-format_whitelist", super::FORMATS,
            "-select_streams", "v:0",
            "-show_entries",
            "stream=width,height,pix_fmt,color_space,color_transfer,color_primaries,color_range:stream_side_data=side_data_type",
            "-of", "json",
            "-i",
        ])
        .arg(path)
        .output()
        .context("video plates require ffprobe alongside ffmpeg on PATH")?;
    ensure!(
        result.status.success(),
        "ffprobe failed for {}: {}",
        path.display(),
        String::from_utf8_lossy(&result.stderr).trim()
    );
    let mut probe: Probe =
        serde_json::from_slice(&result.stdout).context("invalid ffprobe stream metadata")?;
    let stream = probe.streams.pop().context("plate has no video stream")?;
    check_size(stream.width, stream.height)?;
    Ok(Hdr::from_metadata(&stream)?.map_or(Color::Sdr, Color::Hdr))
}

pub(super) struct Hdr {
    pub(super) filter: String,
    linear: &'static [f32],
    to_rec709: Mat3,
    hlg_luma: Option<Vec3>,
}

impl Hdr {
    fn from_metadata(stream: &Metadata) -> Result<Option<Self>> {
        ensure!(
            !stream.side_data_list.iter().any(|s| {
                let kind = s.side_data_type.to_ascii_lowercase();
                kind.contains("dovi") || kind.contains("dolby vision")
            }),
            "Dolby Vision plates are unsupported. Supply a PQ, HLG or linear EXR master"
        );

        let primaries = stream.color_primaries.as_deref().unwrap_or("unknown");
        let matrix = stream.color_space.as_deref().unwrap_or("unknown");
        let range = stream.color_range.as_deref().unwrap_or("unknown");
        let transfer = stream.color_transfer.as_deref().unwrap_or("unknown");
        let hlg = match transfer {
            "smpte2084" => false,
            "arib-std-b67" => true,
            "unknown" if primaries == "bt2020" || matrix.starts_with("bt2020") => {
                bail!("BT.2020 plate lacks a transfer tag. Specify PQ or HLG in the media");
            }
            "unknown" | "bt709" | "smpte170m" | "smpte240m" | "gamma22" | "gamma28"
            | "bt2020-10" | "bt2020-12" | "iec61966-2-1" => return Ok(None),
            other => bail!("unsupported video transfer {other}. Supply a linear EXR sequence"),
        };

        // Rows encode source RGB to BT.709 with the common D65 white point.
        let (to_rec709, luma) = match primaries {
            "bt2020" => (
                Mat3::from_cols_array(&[
                    1.660491,
                    -0.5876411,
                    -0.07284986,
                    -0.12455047,
                    1.1328999,
                    -0.00834942,
                    -0.01815076,
                    -0.1005789,
                    1.1187297,
                ])
                .transpose(),
                vec3(0.2627, 0.6780, 0.0593),
            ),
            "smpte432" => (
                Mat3::from_cols_array(&[
                    1.2249402,
                    -0.22494018,
                    0.,
                    -0.04205695,
                    1.0420569,
                    0.,
                    -0.01963755,
                    -0.07863605,
                    1.0982736,
                ])
                .transpose(),
                vec3(0.2289746, 0.6917385, 0.0792869),
            ),
            "bt709" => (Mat3::IDENTITY, vec3(0.2126, 0.7152, 0.0722)),
            other => {
                bail!("unsupported HDR color primaries {other}. Expected bt2020, smpte432 or bt709")
            }
        };

        let rgb = ["rgb", "bgr", "gbr", "argb", "abgr"]
            .iter()
            .any(|prefix| stream.pix_fmt.starts_with(prefix));
        // zscale only unpacks the range and matrix here. It must leave the
        // transfer and primaries alone. Preserve alpha through both formats.
        let filter = if rgb {
            ensure!(
                matches!(matrix, "gbr" | "unknown") && range != "tv",
                "HDR RGB requires full-range RGB metadata, got matrix {matrix}, range {range}"
            );
            ",format=rgba64be".to_owned()
        } else {
            ensure!(
                matches!(matrix, "bt2020nc" | "bt709"),
                "unsupported HDR video matrix {matrix}. Expected bt2020nc or bt709"
            );
            let input_range = match range {
                "tv" => "limited",
                "pc" => "full",
                other => bail!("unsupported HDR video range {other}. Tag the plate as tv or pc"),
            };
            format!(
                ",zscale=matrixin={matrix}:rangein={input_range}:matrix=gbr:range=full,format=gbrap16le,format=rgba64be"
            )
        };
        Ok(Some(Self {
            filter,
            linear: transfer_table(hlg),
            to_rec709,
            hlg_luma: hlg.then_some(luma),
        }))
    }

    /// The same normalization as a 100-nit nominal linear working space.
    /// BT.2100 HLG uses a 1000-nit reference display with system gamma 1.2.
    #[inline]
    pub(super) fn decode(&self, rgba: &[u8; 8]) -> Vec4 {
        let [r, g, b, a] = [0, 2, 4, 6].map(|i| u16::from_be_bytes([rgba[i], rgba[i + 1]]));
        let alpha = f32::from(a) / 65535.;
        let mut rgb = Vec3::from_array([r, g, b].map(|v| self.linear[usize::from(v)]));
        if let Some(luma) = self.hlg_luma {
            rgb *= 10. * rgb.dot(luma).powf(0.2);
        }
        ((self.to_rec709 * rgb) * alpha).extend(alpha)
    }
}

// Compute the transcendental transfer once per code point. This gives every
// decoded PAM sample an exact table lookup even on large animated plates.
fn transfer_table(hlg: bool) -> &'static [f32] {
    static PQ: OnceLock<Box<[f32]>> = OnceLock::new();
    static HLG: OnceLock<Box<[f32]>> = OnceLock::new();
    let table = if hlg { &HLG } else { &PQ };
    table.get_or_init(|| {
        (0..=u16::MAX)
            .map(|v| {
                let signal = f64::from(v) / 65535.;
                if hlg {
                    hlg_inverse_oetf(signal) as f32
                } else {
                    pq_eotf(signal) as f32
                }
            })
            .collect()
    })
}

// ITU-R BT.2100 Table 4, SMPTE ST 2084. One working unit is 100 cd/m².
fn pq_eotf(signal: f64) -> f64 {
    let p = signal.powf(1. / 78.84375);
    100. * ((p - 0.8359375).max(0.) / (18.8515625 - 18.6875 * p)).powf(16384. / 2610.)
}

// ITU-R BT.2100 Table 5. HLG's luminance-dependent system gamma follows
// once all three channels have been decoded.
fn hlg_inverse_oetf(signal: f64) -> f64 {
    let a: f64 = 0.17883277;
    let b = 1. - 4. * a;
    let c = 0.5 - a * (4. * a).ln();
    if signal <= 0.5 {
        signal * signal / 3.
    } else {
        (((signal - c) / a).exp() + b) / 12.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata() -> Metadata {
        Metadata {
            width: 4,
            height: 4,
            pix_fmt: "yuva444p10le".into(),
            color_transfer: Some("smpte2084".into()),
            color_primaries: Some("bt2020".into()),
            color_space: Some("bt2020nc".into()),
            color_range: Some("tv".into()),
            side_data_list: vec![],
        }
    }

    #[test]
    fn pq_reference_luminance_and_hlg_system_gamma() {
        for (code, expected) in [(0., 0.), (0.50807842, 1.), (0.7518271, 10.), (1., 100.)] {
            assert!((pq_eotf(code) - expected).abs() < 1e-5);
        }
        let mut stream = metadata();
        stream.color_transfer = Some("arib-std-b67".into());
        let hlg = Hdr::from_metadata(&stream).unwrap().unwrap();
        let white = hlg.decode(&[255; 8]);
        assert!(white.abs_diff_eq(Vec4::new(10., 10., 10., 1.), 1e-4));
        let red = hlg.decode(&[255, 255, 0, 0, 0, 0, 255, 255]);
        // HLG's shared luma term must leave the hue unchanged.
        let expected = vec3(1.660491, -0.12455047, -0.01815076) * (10. * 0.2627_f32.powf(0.2));
        assert!(red.truncate().abs_diff_eq(expected, 1e-4));
    }

    #[test]
    fn incomplete_or_incompatible_hdr_tags_are_rejected() {
        let mut stream = metadata();
        stream.color_range = None;
        assert!(Hdr::from_metadata(&stream).is_err());
        let mut stream = metadata();
        stream.color_space = Some("bt2020c".into());
        assert!(Hdr::from_metadata(&stream).is_err());
        let mut stream = metadata();
        stream.color_primaries = None;
        assert!(Hdr::from_metadata(&stream).is_err());
        let mut stream = metadata();
        stream.color_transfer = None;
        assert!(Hdr::from_metadata(&stream).is_err());
        stream.color_primaries = None;
        stream.color_space = None;
        assert!(Hdr::from_metadata(&stream).unwrap().is_none());
    }
}
