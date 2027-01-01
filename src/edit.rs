//! Random-access picture editing and offline mixing of supplied stereo PCM.
//!
//! Tracks composite in insertion order, bottom to top. Adjacent clips cut
//! exactly at their shared boundary. Overlap on one track creates a linear
//! crossfade. Use separate tracks for simultaneous independent sources.
//!
//! ```
//! use ironshot::edit::{Clip, Track, Timeline};
//! use std::time::Duration;
//! let s = Duration::from_secs;
//! let mut picture = Track::default();
//! picture.push(Clip::new(0, s(0)..s(3)))?;
//! let mut next = Clip::new(1, s(2)..s(6));
//! next.remap = vec![(s(0), s(8)), (s(4), s(0))]; // reverse at double speed
//! picture.push(next)?;
//! let edit = Timeline { tracks: vec![picture] };
//! let layers = edit.tracks[0].samples(Duration::from_millis(2500)).collect::<Vec<_>>();
//! assert_eq!(layers[1].time, s(7));
//! assert_eq!(layers[1].opacity, 0.5);
//! # Ok::<(), ironshot::edit::EditError>(())
//! ```

use std::{ops::Range, time::Duration};

use glam::Vec3;
use thiserror::Error;

use crate::{FilmError, Frame, Lighting};

pub(crate) mod blend;
pub use blend::BlendMode;

const NS: u128 = 1_000_000_000;

#[derive(Debug, Error)]
pub enum EditError {
    #[error("clips require a positive duration and finite, nonnegative levels")]
    Clip,
    #[error("timeline and source positions must fit in 64-bit nanoseconds")]
    Time,
    #[error("remap keys must increase from time zero through the full clip duration")]
    Remap,
    #[error("clips must advance in time without nesting or triple overlaps")]
    Overlap,
    #[error("missing source {0}")]
    Source(usize),
    #[error("unknown picture blend mode {0:?}")]
    Blend(String),
    #[error("sample rates must be positive")]
    SampleRate,
    #[error("tempo must be positive and beat positions nonnegative")]
    Tempo,
    #[error(transparent)]
    Film(#[from] FilmError),
}

/// A shared absolute clock for picture cues and sample triggers.
/// Fractional beats are subdivisions. Each timestamp is computed directly
/// from beat zero, so rounding a sample never shifts any later event.
#[derive(Clone, Copy, Debug)]
pub struct BeatGrid {
    seconds_per_beat: f64,
    pub origin: Duration,
}

impl BeatGrid {
    pub fn new(bpm: f64) -> Result<Self, EditError> {
        let seconds_per_beat = 60. / bpm;
        if !seconds_per_beat.is_finite() || seconds_per_beat <= 0. {
            return Err(EditError::Tempo);
        }
        Ok(Self {
            seconds_per_beat,
            origin: Duration::ZERO,
        })
    }

    fn seconds(self, beat: f64) -> Result<f64, EditError> {
        if !beat.is_finite() || beat < 0. {
            return Err(EditError::Tempo);
        }
        Ok(self.seconds_per_beat * beat)
    }

    /// Animation timestamp for an absolute beat number.
    pub fn time(self, beat: f64) -> Result<Duration, EditError> {
        let dt = Duration::try_from_secs_f64(self.seconds(beat)?).map_err(|_| EditError::Time)?;
        self.origin.checked_add(dt).ok_or(EditError::Time)
    }

    /// Nearest sample boundary, rounded once at the destination rate.
    pub fn sample(self, beat: f64, rate: u32) -> Result<u64, EditError> {
        if rate == 0 {
            return Err(EditError::SampleRate);
        }
        let sample = ((self.origin.as_secs_f64() + self.seconds(beat)?) * f64::from(rate)).round();
        if sample >= u64::MAX as f64 {
            return Err(EditError::Time);
        }
        Ok(sample as u64)
    }

