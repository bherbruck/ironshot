//! Compile project-relative tracking files and movie references into
//! self-contained film data. Sampling and warping live in the compositor.
use super::*;
use crate::plate::{Clock, ramp::Ramp};
use cli::MovieIndex;
use std::{
    collections::btree_map::Entry,
    fs::File,
    io::{BufReader, Read},
    path::PathBuf,
};

const TRACK_LIMIT: u64 = 64 << 20;
// Each pinned layer owns a portable copy. Bound repeated references too.
const EMBED_LIMIT: u64 = 128 << 20;
const PICTURE_LIMIT: u32 = 100_000;

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Plate {
    Clip(String),
    Lane { src: String, track: u16 },
}

impl Plate {
    fn selects(&self, clip: &Clip) -> bool {
        match self {
            Self::Clip(id) => *id == clip.id,
            Self::Lane { src, track } => *src == clip.src && *track == clip.track,
        }
    }
}

fn offset(value: &Value) -> Result<(i64, u32)> {
    if let Some(s) = value.as_str() {
        let unsigned = s.strip_prefix(['+', '-']).unwrap_or(s);
        let (n, d) = unsigned.split_once('/').unwrap_or((unsigned, "1"));
        ensure!(
            (1..=16).contains(&n.len())
                && (1..=9).contains(&d.len())
                && n.bytes().chain(d.bytes()).all(|c| c.is_ascii_digit()),
            "expected a signed integer or fraction for pin.in"
        );
    }
    let (n, d) = fraction(value)?;
    let (mut a, mut b) = (n.unsigned_abs(), u64::from(d));
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let reduced = (n / a as i64, d / a as u32);
    ensure!(
        reduced.0.unsigned_abs() <= 9_007_199_254_740_991 && reduced.1 <= 1_000_000,
        "pin.in fraction out of range"
    );
    Ok(reduced)
}

fn rate_pair(fps: FrameRate) -> Result<Value> {
    ensure!(
        fps.denominator() <= 1_000_000,
        "pin clock denominator exceeds 1000000"
    );
    Ok(json!([fps.numerator(), fps.denominator()]))
}

fn local_track(base: &Path, name: &str) -> Result<PathBuf> {
    ensure!(
        !name.trim().is_empty()
            && !name.contains('\0')
            && !name.contains("://")
            && !name.starts_with("//")
            && !name.starts_with(r"\\"),
        "expected a local track file"
    );
    let path = base.join(name);
    ensure!(path.is_file(), "missing track file {name}");
    Ok(path.canonicalize()?)
}

fn read_track(path: &Path, remaining: &mut u64) -> Result<Value> {
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    ensure!(len <= TRACK_LIMIT, "track exceeds 64 MiB");
    ensure!(len <= *remaining, "embedded tracks exceed 128 MiB");
    let mut reader = BufReader::new(file).take(len + 1);
    let track: Value = serde_json::from_reader(&mut reader)
        .with_context(|| format!("reading track {}", path.display()))?;
    ensure!(reader.limit() == 1, "track changed while reading");
    *remaining -= len;
    let start = track["from"].as_u64().context("missing track start")?;
    let rows = track["frames"].as_array().context("missing track frames")?;
    ensure!(
        track["version"] == 1
            && start < i32::MAX as u64
            && (1..=100_000).contains(&rows.len())
            && track["to"] == start + rows.len() as u64
            && start + rows.len() as u64 <= i32::MAX as u64,
        "invalid v1 track or tracking range"
    );
    Ok(track)
}

pub(super) struct Compiler<'a> {
    base: &'a Path,
    fps: FrameRate,
    size: [u32; 2],
    clips: &'a [Clip],
    sources: &'a BTreeMap<String, media::Asset>,
    movies: BTreeMap<PathBuf, MovieIndex>,
    remaining: u64,
}

impl<'a> Compiler<'a> {
    pub(super) fn new(
        base: &'a Path,
        fps: FrameRate,
        size: [u32; 2],
        clips: &'a [Clip],
        sources: &'a BTreeMap<String, media::Asset>,
    ) -> Self {
        Self {
            base,
            fps,
            size,
            clips,
            sources,
            movies: BTreeMap::new(),
            remaining: EMBED_LIMIT,
        }
    }

