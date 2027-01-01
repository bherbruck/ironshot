//! Cooperative frame scheduling and restartable sequence output.
use crate::Args;
use anyhow::{Context, Result, bail, ensure};
use clap::{ArgMatches, CommandFactory};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    str::FromStr,
};
use tempfile::NamedTempFile;

pub const STORE: &str = ".ironshot";

#[derive(Debug, Clone, Copy)]
pub struct Shard {
    start: u32,
    stride: u32,
}
impl FromStr for Shard {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        let (index, count) = s.split_once('/').context("expected shard I/N")?;
        let (index, stride) = (index.parse::<u32>()?, count.parse::<u32>()?);
        ensure!(
            (1..=stride).contains(&index) && stride <= 1_000_000,
            "use 1 <= I <= N <= 1000000"
        );
        Ok(Self {
            start: index - 1,
            stride,
        })
    }
}

/// serde_json's reader visits individual bytes. Buffer the input to avoid
/// one filesystem call per byte, especially for embedded tracking grids.
pub(crate) fn read_json(reader: impl io::Read) -> Result<Value> {
    Ok(serde_json::from_reader(io::BufReader::new(reader))?)
}

/// Only traverse existing containers and let the project schema validate new leaf fields.
pub fn project(path: &Path, overrides: &[String]) -> Result<Value> {
    let mut doc = read_json(File::open(path)?)?;
    for item in overrides {
        let (key, raw) = item.split_once('=').context("--set needs PATH=JSON")?;
        let value = serde_json::from_str(raw).with_context(|| format!("invalid JSON for {key}"))?;
        let mut target = &mut doc;
        let mut parts = key.split('.').peekable();
        while let Some(part) = parts.next() {
            ensure!(!part.is_empty(), "empty field in {key}");
            target = match target {
                Value::Object(map) => {
                    if parts.peek().is_none() {
                        map.entry(part).or_insert(Value::Null)
                    } else {
                        map.get_mut(part)
                            .with_context(|| format!("unknown field {part} in {key}"))?
                    }
                }
                Value::Array(values) => values
                    .get_mut(part.parse::<usize>()?)
                    .with_context(|| format!("index out of range in {key}"))?,
                _ => bail!("cannot traverse {key}"),
            };
        }
        *target = value;
    }
    Ok(doc)
}

fn hash(path: &Path) -> Result<String> {
    let mut file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    ensure!(
        file.metadata()?.is_file(),
        "expected file at {}",
        path.display()
    );
    let mut hasher = Sha256::new();
    io::copy(&mut file, &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}

fn model(files: &mut BTreeSet<PathBuf>, path: &Path) -> Result<()> {
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("glb") || e.eq_ignore_ascii_case("gltf"))
    {
        let gltf = gltf::Gltf::open(path)?;
        let embedded = |uri: &str| {
            uri.get(..5)
                .is_some_and(|s| s.eq_ignore_ascii_case("data:"))
        };
        ensure!(
            !gltf
                .buffers()
                .any(|b| matches!(b.source(),gltf::buffer::Source::Uri(s) if !embedded(s)))
                && !gltf.images().any(
                    |i| matches!(i.source(),gltf::image::Source::Uri{uri,..} if !embedded(uri))
                ),
            "verified rendering needs self-contained glTF or GLB"
        );
    }
    files.insert(path.to_owned());
    Ok(())
}

fn plate(files: &mut BTreeSet<PathBuf>, path: PathBuf) -> Result<()> {
    let name = path
        .file_name()
        .and_then(|p| p.to_str())
        .context("invalid plate")?;
    if let Some((prefix, rest)) = name.split_once('#') {
        let suffix = rest.trim_start_matches('#');
        for entry in fs::read_dir(
            path.parent()
                .context("no sequence directory")?
                .canonicalize()?,
        )? {
            let entry = entry?;
            let filename = entry.file_name();
            if let Some(digits) = filename
                .to_str()
                .and_then(|s| s.strip_prefix(prefix))
                .and_then(|s| s.strip_suffix(suffix))
                && digits.len() > rest.len() - suffix.len()
                && digits.bytes().all(|b| b.is_ascii_digit())
            {
                files.insert(path.with_file_name(&filename));
            }
        }
    } else {
        files.insert(path);
    }
    Ok(())
}

