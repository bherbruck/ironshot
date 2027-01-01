//! Ironshot directory packages. Never use a manifest key to open a path.
use super::{Input, Kind, parent, visit_files};
use anyhow::{Context, Result, ensure};
use clap::Parser;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
};

const FILM: &str = "film.json";
const MANIFEST: &str = "manifest.json";
const ASSETS: &str = "assets";

fn regular(path: &Path, directory: bool) -> Result<()> {
    let meta =
        fs::symlink_metadata(path).with_context(|| format!("checking {}", path.display()))?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            meta.file_attributes() & 0x400 == 0,
            "reparse point in {}",
            path.display()
        );
    }
    ensure!(
        if directory {
            meta.is_dir()
        } else {
            meta.is_file()
        },
        "expected a regular {} without symlinks at {}",
        if directory { "directory" } else { "file" },
        path.display()
    );
    Ok(())
}

// Check every directory component, including junctions on Windows. Reject
// Windows roots and streams even when the package is made on another OS.
fn local(root: &Path, name: &str, pattern: bool) -> Result<PathBuf> {
    ensure!(
        !name.is_empty() && !name.contains([':', '*', '?']) && !name.chars().any(char::is_control),
        "expected a local asset filename, got {name:?}"
    );
    let mut path = root.to_owned();
    let mut parts = name.split(['/', '\\']).peekable();
    while let Some(part) = parts.next() {
        if part == "." && parts.peek().is_some() {
            continue;
        }
        ensure!(
            !part.is_empty() && !part.ends_with(['.', ' ']),
            "unsafe asset path {name:?}"
        );
        path.push(part);
        if pattern && parts.peek().is_none() {
            return Ok(path);
        }
        regular(&path, parts.peek().is_some())?;
    }
    ensure!(
        path.canonicalize()?.starts_with(root),
        "asset outside project root: {name}"
    );
    Ok(path)
}

// v1 preparation probes video streams. Check those source paths before the
// probe as well as checking the final resolved paths supplied to the copier.
fn check_media(input: &Input, root: &Path) -> Result<()> {
    let document = crate::batch::project(&input.file, &input.overrides)?;
    check_document(&document, root, false)
}

fn check_document(document: &Value, root: &Path, child: bool) -> Result<()> {
    for clip in document["clips"].as_array().into_iter().flatten() {
        if let Some(pin) = clip.get("pin") {
            local(
                root,
                pin["path"].as_str().context("missing pin path")?,
                false,
            )?;
        }
    }
    if let Some(media) = document["media"].as_object() {
        for source in media.values() {
            if let Some(name) = crate::plate::custom_font(source) {
                local(root, name, false)?;
            }
            if source["type"] == "comp" {
                ensure!(!child, "nested child composition");
                let file = local(
                    root,
                    source["path"].as_str().context("composition path")?,
                    false,
                )?;
                ensure!(
                    file.metadata()?.len() <= 16 * 1024 * 1024,
                    "child JSON exceeds 16 MiB"
                );
                let doc = crate::batch::project(&file, &[])?;
                check_document(&doc, parent(&file), true)?;
            }
            if let Some(name) = source.as_str() {
                local(root, name, false)?;
            }
            if let Some(pattern) = source["pattern"].as_str() {
                local(root, pattern, true)?;
            }
            if let Some(files) = source["files"].as_array() {
                for file in files {
                    local(
                        root,
                        file.as_str().context("expected a sequence filename")?,
                        false,
                    )?;
                }
            }
        }
    }
    Ok(())
}

fn extension(name: &str, kind: Kind) -> Result<String> {
    ensure!(
        !name.contains('#'),
        "expand numbered patterns into explicit plate_files before packaging"
    );
    let mut ext = Path::new(name)
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if ext == "jpeg" {
        ext = "jpg".into();
    }
    let movie = matches!(
        ext.as_str(),
        "mp4" | "mov" | "m4v" | "mkv" | "webm" | "avi" | "gif"
    );
    let supported = match kind {
        Kind::Font => matches!(ext.as_str(), "ttf" | "otf" | "ttc" | "otc"),
        Kind::Cube => ext == "cube",
        Kind::Model => matches!(ext.as_str(), "glb" | "gltf" | "obj" | "stl"),
        Kind::Plate => movie || matches!(ext.as_str(), "png" | "jpg" | "exr" | "hdr"),
        Kind::Sound => {
            movie
                || matches!(
                    ext.as_str(),
                    "wav" | "mp3" | "flac" | "m4a" | "aac" | "ogg" | "opus"
                )
        }
    };
    ensure!(
        supported,
        "unsupported package asset {name:?}. Use a self-contained model, still, movie or audio file"
    );
    Ok(ext)
}