    /// Fraction through the current beat. Zero before the origin.
    pub fn phase(self, time: Duration) -> f64 {
        let position = time.saturating_sub(self.origin).as_secs_f64() / self.seconds_per_beat;
        if !position.is_finite() || self.time(position.round()).is_ok_and(|t| t == time) {
            0.
        } else {
            position.fract()
        }
    }
}

/// Independent linear ramps measured from the start and end of a clip.
#[derive(Debug, Default, Clone, Copy)]
pub struct Fades {
    pub fade_in: Duration,
    pub fade_out: Duration,
}

impl Fades {
    fn weight(self, elapsed: Duration, remaining: Duration) -> f32 {
        let ramp = |t: Duration, span: Duration| {
            if t >= span {
                1.0
            } else {
                t.div_duration_f64(span) as f32
            }
        };
        ramp(elapsed, self.fade_in) * ramp(remaining, self.fade_out)
    }
}

#[derive(Debug, Clone)]
pub struct Clip {
    /// Key passed to the frame provider and index into the PCM source slice.
    pub source: usize,
    /// Half-open interval on the output timeline.
    pub span: Range<Duration>,
    /// (Clip-local time, source time) pairs. Empty means normal playback from
    /// zero. Piecewise linear interpolation supports trims, holds and reversals.
    pub remap: Vec<(Duration, Duration)>,
    /// Set to zero for an audio-only clip.
    pub opacity: f32,
    /// How the picture combines with the tracks below it.
    pub blend: BlendMode,
    /// Linear amplitude multiplier. Set to zero for a silent picture.
    pub gain: f32,
    pub picture_fades: Fades,
    pub audio_fades: Fades,
}

impl Clip {
    pub fn new(source: usize, span: Range<Duration>) -> Self {
        Self {
            source,
            span,
            remap: Vec::new(),
            opacity: 1.0,
            blend: BlendMode::Normal,
            gain: 1.0,
            picture_fades: Fades::default(),
            audio_fades: Fades::default(),
        }
    }

    fn validate(&self) -> Result<(), EditError> {
        if self.span.is_empty()
            || !(0.0..=1.0).contains(&self.opacity)
            || !self.gain.is_finite()
            || self.gain < 0.0
        {
            return Err(EditError::Clip);
        }
        if self.span.end.as_nanos() > u64::MAX as u128
            || self
                .remap
                .iter()
                .any(|(_, s)| s.as_nanos() > u64::MAX as u128)
        {
            return Err(EditError::Time);
        }
        if !self.remap.is_empty()
            && (self.remap[0].0 != Duration::ZERO
                || self.remap.last().unwrap().0 != self.span.end - self.span.start
                || self.remap.windows(2).any(|w| w[0].0 >= w[1].0))
        {
            return Err(EditError::Remap);
        }
        Ok(())
    }

    // Carry the part below one nanosecond into PCM resampling. Video timestamps
    // floor once, independently of lookup order. All integer products fit u128.
    fn map(&self, local: Duration, fraction: f64) -> (Duration, f64) {
        if self.remap.is_empty() {
            return (local, fraction);
        }
        let next = self.remap.partition_point(|&(t, _)| t <= local);
        let (t0, a) = self.remap[next - 1];
        let (t1, b) = self.remap[next];
        let duration = (t1 - t0).as_nanos();
        let elapsed = (local - t0).as_nanos();
        let weighted = a.as_nanos() * (duration - elapsed) + b.as_nanos() * elapsed;
        let base = Duration::from_nanos((weighted / duration) as u64);
        let delta = (b.as_nanos() as i128 - a.as_nanos() as i128) as f64;
        (
            base,
            ((weighted % duration) as f64 + delta * fraction) / duration as f64,
        )
    }

    fn sample(&self, now: Duration, fraction: f64, weight: f32) -> Sample {
        let local = now - self.span.start;
        let remaining = self.span.end - now;
        let (time, sub_ns) = self.map(local, fraction);
        Sample {
            source: self.source,
            time,
            sub_ns,
            opacity: self.opacity * weight * self.picture_fades.weight(local, remaining),
            blend: self.blend,
            gain: self.gain * weight * self.audio_fades.weight(local, remaining),
        }
    }
}

/// An active source with its remapped timestamp and effective levels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    pub source: usize,
    pub time: Duration,
    pub opacity: f32,
    pub blend: BlendMode,
    pub gain: f32,
    pub(crate) sub_ns: f64,
}