    pub(super) fn compile(&mut self, clip: &Clip, raw: &Value) -> Result<Value> {
        let mut pin = raw.as_object().context("expected pin object")?.clone();
        for (key, value) in &pin {
            ensure!(
                matches!(
                    key.as_str(),
                    "path"
                        | "plate"
                        | "rate"
                        | "in"
                        | "picture_blur"
                        | "min_confidence"
                        | "loss"
                        | "after_effects"
                        | "surface"
                        | "clone"
                        | "cloth"
                        | "material"
                ),
                "unsupported pin field {key}"
            );
            ensure!(!value.is_null(), "null pin.{key}");
        }
        ensure!(
            clip.effects.len() < 16,
            "at most 15 effects alongside a pin"
        );
        if let Some(position) = pin.get("after_effects") {
            ensure!(
                position
                    .as_u64()
                    .is_some_and(|i| i <= clip.effects.len() as u64),
                "pin.after_effects exceeds effect count or is not an integer"
            );
        }
        if let Some(loss) = pin.get("loss") {
            ensure!(
                matches!(loss.as_str(), Some("hold" | "hide" | "error")),
                "invalid pin loss policy"
            );
        }
        for field in ["min_confidence", "picture_blur"] {
            if let Some(value) = pin.get(field) {
                ensure!(
                    value.as_f64().is_some_and(|x| (0.0..=1.0).contains(&x)),
                    "pin.{field} must be in 0..1"
                );
            }
        }
        let path = pin.remove("path").context("missing pin.path")?;
        let path = local_track(self.base, path.as_str().context("expected a track path")?)?;
        let track = read_track(&path, &mut self.remaining)?;
        let mesh = track["model"] == "surface";
        ensure!(
            mesh || matches!(
                track["model"].as_str(),
                Some("translation" | "similarity" | "affine" | "homography")
            ),
            "invalid motion track model"
        );
        if mesh || pin.contains_key("clone") {
            ensure!(
                track["width"] == self.size[0] && track["height"] == self.size[1],
                "surface or clone track must match the project canvas"
            );
            ensure!(
                !pin.contains_key("surface"),
                "a surface or clone track cannot also specify corners"
            );
        }
        ensure!(
            !mesh || !pin.contains_key("clone"),
            "clone requires a planar track"
        );
        if let Some(plate) = pin.remove("plate") {
            ensure!(
                !pin.contains_key("rate") && !pin.contains_key("in"),
                "choose plate or rate"
            );
            let binding =
                serde_json::from_value(plate).context("expected a clip ID or {src, track}")?;
            let pictures = self.pictures(clip, binding, pin.contains_key("clone"))?;
            pin.insert("pictures".into(), json!(pictures));
        } else {
            ensure!(
                !pin.contains_key("picture_blur") && !pin.contains_key("clone"),
                "clone and picture_blur require a plate binding"
            );
            let fps = rate(pin.get("rate").context("missing tracking rate or plate")?)?;
            let start = pin.get("in").map(offset).transpose()?.unwrap_or((0, 1));
            pin.insert("rate".into(), rate_pair(fps)?);
            pin.insert("in".into(), json!(start));
        }
        pin.insert("project_rate".into(), rate_pair(self.fps)?);
        pin.insert("track".into(), track);
        Ok(Value::Object(pin))
    }

    fn pictures(&mut self, clip: &Clip, plate: Plate, clone: bool) -> Result<Vec<u32>> {
        ensure!(
            clip.duration <= PICTURE_LIMIT,
            "plate-bound pins support up to 100000 frames"
        );
        let end = clip
            .at
            .checked_add(clip.duration)
            .context("pin span overflow")?;
        let donor = if clone {
            let [w, h] = self.size;
            ensure!(
                clip.rect.is_none_or(|r| r == [0, 0, w as i32, h as i32]),
                "clone requires a full-frame movie"
            );
            Some(self.select(clip, clip.at, end, true)?)
        } else {
            None
        };
        // Document clips have already been ordered by track and then start.
        // A lane can span several cuts but may not have a gap or overlap.
        let mut out = Vec::with_capacity(clip.duration as usize);
        let mut cursor = clip.at;
        let clips = self.clips;
        for part in clips.iter().filter(|c| plate.selects(c)) {
            let lo = clip.at.max(part.at);
            let hi = end.min(
                part.at
                    .checked_add(part.duration)
                    .context("plate span overflow")?,
            );
            if lo >= hi {
                continue;
            }
            ensure!(lo == cursor, "expected exactly one plate at frame {cursor}");
            let (path, pictures) = self.select(part, lo, hi, false)?;
            if let Some((file, expected)) = &donor {
                let range = (lo - clip.at) as usize..(hi - clip.at) as usize;
                ensure!(
                    file == &path && expected[range] == pictures[..],
                    "clone must show the same movie pictures as the plate"
                );
            }
            out.extend(pictures);
            cursor = hi;
        }
        ensure!(cursor == end, "plate does not cover frame {cursor}");
        Ok(out)
    }