fn standalone(path: &Path, ext: &str) -> Result<()> {
    match ext {
        "glb" | "gltf" => {
            let model = gltf::Gltf::open(path)?;
            let embedded = |uri: &str| {
                uri.get(..5)
                    .is_some_and(|s| s.eq_ignore_ascii_case("data:"))
            };
            ensure!(
                !model
                    .buffers()
                    .any(|b| matches!(b.source(),gltf::buffer::Source::Uri(s) if !embedded(s)))
                    && !model.images().any(
                        |i| matches!(i.source(),gltf::image::Source::Uri{uri,..}if !embedded(uri))
                    ),
                "glTF sidecars are unsupported. Embed all images and buffers"
            );
        }
        "obj" => {
            for line in BufReader::new(File::open(path)?).lines() {
                let line = line?;
                let code = line
                    .split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                ensure!(
                    !matches!(
                        code.as_str(),
                        "mtllib" | "maplib" | "call" | "shadow_obj" | "trace_obj"
                    ),
                    "OBJ sidecars are unsupported. Use a self-contained model"
                );
            }
        }
        _ => {}
    }
    Ok(())
}

fn fingerprint(path: &Path, mut out: impl Write) -> Result<(String, u64)> {
    let mut file = File::open(path)?;
    let mut digest = Sha256::new();
    let mut total = 0;
    let mut buffer = [0; 64 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        out.write_all(&buffer[..n])?;
        digest.update(&buffer[..n]);
        total += n as u64;
    }
    ensure!(total > 0, "empty file {}", path.display());
    Ok((format!("{:x}", digest.finalize()), total))
}

type Entries = BTreeMap<String, Value>;
fn entry(digest: String, bytes: u64) -> Value {
    json!({"sha256":digest,"bytes":bytes})
}
fn manifest(files: &Entries) -> Value {
    json!({"format":"ironshot-package","version":1,"files":files})
}
fn report(files: &Entries) {
    println!(
        "{}",
        json!({"valid":true,"film":FILM,"assets":files.len()-1,
        "bytes":files.values().filter_map(|v|v["bytes"].as_u64()).sum::<u64>()})
    );
}

fn validate(path: &Path) -> Result<()> {
    let project = super::prepare(path, &[])?;
    let mut args = crate::Args::try_parse_from(["ironshot"])?;
    args.project = Some(path.to_owned());
    if let Some([w, h]) = project.size {
        args.width = w;
        args.height = h;
    }
    crate::project::Edit::load(
        path,
        &args,
        args.width as f32 / args.height as f32,
        false,
        project.film,
    )?;
    Ok(())
}