/// Picture transition on the incoming clip. Audio continues to use the
/// overlap and gain envelope, independently of the picture effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    Cut,
    Dissolve,
    Wipe,
    Black,
}

#[derive(Debug, Clone, Default)]
pub struct Track {
    clips: Vec<Clip>,
    transitions: Vec<Option<(Transition, Duration)>>,
}

impl Track {
    pub fn clips(&self) -> &[Clip] {
        &self.clips
    }

    /// Append a clip in timeline order. At most two sources may overlap.
    pub fn push(&mut self, clip: Clip) -> Result<(), EditError> {
        self.insert(clip, None)
    }

    /// Give each of N overlapping output frames an interior transition
    /// weight, 1/(N+1) through N/(N+1). Adjacent clips remain a cut.
    pub fn push_with_transition(
        &mut self,
        clip: Clip,
        transition: Transition,
        rate: crate::animation::FrameRate,
    ) -> Result<(), EditError> {
        self.insert(clip, Some((transition, rate.time(1))))
    }

    fn insert(
        &mut self,
        clip: Clip,
        transition: Option<(Transition, Duration)>,
    ) -> Result<(), EditError> {
        clip.validate()?;
        let n = self.clips.len();
        if self.clips.last().is_some_and(|last| {
            clip.span.start <= last.span.start || clip.span.end <= last.span.end
        }) || n >= 2 && clip.span.start < self.clips[n - 2].span.end
        {
            return Err(EditError::Overlap);
        }
        self.clips.push(clip);
        self.transitions.push(transition);
        Ok(())
    }

    // A spatial wipe cannot be represented by a scalar opacity. Supply
    // unfaded overlap weights and apply the effect during compositing.
    fn picture(&self, time: Duration) -> ([Option<Sample>; 2], Option<(Transition, f32)>) {
        let next = self.clips.partition_point(|clip| clip.span.start <= time);
        if next >= 2
            && let Some((effect, step)) = self.transitions[next - 1]
        {
            let a = &self.clips[next - 2];
            let b = &self.clips[next - 1];
            if time < a.span.end {
                let second = Some(b.sample(time, 0., 1.));
                if effect == Transition::Cut {
                    return ([second, None], None);
                }
                let t = ((time - b.span.start) + step)
                    .div_duration_f64((a.span.end - b.span.start) + step)
                    as f32;
                return ([Some(a.sample(time, 0., 1.)), second], Some((effect, t)));
            }
        }
        (self.active(time, 0.), None)
    }

    /// Resolve a gap, one clip, or a dissolving pair in logarithmic time.
    pub fn samples(&self, time: Duration) -> impl Iterator<Item = Sample> {
        self.active(time, 0.0).into_iter().flatten()
    }

    /// As [`Self::samples`] with sub-nanosecond precision for PCM reads.
    /// The index is absolute, including when sampling a partial export.
    pub fn audio_samples(
        &self,
        index: u64,
        rate: u32,
    ) -> Result<impl Iterator<Item = Sample>, EditError> {
        if rate == 0 {
            return Err(EditError::SampleRate);
        }
        let clock = u128::from(index) * NS;
        let rate = u128::from(rate);
        let ns = clock / rate;
        let now = Duration::new((ns / NS) as u64, (ns % NS) as u32);
        let fraction = (clock % rate) as f64 / rate as f64;
        Ok(self.active(now, fraction).into_iter().flatten())
    }

