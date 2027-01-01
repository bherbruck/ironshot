//! Stream paired frames without retaining decoded images between calls.
use super::{decode, frames, view};
use anyhow::{Context, Result, ensure};
use ironshot::qa::{Picture, TemporalHistory};
use serde_json::{Value, json};
use std::{
    cmp::Ordering::{self, Greater, Less},
    path::{Path, PathBuf},
};

type Problems = Vec<(u64, &'static str)>;

struct Metric {
    limit: Option<f64>,
    worse: Ordering,
    sum: f64,
    count: u64,
    worst: Option<(u64, f64)>,
}

impl Metric {
    fn new(limit: Option<f64>, worse: Ordering) -> Self {
        Self {
            limit,
            worse,
            sum: 0.,
            count: 0,
            worst: None,
        }
    }

    fn record(&mut self, id: u64, value: f64, label: &'static str, problems: &mut Problems) {
        self.sum += value;
        self.count += 1;
        let worse = |v: f64| value.partial_cmp(&v) == Some(self.worse);
        if self.worst.is_none_or(|(_, v)| worse(v)) {
            self.worst = Some((id, value));
        }
        if self.limit.is_some_and(worse) {
            problems.push((id, label));
        }
    }

    fn mean(&self) -> Option<f64> {
        (self.count > 0).then(|| self.sum / self.count as f64)
    }
}

pub(super) struct Comparison {
    files: Vec<(u64, PathBuf)>,
    history: TemporalHistory,
    mae: Metric,
    temporal: Metric,
    ssim: Metric,
}

impl Comparison {
    pub(super) fn open(
        directory: &Path,
        candidate: &[(u64, PathBuf)],
        looping: bool,
        max_mae: Option<f64>,
        max_temporal_mae: Option<f64>,
        min_ssim: Option<f64>,
    ) -> Result<Self> {
        ensure!(
            max_mae.is_none_or(|v| (0.0..=255.).contains(&v))
                && max_temporal_mae.is_none_or(|v| (0.0..=510.).contains(&v))
                && min_ssim.is_none_or(|v| (-1.0..=1.).contains(&v)),
            "invalid comparison threshold"
        );
        let files = frames(directory)?;
        ensure!(
            files.iter().map(|f| f.0).eq(candidate.iter().map(|f| f.0)),
            "sequence frame indices differ"
        );
        Ok(Self {
            files,
            history: TemporalHistory::new(looping),
            mae: Metric::new(max_mae, Greater),
            temporal: Metric::new(max_temporal_mae, Greater),
            ssim: Metric::new(min_ssim, Less),
        })
    }

    pub(super) fn frame(
        &mut self,
        index: usize,
        picture: Picture<'_>,
        record: &mut Value,
        problems: &mut Problems,
    ) -> Result<()> {
        let (id, path) = &self.files[index];
        let data = decode(path).with_context(|| format!("decoding {}", path.display()))?;
        let reference = view(&data)?;
        let diff = picture.compare(reference, None)?;
        let temporal = self.history.push(picture, reference)?;
        self.mae.record(*id, diff.mae, "mae", problems);
        self.ssim.record(*id, diff.block_ssim, "ssim", problems);
        if let Some(value) = temporal {
            self.temporal.record(*id, value, "temporal_mae", problems);
        }
        record["difference"] = json!(diff);
        record["temporal_mae"] = json!(temporal);
        Ok(())
    }

    pub(super) fn finish(mut self, problems: &mut Problems) -> Value {
        let seam = self.history.seam();
        if let Some(value) = seam {
            // Every transition, including the loop, is assigned to its destination.
            self.temporal
                .record(self.files[0].0, value, "seam_temporal_mae", problems);
        }
        json!({
            "mean_mae": self.mae.mean(),
            "max_mae": self.mae.worst.map(|(_, v)| v),
            "max_mae_frame": self.mae.worst.map(|(id, _)| id),
            "mean_temporal_mae": self.temporal.mean(),
            "max_temporal_mae": self.temporal.worst.map(|(_, v)| v),
            "max_temporal_mae_frame": self.temporal.worst.map(|(id, _)| id),
            "mean_block_ssim": self.ssim.mean(),
            "min_block_ssim": self.ssim.worst.map(|(_, v)| v),
            "min_block_ssim_frame": self.ssim.worst.map(|(id, _)| id),
            "seam_temporal_mae": seam,
        })
    }
}