pub(super) fn write(input: &Input, destination: &Path) -> Result<()> {
    regular(&input.file, false)?;
    ensure!(
        !destination.try_exists()?,
        "package destination already exists"
    );
    let root = parent(&input.file).canonicalize()?;
    check_media(input, &root)?;
    let mut film = input.native()?;
    fs::create_dir_all(parent(destination))?;
    let stage = tempfile::tempdir_in(parent(destination))?;
    let package = stage.path();
    fs::create_dir(package.join(ASSETS))?;
    let mut files = Entries::new();
    let mut known = BTreeMap::<PathBuf, String>::new();
    visit_files(&mut film, |value, kind| {
        let name = value.as_str().context("expected an asset path")?;
        let ext = extension(name, kind)?;
        let src = local(&root, name, false)?;
        if let Some(path) = known.get(&src) {
            *value = Value::String(path.clone());
            return Ok(());
        }
        let mut temp = tempfile::NamedTempFile::new_in(package)?;
        let (digest, bytes) = fingerprint(&src, temp.as_file_mut())?;
        let relative = format!("{ASSETS}/{digest}.{ext}");
        if let std::collections::btree_map::Entry::Vacant(slot) = files.entry(relative.clone()) {
            let packaged = package.join(&relative);
            temp.persist_noclobber(&packaged)?;
            standalone(&packaged, &ext)?;
            slot.insert(entry(digest, bytes));
        }
        known.insert(src, relative.clone());
        *value = Value::String(relative);
        Ok(())
    })?;
    let path = package.join(FILM);
    {
        let mut writer = io::BufWriter::new(File::create_new(&path)?);
        super::write_film(&mut writer, &film)?;
        writer.flush()?;
    }
    validate(&path)?;
    let (digest, bytes) = fingerprint(&path, io::sink())?;
    files.insert(FILM.into(), entry(digest, bytes));
    fs::write(
        package.join(MANIFEST),
        serde_json::to_vec_pretty(&manifest(&files))?,
    )?;

    // Reserve an entirely new destination and publish the manifest last.
    // Hard links point only to our private staging copies, never to originals.
    fs::create_dir(destination).context("package destination must be new")?;
    fs::create_dir(destination.join(ASSETS))?;
    for name in files.keys().map(String::as_str).chain([MANIFEST]) {
        let from = package.join(name);
        let to = destination.join(name);
        if fs::hard_link(&from, &to).is_err() {
            let mut target = File::create_new(&to)?;
            io::copy(&mut File::open(from)?, &mut target)?;
            target.flush()?;
        }
    }
    report(&files);
    Ok(())
}

pub(super) fn verify(directory: &Path) -> Result<()> {
    regular(directory, true)?;
    let root = directory.canonicalize()?;
    regular(&root.join(ASSETS), true)?;
    let path = local(&root, FILM, false)?;
    let recorded: Value = serde_json::from_reader(File::open(local(&root, MANIFEST, false)?)?)?;
    let (hash, size) = fingerprint(&path, io::sink())?;
    let mut files = Entries::from([(FILM.into(), entry(hash, size))]);
    ensure!(
        recorded["files"][FILM] == files[FILM],
        "film.json checksum or size mismatch"
    );
    let mut film: Value = serde_json::from_reader(File::open(&path)?)?;
    ensure!(
        ["version", "clips", "media"]
            .iter()
            .all(|key| film.get(*key).is_none()),
        "expected native package film"
    );
    visit_files(&mut film, |value, kind| {
        let name = value.as_str().context("expected an asset filename")?;
        let ext = extension(name, kind)?;
        if !files.contains_key(name) {
            let digest = name
                .strip_prefix("assets/")
                .and_then(|n| n.strip_suffix(&format!(".{ext}")))
                .context("invalid package path")?;
            ensure!(
                digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid asset path {name:?}"
            );
            let asset = local(&root, name, false)?;
            let (hash, size) = fingerprint(&asset, io::sink())?;
            ensure!(hash == digest, "SHA-256 mismatch for {name}");
            standalone(&asset, &ext)?;
            files.insert(name.into(), entry(hash, size));
        }
        Ok(())
    })?;
    ensure!(
        recorded == manifest(&files),
        "package manifest does not match the referenced files"
    );
    let names = |dir: &Path| -> Result<BTreeSet<String>> {
        fs::read_dir(dir)?
            .map(|item| {
                item?
                    .file_name()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("invalid package filename"))
            })
            .collect()
    };
    ensure!(
        names(&root)? == BTreeSet::from([FILM.into(), MANIFEST.into(), ASSETS.into()]),
        "unexpected package contents"
    );
    let expected: BTreeSet<String> = files
        .keys()
        .filter_map(|n| n.strip_prefix("assets/").map(str::to_owned))
        .collect();
    ensure!(
        names(&root.join(ASSETS))? == expected,
        "unlisted or missing asset"
    );
    // Resolve media through the same path that a subsequent render will
    // receive, after checking the canonical tree and every asset above.
    validate(&directory.join(FILM))?;
    report(&files);
    Ok(())
}