    fn active(&self, time: Duration, fraction: f64) -> [Option<Sample>; 2] {
        let next = self.clips.partition_point(|clip| clip.span.start <= time);
        if next == 0 {
            return [None, None];
        }
        let current = &self.clips[next - 1];
        if time >= current.span.end {
            return [None, None];
        }
        if next >= 2 {
            let previous = &self.clips[next - 2];
            if time < previous.span.end {
                let elapsed = time - current.span.start;
                let overlap = previous.span.end - current.span.start;
                let t = elapsed.div_duration_f64(overlap) as f32;
                return [
                    Some(previous.sample(time, fraction, 1.0 - t)),
                    Some(current.sample(time, fraction, t)),
                ];
            }
        }
        [Some(current.sample(time, fraction, 1.0)), None]
    }
}

/// Borrowed, interleaved left/right sample frames. Values are linear amplitudes.
#[derive(Clone, Copy, Debug)]
pub struct Pcm<'a> {
    pub sample_rate: u32,
    pub samples: &'a [[f32; 2]],
}

impl Pcm<'_> {
    /// Read the interpolated stereo sample, including clip gain and fades.
    pub fn read(&self, sample: Sample) -> [f32; 2] {
        let position = (sample.time.as_nanos() as f64 + sample.sub_ns)
            * f64::from(self.sample_rate)
            / NS as f64;
        if position < 0.0 || position >= self.samples.len() as f64 {
            return [0.0; 2];
        }
        let i = position as usize;
        let a = self.samples[i];
        let b = self.samples.get(i + 1).copied().unwrap_or(a);
        let t = (position - i as f64) as f32;
        std::array::from_fn(|c| (a[c] * (1.0 - t) + b[c] * t) * sample.gain)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Timeline {
    pub tracks: Vec<Track>,
}

impl Timeline {
    pub fn duration(&self) -> Duration {
        self.tracks
            .iter()
            .filter_map(|t| t.clips.last().map(|c| c.span.end))
            .max()
            .unwrap_or_default()
    }

    /// Replace a stereo block starting at an absolute output sample index.
    /// Linear resampling follows picture speed, including pitch changes. Missing
    /// time outside a supplied buffer is silent. The sum is intentionally unclipped.
    pub fn mix_into(
        &self,
        sources: &[Pcm<'_>],
        sample_rate: u32,
        start: u64,
        out: &mut [[f32; 2]],
    ) -> Result<(), EditError> {
        if sample_rate == 0 || sources.iter().any(|s| s.sample_rate == 0) {
            return Err(EditError::SampleRate);
        }
        if !out.is_empty() && start.checked_add((out.len() - 1) as u64).is_none() {
            return Err(EditError::Time);
        }
        for (offset, dst) in out.iter_mut().enumerate() {
            *dst = [0.0; 2];
            for track in &self.tracks {
                for sample in track.audio_samples(start + offset as u64, sample_rate)? {
                    if sample.gain == 0.0 {
                        continue;
                    }
                    let source = sources
                        .get(sample.source)
                        .ok_or(EditError::Source(sample.source))?;
                    let [l, r] = source.read(sample);
                    dst[0] += l;
                    dst[1] += r;
                }
            }
        }
        Ok(())
    }

    /// Replace the destination with a stack of scene-linear frames. The provider
    /// receives source ID and remapped time, and may return a freshly rendered
    /// frame or a clone of a cached frame. A gap leaves a transparent image.
    pub fn composite(
        &self,
        time: Duration,
        out: &mut Frame,
        lighting: &Lighting,
        mut source: impl FnMut(usize, Duration) -> Option<Frame>,
    ) -> Result<(), EditError> {
        self.composite_grouped(
            time,
            out,
            lighting,
            |_| None,
            |_, _| None,
            |id, at, _| source(id, at),
        )
    }

    /// As in [`Self::composite`], with access to the accumulated tracks
    /// below the current one. Read linear RGB and the coverage byte.
    /// Both inputs to a transition see the same backdrop.
    /// Consecutive active layers with the same group ID are first composited
    /// against transparent black. The resolver supplies the finished image,
    /// blend mode and a single opacity for the whole group.
    pub fn composite_grouped(
        &self,
        time: Duration,
        out: &mut Frame,
        lighting: &Lighting,
        group: impl Fn(usize) -> Option<usize>,
        mut resolve: impl FnMut(usize, Frame) -> Option<(Frame, BlendMode, f32)>,
        mut source: impl FnMut(usize, Duration, &Frame) -> Option<Frame>,
    ) -> Result<(), EditError> {
        out.enable_linear();
        out.rgba.fill(0);
        out.linear.fill(Vec3::ZERO);
        out.ids.fill(0);
        out.faces.fill(0);
        out.depth.fill(f32::INFINITY);
        let mut isolated: Option<(usize, Frame)> = None;
        let mut close = |out: &mut Frame, (id, layer): (usize, Frame)| -> Result<(), EditError> {
            let (layer, blend, opacity) = resolve(id, layer).ok_or(EditError::Source(id))?;
            if layer.width != out.width || layer.height != out.height {
                return Err(FilmError::Size.into());
            }
            if layer.linear.is_empty() {
                return Err(FilmError::MissingLinear.into());
            }
            if !(0.0..=1.0).contains(&opacity) {
                return Err(EditError::Clip);
            }
            let sample = Sample {
                source: id,
                time,
                blend,
                opacity,
                gain: 1.,
                sub_ns: 0.,
            };
            blend::composite(out, (layer, sample), None, None);
            Ok(())
        };
        for track in &self.tracks {
            let (pair, transition) = track.picture(time);
            let mut visible = pair
                .into_iter()
                .flatten()
                .filter(|s| transition.is_some() || s.opacity > 0.0);
            let Some(first) = visible.next() else {
                continue;
            };
            let context = group(first.source);
            let second = visible.next();
            if second.is_some_and(|s| group(s.source) != context) {
                return Err(EditError::Overlap);
            }
            if isolated.as_ref().map(|(id, _)| *id) != context {
                if let Some(layer) = isolated.take() {
                    close(out, layer)?;
                }
                if let Some(id) = context {
                    let mut layer =
                        Frame::new(out.width(), out.height()).map_err(|_| FilmError::Size)?;
                    layer.enable_linear();
                    isolated = Some((id, layer));
                }
            }
            let out = isolated.as_mut().map_or(&mut *out, |(_, layer)| layer);
            let mut load = |s: Sample| {
                let f = source(s.source, s.time, out).ok_or(EditError::Source(s.source))?;
                if f.width != out.width || f.height != out.height {
                    return Err(FilmError::Size.into());
                }
                if f.linear.is_empty() {
                    return Err(FilmError::MissingLinear.into());
                }
                Ok::<_, EditError>((f, s))
            };
            let first = load(first)?;
            let second = second.map(load).transpose()?;
            blend::composite(out, first, second, transition);
        }
        if let Some(layer) = isolated {
            close(out, layer)?;
        }
        // Resolve the display transform once, after all linear blending.
        for (pixel, &rgb) in out.rgba.as_chunks_mut::<4>().0.iter_mut().zip(&out.linear) {
            if pixel[3] != 0 {
                pixel[..3].copy_from_slice(&lighting.rgba(rgb)[..3]);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ZERO: Duration = Duration::ZERO;

    #[test]
    fn fractional_beats_align_with_the_sample_clock_without_drift() {
        let mut grid = BeatGrid::new(123.).unwrap();
        grid.origin = Duration::from_millis(50);
        assert_eq!(grid.sample(123., 48_000).unwrap(), 2_882_400);
        assert_eq!(grid.phase(grid.time(42.).unwrap()), 0.);
        assert!((grid.phase(grid.time(3.75).unwrap()) - 0.75).abs() < 1e-8);
        assert_eq!(grid.phase(ZERO), 0.);
        assert!(BeatGrid::new(0.).is_err());
        assert!(grid.sample(-1., 48_000).is_err());
    }

    fn ms(t: u64) -> Duration {
        Duration::from_millis(t)
    }

    fn swatch(id: usize, _: Duration) -> Option<Frame> {
        let mut f = Frame::new(1, 1).ok()?;
        f.enable_linear();
        f.linear[0] = [Vec3::X, Vec3::Y, Vec3::Z][id];
        f.rgba[3] = 255;
        f.ids[0] = id as u32 + 1;
        f.faces[0] = id as u32 + 10;
        f.depth[0] = (id + 1) as f32 * 0.1;
        Some(f)
    }

    #[test]
    fn explicit_transitions_follow_output_frames_and_carry_picking() {
        let frame = |i: u64| ms(40 * i);
        let rate = crate::animation::FrameRate::new(25, 1).unwrap();
        let render = |effect, now| {
            let mut track = Track::default();
            track.push(Clip::new(0, ZERO..frame(6))).unwrap();
            track
                .push_with_transition(Clip::new(1, frame(3)..frame(10)), effect, rate)
                .unwrap();
            let edit = Timeline {
                tracks: vec![track],
            };
            let mut out = Frame::new(4, 2).unwrap();
            edit.composite(frame(now), &mut out, &Lighting::default(), |idx, _| {
                let mut f = Frame::new(4, 2).ok()?;
                f.enable_linear();
                f.linear.fill([Vec3::X, Vec3::Y][idx]);
                f.rgba.fill(255);
                f.ids.fill(idx as u32 + 1);
                f.faces.fill(idx as u32 + 5);
                f.depth.fill((idx + 1) as f32 / 4.);
                Some(f)
            })
            .unwrap();
            out
        };
        let wiped = render(Transition::Wipe, 3);
        assert_eq!(wiped.ids(), &[2, 1, 1, 1, 2, 1, 1, 1]);
        assert_eq!(wiped.faces()[0..2], [6, 5]);
        assert_eq!(wiped.depth()[0..2], [0.50, 0.25]);
        let dip = render(Transition::Black, 4);
        assert_eq!(dip.rgba[3], 255);
        assert_eq!(dip.linear[0], Vec3::ZERO);
        assert_eq!(dip.ids[0], 0);
        assert_eq!(
            render(Transition::Dissolve, 3).linear[0],
            Vec3::new(0.75, 0.25, 0.)
        );
        assert_eq!(
            render(Transition::Dissolve, 5).linear[0],
            Vec3::new(0.25, 0.75, 0.)
        );
        assert_eq!(render(Transition::Cut, 3).linear[0], Vec3::Y);
    }

    #[test]
    fn adjacent_cuts_are_half_open_and_remap_can_reverse_or_hold() {
        let mut track = Track::default();
        track.push(Clip::new(2, ms(10)..ms(20))).unwrap();
        let mut clip = Clip::new(7, ms(20)..ms(50));
        clip.remap = vec![
            (ZERO, ms(80)),
            (ms(10), ms(60)),
            (ms(20), ms(60)),
            (ms(30), ms(65)),
        ];
        track.push(clip).unwrap();
        let at = |n| {
            track
                .samples(ms(n))
                .map(|s| (s.source, s.time))
                .collect::<Vec<_>>()
        };
        assert!(at(0).is_empty());
        assert_eq!(at(19), [(2, ms(9))]);
        assert_eq!(at(20), [(7, ms(80))]);
        assert_eq!(at(25), [(7, ms(70))]);
        assert_eq!(at(36), [(7, ms(60))]);
        assert_eq!(at(42), [(7, ms(61))]);
        assert!(at(50).is_empty());
    }

    #[test]
    fn opaque_crossfade_is_linear_and_layer_fades_preserve_picks() {
        let mut track = Track::default();
        track.push(Clip::new(0, ZERO..ms(30))).unwrap();
        track.push(Clip::new(1, ms(10)..ms(40))).unwrap();
        let mut top = Track::default();
        let mut overlay = Clip::new(2, ms(20)..ms(40));
        overlay.picture_fades.fade_in = ms(10);
        overlay.audio_fades.fade_out = ms(10);
        assert_eq!(overlay.gain, 1.0);
        top.push(overlay).unwrap();
        let edit = Timeline {
            tracks: vec![track, top],
        };
        assert_eq!(edit.duration(), ms(40));
        let mut out = Frame::new(1, 1).unwrap();
        let mut render = |time| {
            edit.composite(ms(time), &mut out, &Lighting::default(), swatch)
                .unwrap();
            (out.linear[0], out.rgba[3], out.pick(0, 0))
        };
        let mid = render(20);
        assert_eq!(mid.0, Vec3::new(0.5, 0.5, 0.0));
        assert_eq!(mid.1, 255);
        assert_eq!(mid.2.unwrap().id, 2);
        let layered = render(25);
        assert!(layered.0.abs_diff_eq(Vec3::new(0.125, 0.375, 0.5), 0.003));
        assert_eq!(layered.2.unwrap().face, 12);
        assert_eq!(render(40), (Vec3::ZERO, 0, None));
        assert_eq!(render(20), mid);
        let fading = edit.tracks[1].samples(ms(35)).next().unwrap();
        assert_eq!((fading.gain, fading.opacity), (0.5, 1.0));
    }

    #[test]
    fn mix_reads_stereo_at_source_speed_and_cuts_to_silence() {
        let pcm = Pcm {
            sample_rate: 1000,
            samples: &[[0.1, 0.9], [0.3, 0.5], [0.7, 0.3], [0.9, 0.1]],
        };
        let mut track = Track::default();
        let mut clip = Clip::new(0, ms(1)..ms(5));
        clip.remap = vec![(ZERO, ms(3)), (ms(4), ms(1))];
        clip.gain = 0.5;
        track.push(clip).unwrap();
        let edit = Timeline {
            tracks: vec![track],
        };
        let mut out = [[1.0; 2]; 6];
        edit.mix_into(&[pcm], 1000, 0, &mut out).unwrap();
        assert_eq!(out[0], [0.0; 2]);
        assert_eq!(out[1], [0.45, 0.05]);
        assert!((out[2][0] - 0.4).abs() < 1e-6);
        assert!((out[2][1] - 0.1).abs() < 1e-6);
        assert_eq!(out[3], [0.35, 0.15]);
        assert_eq!(out[5], [0.0; 2]);
    }

    #[test]
    fn random_access_pcm_matches_contiguous_mix_at_fractional_sample_times() {
        let supplied = [[0.25, -0.5]; 960];
        let sources = [
            Pcm {
                sample_rate: 48_000,
                samples: &supplied,
            },
            Pcm {
                sample_rate: 44_100,
                samples: &[[0.75, 0.5]; 960],
            },
        ];
        let mut track = Track::default();
        track.push(Clip::new(0, ZERO..ms(15))).unwrap();
        track.push(Clip::new(1, ms(5)..ms(20))).unwrap();
        let mut extra = Track::default();
        let mut layer = Clip::new(1, ZERO..ms(20));
        layer.audio_fades.fade_in = ms(10);
        extra.push(layer).unwrap();
        let edit = Timeline {
            tracks: vec![track, extra],
        };
        let mut contiguous = [[0.0; 2]; 882];
        edit.mix_into(&sources, 44_100, 0, &mut contiguous).unwrap();
        assert_eq!(contiguous[441], [1.25, 0.5]);
        let mut blocks = [[0.0; 2]; 882];
        for range in [603..882, 0..127, 127..603] {
            edit.mix_into(&sources, 44_100, range.start as u64, &mut blocks[range])
                .unwrap();
        }
        assert_eq!(blocks, contiguous);
    }

    #[test]
    fn invalid_edits_do_not_change_the_track() {
        let mut track = Track::default();
        track.push(Clip::new(0, ZERO..ms(12))).unwrap();
        track.push(Clip::new(1, ms(10)..ms(20))).unwrap();
        assert!(track.push(Clip::new(2, ms(11)..ms(25))).is_err());
        assert!(track.push(Clip::new(2, ms(15)..ms(19))).is_err());
        let mut malformed = Clip::new(2, ms(20)..ms(21));
        malformed.remap = vec![(ZERO, ZERO), (ZERO, ms(2)), (ms(1), ms(4))];
        assert!(track.push(malformed).is_err());
        assert_eq!(track.clips().len(), 2);
    }
}
