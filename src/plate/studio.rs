//! A distributable preview. The EXR remains the full-precision master.
use super::{Pixels, check_file, check_size, extension};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use exr::prelude::{MetaData, f16};
use flate2::{Compression, write::ZlibEncoder};
use std::{io::Write, path::Path};

const TEMPLATE: &str = include_str!("studio.html");
const COMBINED: &str = "ViewLayer.Combined";
const PREFIX: &str = "ViewLayer.Combined_";

pub fn write(file: &Path, output: &Path, mattes: bool) -> Result<()> {
    ensure!(
        extension(file) == "exr" && extension(output) == "html",
        "use an EXR input and HTML output"
    );
    check_file(file)?;
    let headers = MetaData::read_from_file(file, false)?.headers;
    ensure!(headers.len() == 1, "use a single-part Ironshot EXR");
    let header = &headers[0];
    let size = header.layer_size;
    check_size(size.width(), size.height())?;
    let mut names: Vec<_> = header
        .channels
        .list
        .iter()
        .map(|c| c.name.to_string())
        .filter_map(|name| {
            name.strip_prefix(PREFIX)?
                .strip_suffix(".R")
                .map(str::to_owned)
        })
        .collect();
    ensure!(
        (1..=32).contains(&names.len())
            && names.iter().all(|n| (1..=64).contains(&n.len())
                && n.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))),
        "expected named light groups from --lighting-passes --light-group NAME=SOURCE"
    );
    ensure!(
        size.area() * (names.len() + 1 + if mattes { 6 } else { 0 }) <= 24_000_000,
        "reduce the image resolution or the number of groups for browser export"
    );
    names.sort_by_key(|name| name == "Other");
    let beauty = Pixels::read(file, Some(COMBINED))?;
    let mut compressed = ZlibEncoder::new(Vec::new(), Compression::fast());
    let mut bytes: Vec<u8> = beauty
        .data
        .iter()
        .map(|p| (p.w * 255.).round() as u8)
        .collect();
    compressed.write_all(&bytes)?;
    // Planar binary16 keeps dark lights editable. Separate low and high bytes
    // so the compressor can exploit runs of similar exponents.
    let mut high = vec![0u8; bytes.len()];
    for name in &names {
        let layer = Pixels::read(file, Some(&format!("{PREFIX}{name}")))?;
        ensure!(
            layer.data.len() == bytes.len(),
            "light plane size differs from beauty"
        );
        for c in 0..3 {
            for (i, p) in layer.data.iter().enumerate() {
                let a = beauty.data[i].w;
                let value = if a > 0. { p[c] / a } else { 0. };
                let half = f16::from_f32(value);
                ensure!(
                    half.is_finite(),
                    "light {name} exceeds the browser's half-float range"
                );
                [bytes[i], high[i]] = half.to_le_bytes();
            }
            compressed.write_all(&bytes)?;
            compressed.write_all(&high)?;
        }
    }
    let selections = if mattes {
        super::matte::pack(file, &beauty, &mut compressed)?
    } else {
        Vec::new()
    };
    let data = STANDARD.encode(compressed.finish()?);
    let source = file
        .file_name()
        .and_then(|s| s.to_str())
        .context("expected a UTF-8 EXR name")?;
    // Base64 keeps filenames and arbitrary EXR metadata out of HTML syntax.
    let info = serde_json::json!({"width":size.width(),"height":size.height(),"groups":names,"source":source,"selections":selections});
    let info = STANDARD.encode(serde_json::to_vec(&info)?);
    let parent = output
        .parent()
        .filter(|s| !s.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    let (before, after) = TEMPLATE
        .split_once("__PLANES__")
        .expect("mixer template has data slot");
    temp.write_all(before.replace("__INFO__", &info).as_bytes())?;
    temp.write_all(data.as_bytes())?;
    temp.write_all(after.as_bytes())?;
    temp.persist(output)?;
    Ok(())
}
