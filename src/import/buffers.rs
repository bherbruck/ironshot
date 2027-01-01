use super::ImportError::{self, Invalid, InvalidUri};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gltf::{Document, buffer::Source};
use std::{fs, io::Read, path::Path};

const BUFFER_LIMIT: usize = super::budget::SOURCE_LIMIT;

pub(super) fn resolve(
    doc: &Document,
    mut blob: Option<Vec<u8>>,
    mut external: impl FnMut(&str, usize) -> Result<Vec<u8>, ImportError>,
) -> Result<Vec<Vec<u8>>, ImportError> {
    let mut remaining = BUFFER_LIMIT;
    let mut buffers = Vec::with_capacity(doc.buffers().len());
    for buffer in doc.buffers() {
        let len = buffer.length();
        remaining = remaining
            .checked_sub(len)
            .ok_or(Invalid("glTF buffers exceed the size limit"))?;
        let mut bytes = match buffer.source() {
            Source::Bin => blob.take().ok_or(Invalid("missing GLB binary chunk"))?,
            Source::Uri(uri)
                if uri
                    .get(..5)
                    .is_some_and(|s| s.eq_ignore_ascii_case("data:")) =>
            {
                let (header, data) = uri
                    .split_once(',')
                    .ok_or(Invalid("missing glTF data URI payload"))?;
                if !header.to_ascii_lowercase().ends_with(";base64")
                    || data.len() > len.div_ceil(3) * 4
                {
                    return Err(Invalid("unexpected data URI encoding or length"));
                }
                STANDARD
                    .decode(data)
                    .map_err(|_| Invalid("invalid base64 glTF buffer"))?
            }
            Source::Uri(uri) => external(&relative_path(uri)?, len)?,
        };
        if bytes.len() < len {
            return Err(Invalid("truncated glTF buffer"));
        }
        bytes.truncate(len);
        buffers.push(bytes);
    }
    Ok(buffers)
}

pub(super) fn read(root: &Path, relative: &str, len: usize) -> Result<Vec<u8>, ImportError> {
    let root = root.canonicalize()?;
    let path = root.join(relative).canonicalize()?;
    if !path.starts_with(&root) || !path.is_file() {
        return Err(InvalidUri);
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(len as u64)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub(super) fn relative_path(uri: &str) -> Result<String, ImportError> {
    let mut bytes = Vec::with_capacity(uri.len());
    let mut input = uri.bytes();
    while let Some(b) = input.next() {
        let decoded = if b == b'%' {
            let mut hex = || {
                input
                    .next()
                    .and_then(|c| (c as char).to_digit(16))
                    .ok_or(InvalidUri)
            };
            (hex()? * 16 + hex()?) as u8
        } else {
            b
        };
        if decoded.is_ascii_control() || b"\\:?#".contains(&decoded) {
            return Err(InvalidUri);
        }
        bytes.push(decoded);
    }
    let path = String::from_utf8(bytes).map_err(|_| InvalidUri)?;
    if path.split('/').any(|s| s.is_empty() || s == "..") {
        return Err(InvalidUri);
    }
    Ok(path)
}