    fn select(
        &mut self,
        clip: &Clip,
        lo: u32,
        hi: u32,
        donor: bool,
    ) -> Result<(PathBuf, Vec<u32>)> {
        let file = self
            .sources
            .get(&clip.src)
            .filter(|asset| clip.video != Some(false) && asset.animated)
            .and_then(|asset| asset.visual.as_ref())
            .and_then(|v| v["plate"].as_str())
            .with_context(|| format!("{} must be an enabled movie clip", clip.id))?;
        let local = self.base.join(file);
        let path = local.canonicalize()?;
        let index = match self.movies.entry(path.clone()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(MovieIndex::probe(&local, self.fps)?),
        };
        ensure!(
            !donor || index.size == self.size,
            "clone movie must match the project canvas"
        );
        let mapping = Clock {
            first: clip.first,
            rate: [self.fps.numerator(), self.fps.denominator()],
            speed: clip
                .speed
                .as_ref()
                .map(fraction)
                .transpose()?
                .unwrap_or((1, 1)),
            pictures: clip.clock.as_deref() == Some("pictures"),
        };
        let ramp = clip
            .ramp
            .as_ref()
            .map(|spec| Ramp::new(spec.clone(), self.fps, clip.first, clip.duration))
            .transpose()?;
        let mut pictures = Vec::with_capacity((hi - lo) as usize);
        for frame in lo..hi {
            let delta = frame - clip.at;
            let ordinal = if mapping.pictures {
                u64::from(clip.first) + u64::from(delta)
            } else {
                let time = match &ramp {
                    Some(ramp) => ramp.time(delta)?,
                    None => mapping.time(delta)?,
                };
                index.ordinal(time.as_nanos())
            };
            ensure!(ordinal < index.starts.len() as u64, "picture outside movie");
            pictures.push(ordinal.try_into()?);
        }
        Ok((path, pictures))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn planar() -> Value {
        json!({
            "version":1,"model":"translation","width":960,"height":540,
            "from":0,"to":1,"roi":{"x":8,"y":8,"w":16,"h":16},
            "frames":[{"frame":0,"status":"tracked","matches":8,"inliers":8,
                "rms_px":0,"confidence":1,"center":{"x":16,"y":16},
                "motion":[[1,0,0],[0,1,0],[0,0,1]]}]
        })
    }

    fn project() -> Value {
        json!({
            "version":1,"size":[960,540],"rate":"30000/1001",
            "media":{"tile":{"type":"solid"}},
            "clips":[{"id":"graphic","at":0,"in":0,"duration":4,"src":"tile","track":2,
                "pin":{"path":"deck.track","rate":"48/2","in":"-2/4",
                       "loss":"hide","min_confidence":0.4,"after_effects":0,
                       "surface":{"corners":[[8,8],[24,8],[24,24],[8,24]],
                                  "offsets":[[1,2],[0,0],[0,0],[0,0]]}}}]
        })
    }

    #[test]
    fn direct_clock_embeds_track_and_keeps_authored_controls() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let doc = project();
        let file = dir.path().join("deck.track");
        fs::write(&file, serde_json::to_vec(&planar())?)?;
        let project = prepare_value(doc.clone(), &dir.path().join("edit.json"), false)?;
        fs::remove_file(file)?;
        let pin = &project.film["tracks"][0][0]["pin"];
        assert_eq!(pin["track"], planar());
        assert_eq!(pin["rate"], json!([24, 1]));
        assert_eq!(pin["in"], json!([-1, 2]));
        assert_eq!(pin["project_rate"], json!([30000, 1001]));
        for key in ["surface", "loss", "min_confidence", "after_effects"] {
            assert_eq!(pin[key], doc["clips"][0]["pin"][key]);
        }
        assert!(pin.get("path").is_none() && pin.get("pictures").is_none());
        Ok(())
    }