// The key is independent of worker count, argument order and output directory.
// Hash the renderer, effective options and local dependencies, never timestamps.
fn key(args: &Args, matches: &ArgMatches) -> Result<String> {
    let mut digest = Sha256::new();
    digest.update(hash(&std::env::current_exe()?)?);
    for option in Args::command().get_arguments() {
        let id = option.get_id().as_str();
        if !matches.contains_id(id) {
            continue;
        }
        if matches!(id, "resume" | "shard" | "output") {
            continue;
        }
        let values = matches
            .get_raw(id)
            .into_iter()
            .flatten()
            .map(|s| s.as_encoded_bytes())
            .collect::<Vec<_>>();
        digest.update(serde_json::to_vec(&(id, values))?);
    }
    let mut files = BTreeSet::new();
    if args.oidn {
        let path = crate::filter::runtime()?;
        if let Some(dir) = path.parent() {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                if entry
                    .file_name()
                    .to_string_lossy()
                    .contains("OpenImageDenoise")
                    && entry.path().is_file()
                {
                    files.insert(entry.path());
                }
            }
        }
        files.insert(path);
    }
    if let Some(path) = &args.composite {
        files.extend(super::composite::dependencies(path)?);
    }
    files.extend(
        [
            &args.font,
            &args.lut,
            &args.hdri,
            &args.composite,
            &args.mix,
        ]
        .into_iter()
        .flatten()
        .cloned(),
    );
    if let Some(path) = &args.input {
        model(&mut files, path)?;
    }
    if let Some(path) = &args.project {
        let doc = super::bloodshot::prepare(path, &args.overrides)?.film;
        // The compiled document includes linked child edits and their timing.
        digest.update(serde_json::to_vec(&doc)?);
        let root = path.parent().unwrap_or(Path::new("."));
        for doc in std::iter::once(&doc).chain(
            doc["compositions"]
                .as_object()
                .into_iter()
                .flat_map(|map| map.values()),
        ) {
            for clips in doc["tracks"].as_array().context("expected tracks")? {
                for spec in clips.as_array().context("expected shot list")? {
                    if let Some(path) = crate::plate::custom_font(&spec["generator"]) {
                        files.insert(root.join(path));
                    }
                    if let Some(s) = spec["input"].as_str() {
                        model(&mut files, &root.join(s))?;
                    }
                    if let Some(s) = spec["plate"].as_str() {
                        plate(&mut files, root.join(s))?;
                    }
                    if let Some(paths) = spec["plate_files"].as_array() {
                        for name in paths {
                            files.insert(root.join(name.as_str().context("invalid plate file")?));
                        }
                    }
                }
            }
            if let Some(luts) = doc["luts"].as_object() {
                for name in luts.values() {
                    files.insert(root.join(name.as_str().context("invalid LUT")?));
                }
            }
        }
        files.insert(path.clone());
    }
    for path in files {
        digest.update(serde_json::to_vec(path.as_os_str().as_encoded_bytes())?);
        digest.update(hash(&path)?);
    }
    Ok(format!("{:x}", digest.finalize()))
}

pub struct Batch {
    root: PathBuf,
    shard: Shard,
    ext: &'static str,
    key: String,
}
impl Batch {
    pub fn open(args: &Args, matches: &ArgMatches) -> Result<Self> {
        let shard = args.shard.unwrap_or(Shard {
            start: 0,
            stride: 1,
        });
        let key = key(args, matches)?;
        let root = args.output.join(STORE);
        let marker = root.join("job.sha256");
        if !marker.try_exists()? {
            for item in fs::read_dir(&args.output)? {
                let path = item?.path();
                if path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("png") || e.eq_ignore_ascii_case("exr"))
                    && !marker.try_exists()?
                {
                    bail!("use an empty directory for a new checkpointed render");
                }
            }
            fs::create_dir_all(&root)?;
            let mut tmp = NamedTempFile::new_in(&root)?;
            tmp.write_all(key.as_bytes())?;
            if let Err(e) = tmp.persist_noclobber(&marker)
                && e.error.kind() != io::ErrorKind::AlreadyExists
            {
                return Err(e.into());
            }
        }
        ensure!(
            fs::read_to_string(&marker)? == key,
            "renderer, settings or assets changed, use a new output directory"
        );
        Ok(Self {
            root,
            shard,
            ext: if args.exr_sequence { "exr" } else { "png" },
            key,
        })
    }
    pub fn len(&self, count: u32) -> u32 {
        count
            .saturating_sub(self.shard.start)
            .div_ceil(self.shard.stride)
    }
    pub fn assigned(&self, i: u32) -> bool {
        i % self.shard.stride == self.shard.start
    }
    fn file(&self, index: u64) -> PathBuf {
        self.root
            .parent()
            .unwrap()
            .join(format!("f{index:06}.{}", self.ext))
    }
    fn receipt(&self, index: u64) -> PathBuf {
        self.root.join(format!("f{index:06}.sha256"))
    }
    fn signature(&self, index: u64) -> Result<String> {
        Ok(format!("{} {index} {}", self.key, hash(&self.file(index))?))
    }
    pub fn verified(&self, index: u64) -> Result<bool> {
        let receipt = self.receipt(index);
        Ok(receipt.try_exists()?
            && self.file(index).try_exists()?
            && fs::read(receipt)? == self.signature(index)?.as_bytes())
    }
    pub fn record(&self, index: u64) -> Result<()> {
        let mut tmp = NamedTempFile::new_in(&self.root)?;
        tmp.write_all(self.signature(index)?.as_bytes())?;
        tmp.persist(self.receipt(index))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_reads_large_documents_in_blocks_and_checks_the_end() {
        struct Counted<'a> {
            bytes: &'a [u8],
            calls: usize,
        }
        impl io::Read for Counted<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                self.calls += 1;
                self.bytes.read(buffer)
            }
        }
        let document = include_bytes!("../examples/bloodshot/weave.track");
        let mut file = Counted {
            bytes: document,
            calls: 0,
        };
        let track = read_json(&mut file).unwrap();
        assert_eq!(track["frames"].as_array().unwrap().len(), 50);
        assert!(file.calls < 100, "{} reads for one track", file.calls);
        assert!(read_json(&b"{} []"[..]).is_err());
    }
}