    #[test]
    fn authored_pins_cannot_inject_native_bindings_or_invalid_clocks() -> Result<()> {
        let dir = tempfile::tempdir()?;
        fs::write(
            dir.path().join("deck.track"),
            serde_json::to_vec(&planar())?,
        )?;
        for (key, value) in [
            ("path", json!("https://example.invalid/track")),
            ("track", planar()),
            ("pictures", json!([0])),
            ("project_rate", json!([1, 1])),
            ("after_effects", json!(1)),
            ("in", json!("1/0")),
            ("in", json!("1/1000001")),
            ("rate", json!(0)),
            ("plate", json!("graphic")),
            ("picture_blur", json!(0.3)),
            ("min_confidence", json!(-1)),
            ("loss", json!(null)),
        ] {
            let mut doc = project();
            doc["clips"][0]["pin"][key] = value;
            assert!(
                prepare_value(doc, &dir.path().join("edit.json"), false).is_err(),
                "{key}"
            );
        }
        Ok(())
    }

    #[test]
    fn surface_grid_remains_editable_without_an_external_path() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let points = json!([[10, 10], [260, 10], [10, 210], [260, 210]]);
        let mut row = json!({"frame":0,"status":"reference","reason":null,
            "matches":40,"inliers":40,"support":1,"min_area_ratio":1,
            "vertices":points,"confidence":[1,1,1,1]});
        let first = row.clone();
        row["frame"] = json!(1);
        row["status"] = json!("tracked");
        let track = json!({
            "version":1,"model":"surface","from":0,"to":2,"reference_frame":0,
            "width":960,"height":540,"frames":[first,row],
            "grid":{"cols":2,"rows":2,"coordinates":"pixel_centers_0_based",
                "order":"row_major_top_down","diagonal":"tl_br","reference":points}
        });
        fs::write(dir.path().join("mesh.track"), serde_json::to_vec(&track)?)?;
        let mut doc = project();
        doc["clips"][0]["pin"] = json!({"path":"mesh.track","rate":"24"});
        let path = dir.path().join("edit.json");
        let film = prepare_value(doc.clone(), &path, false)?.film;
        let pin = &film["tracks"][0][0]["pin"];
        assert_eq!(pin["track"], track);
        assert_eq!(pin["in"], json!([0, 1]));
        doc["size"] = json!([480, 270]);
        assert!(prepare_value(doc, &path, false).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires ffprobe"]
    fn plate_lane_follows_cuts_and_checks_the_clone_donor() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let movie = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/bloodshot/coupling.mp4");
        fs::copy(movie, dir.path().join("source.mp4"))?;
        fs::write(
            dir.path().join("deck.track"),
            serde_json::to_vec(&planar())?,
        )?;
        let clip = |id, at, first, duration, track| {
            json!({
                "id":id,"src":"movie","at":at,"duration":duration,"track":track,
                "in":first,"clock":"pictures","audio":false
            })
        };
        let mut doc = project();
        doc["media"] = json!({"movie":"source.mp4"});
        doc["clips"] = json!([
            clip("top", 2, 12, 4, 1),
            clip("b", 4, 14, 2, 0),
            clip("a", 0, 10, 4, 0)
        ]);
        doc["clips"][0]["pin"] = json!({"path":"deck.track","plate":{"src":"movie","track":0},
            "picture_blur":0.5,"clone":{"offset":[12,9],"smooth":1}});
        let path = dir.path().join("edit.json");
        let film = prepare_value(doc.clone(), &path, false)?.film;
        let pin = &film["tracks"][1][0]["pin"];
        assert_eq!(pin["pictures"], json!([12, 13, 14, 15]));
        assert_eq!(pin["clone"], doc["clips"][0]["pin"]["clone"]);
        assert!(pin.get("plate").is_none() && pin.get("rate").is_none() && pin.get("in").is_none());
        doc["clips"][1]["in"] = json!(13);
        assert!(prepare_value(doc, &path, false).is_err());
        Ok(())
    }
}
