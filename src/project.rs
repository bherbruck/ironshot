//! Frame-indexed assembly edits with camera and lens motion per layer.
pub(crate) mod masks;
mod motion;
use super::filter::NativeFilter;
use super::{Args, Backend, Finish, Set, Shot, ShotOptions, plate, setup};
use anyhow::{Context, Result, ensure};
use ironshot::{
    Camera, Frame, Lighting, ToneMap,
    animation::FrameRate,
    demo,
    edit::{Clip, Fades, Timeline, Track},
};
pub(crate) use motion::Demo;
use motion::{CameraKey, CameraSpace, Transition};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Project {
    #[serde(default)]
    events: std::collections::BTreeMap<String, EventList>,
    #[serde(default)]
    groups: std::collections::BTreeMap<String, plate::groups::Group>,
    group_canvas: Option<[u32; 2]>,
    #[serde(default)]
    luts: std::collections::BTreeMap<String, PathBuf>,
    #[serde(default)]
    compositions: std::collections::BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    frame_locked: bool,
    fps: Option<u32>,
    rate: Option<[u32; 2]>,
    #[serde(default)]
    sound: Vec<Vec<super::sound::Strip>>,
    mix: Option<super::sound::Mix>,
    tracks: Vec<Vec<Spec>>,
    tone_map: Option<Grade>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EventList {
    frame_origin: i32,
    events: serde_json::Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EventSource {
    media: String,
    clip: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Grade {
    Clip,
    Agx,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Landmark {
    point: [f32; 3],
    /// Normalized top-left coordinates at the two ends of the shot.
    uv: [[f32; 2]; 2],
}

// Omission inherits a setting. Explicit null is not a numeric override.
fn present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(input).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    event_source: Option<EventSource>,
    matte_source: Option<String>,
    #[serde(default)]
    matte_visible: bool,
    track_matte: Option<masks::Mask>,
    parent: Option<String>,
    generator: Option<serde_json::Value>,
    demo: Option<Demo>,
    transition: Option<Transition>,
    #[serde(default)]
    camera_keys: Vec<CameraKey>,
    #[serde(default)]
    camera_space: CameraSpace,
    #[serde(default)]
    turntable: bool,
    #[serde(default)]
    ground: bool,
    #[serde(default)]
    pins: Vec<Landmark>,
    start: u32,
    end: u32,
    input: Option<PathBuf>,
    plate: Option<PathBuf>,
    #[serde(default)]
    relight: plate::Adjustments,
    matte: Option<plate::Selection>,
    exr_pass: Option<String>,
    plate_fps: Option<u32>,
    plate_rate: Option<[u32; 2]>,
    plate_keys: Option<Vec<(u32, f64)>>,
    plate_rect: Option<[f32; 4]>,
    plate_files: Option<Vec<PathBuf>>,
    solid: Option<[f32; 4]>,
    composition: Option<String>,
    plate_clock: Option<plate::Clock>,
    plate_ramp: Option<serde_json::Value>,
    plate_canvas: Option<[u32; 2]>,
    pin: Option<serde_json::Value>,
    transform: Option<plate::Transform>,
    fit_align: Option<plate::FitAlign>,
    blend: Option<String>,
    #[serde(default)]
    effects: Vec<serde_json::Value>,
    plate_exposure: Option<f32>,
    first: Option<u32>,
    offset: Option<f64>,
    fit: Option<plate::Fit>,
    scale: Option<f32>,
    position: Option<[f32; 2]>,
    clip: Option<usize>,
    gltf_scene: Option<usize>,
    gltf_variant: Option<usize>,
    gltf_camera: Option<usize>,
    studio: Option<Set>,
    spread: Option<f32>,
    light_shape: Option<super::LightShape>,
    #[serde(default, deserialize_with = "present")]
    caustics: Option<u32>,
    #[serde(default, deserialize_with = "present")]
    caustic_radius: Option<f32>,
    #[serde(default, deserialize_with = "present")]
    denoise: Option<bool>,
    material: Option<Finish>,
    #[serde(default)]
    orbit: [f32; 2],
    #[serde(default)]
    pitch: [f32; 2],
    zoom: Option<[f32; 2]>,
    #[serde(default)]
    transparent: bool,
    #[serde(default)]
    z_up: bool,
    #[serde(default)]
    fade_in: u32,
    #[serde(default)]
    fade_out: u32,
    opacity: Option<f32>,
    /// Pairs of [local frame, normalized source pose].
    #[serde(default)]
    keys: Vec<(u32, f64)>,
}

enum Source {
    Scene(Box<SceneSource>),
    Plate(Box<plate::Plate>),
}

struct SceneSource {
    shot: Shot,
    options: ShotOptions,
    pitch_offset: f32,
    custom_aperture: bool,
    spec: Spec,
    zoom: [f32; 2],
    duration: Duration,
}

pub(super) struct Edit {
    masks: masks::Masks,
    groups: plate::groups::Groups,
    parents: Vec<Option<usize>>,
    pub rate: FrameRate,
    pub sound: Vec<Vec<super::sound::Strip>>,
    pub mix: Option<super::sound::Mix>,
    timeline: Timeline,
    sources: Vec<Source>,
    active_plates: Vec<usize>,
    denoiser: Option<NativeFilter>,
    pub lighting: Lighting,
    pub end: u32,
    frame_locked: bool,
}

impl Edit {
    pub fn load(
        path: &Path,
        args: &Args,
        aspect: f32,
        explicit_fps: bool,
        film: serde_json::Value,
    ) -> Result<Self> {
        let file: Project = serde_json::from_value(film)
            .with_context(|| format!("parsing project {}", path.display()))?;
        for (name, list) in &file.events {
            crate::bloodshot::identifier(name)?;
            ironshot::events::validate(&list.events, None).with_context(|| {
                format!("events for {name} at source origin {}", list.frame_origin)
            })?;
        }
        ensure!(
            file.fps.is_none() || file.rate.is_none(),
            "choose either fps or rate"
        );
        let [n, d] = file.rate.unwrap_or([file.fps.unwrap_or(args.fps), 1]);
        let project_rate = FrameRate::new(n, d).context("invalid project fps or rate")?;
        let rate = if explicit_fps {
            args.rate()?
        } else {
            project_rate
        };
        let children = plate::Child::load_all(path, args, file.compositions)?;
        let mut settings = args.clone();
        settings.edit_rate = Some(rate);
        let args = &settings;
        let mut timeline = Timeline::default();
        let mut sources = Vec::new();
        let mut parents = Vec::new();
        let mut masks = masks::Masks::default();
        let mut spans = Vec::new();
        let groups = plate::groups::Groups::build(file.groups, file.group_canvas)?;
        let luts = plate::load_luts(path.parent().unwrap_or(Path::new(".")), file.luts)?;
        let mut end = 0;
        for clips in file.tracks {
            let mut track = Track::default();
            let mut previous_end = 0;
            for mut s in clips {
                if let Some(source) = &s.event_source {
                    crate::bloodshot::identifier(&source.clip)?;
                    ensure!(
                        file.events.contains_key(&source.media),
                        "unknown event source {}",
                        source.media
                    );
                }
                ensure!(
                    s.start < s.end && s.end <= 1_000_000,
                    "invalid start or end at shot {}",
                    sources.len()
                );
                ensure!(
                    matches!(s.pins.len(), 0 | 1 | 4..),
                    "use one pin for pan or at least four for perspective tracking"
                );
                end = end.max(s.end);
                let mut clip = Clip::new(
                    sources.len(),
                    rate.time(s.start.into())..rate.time(s.end.into()),
                );
                clip.opacity = s.opacity.unwrap_or(1.);
                if let Some(blend) = &s.blend {
                    clip.blend = blend.parse()?;
                }
                clip.picture_fades = Fades {
                    fade_in: rate.time(s.fade_in.into()),
                    fade_out: rate.time(s.fade_out.into()),
                };
                let duration = clip.span.end - clip.span.start;
                for &(i, phase) in &s.keys {
                    ensure!(
                        i <= s.end - s.start && (0.0..=1.0).contains(&phase),
                        "invalid remap key in shot {}",
                        sources.len()
                    );
                    let offset = rate.time((s.start + i).into()) - clip.span.start;
                    clip.remap.push((offset, duration.mul_f64(phase)));
                }
                let mut source_span = duration;
                if let Some(keys) = &s.plate_keys {
                    ensure!(s.keys.is_empty() && keys.len() >= 2, "invalid plate_keys");
                    for &(i, secs) in keys {
                        ensure!(
                            i <= s.end - s.start && (0.0..=1_000_000.).contains(&secs),
                            "invalid source key in shot {}",
                            sources.len()
                        );
                        let time = Duration::from_secs_f64(secs);
                        source_span = source_span.max(time + rate.time(1));
                        clip.remap
                            .push((rate.time((s.start + i).into()) - clip.span.start, time));
                    }
                }
                let parent = groups.id(s.parent.as_deref())?;
                let visible = masks.bind(
                    &mut clip,
                    s.matte_source.take(),
                    s.matte_visible,
                    s.track_matte.take(),
                    groups.owner(parent),
                )?;
                if let Some(effect) = s.transition {
                    ensure!(
                        matches!(effect, Transition::Cut) == (s.start >= previous_end),
                        "use cut for separate shots and overlap for wipe, dissolve or black"
                    );
                    track.push_with_transition(clip, effect.into(), rate)
                } else {
                    track.push(clip)
                }
                .with_context(|| format!("shot {}", sources.len()))?;
                previous_end = s.end;
                let base = path.parent().unwrap_or(Path::new("."));

                parents.push(parent);
                if visible {
                    spans.push((s.start, s.end, timeline.tracks.len(), groups.owner(parent)));
                }
                sources.push(
                    Source::new(s, base, args, aspect, source_span, &children, &luts)
                        .with_context(|| format!("preparing shot {}", sources.len()))?,
                );
            }
            timeline.tracks.push(track);
        }
        ensure!(!sources.is_empty(), "project has no clips");
        let mut lighting = sources
            .iter()
            .find_map(|source| match source {
                Source::Scene(scene) => Some(scene.shot.scene.lighting.clone()),
                Source::Plate(_) => None,
            })
            .unwrap_or_else(|| Lighting {
                exposure: args.exposure.unwrap_or(0.),
                ..Default::default()
            });
        // A plate-only project should round-trip sRGB bytes by default.
        // The same grade applies to the whole stack, regardless of order.
        lighting.tone_map = match file.tone_map {
            Some(Grade::Clip) => ToneMap::Clip,
            Some(Grade::Agx) => ToneMap::AgX,
            None if sources.iter().any(|s| matches!(s, Source::Plate(_))) => ToneMap::Clip,
            None => lighting.tone_map,
        };
        masks.check()?;
        plate::groups::validate_order(&spans)?;
        ensure!(args.at < end, "requested frame is outside the project");
        Ok(Self {
            rate,
            masks,
            sound: file.sound,
            mix: file.mix,
            timeline,
            groups,
            parents,
            frame_locked: file.frame_locked,
            sources,
            active_plates: vec![],
            lighting,
            end,
            denoiser: (!args.cycles)
                .then(|| NativeFilter::new(args))
                .transpose()?,
        })
    }

    pub fn render(
        &mut self,
        renderer: &mut Backend,
        time: Duration,
        index: u64,
        target: &mut Frame,
        seed: u32,
    ) -> Result<()> {
        let mut failure = None;
        let previous = std::mem::take(&mut self.active_plates);
        let (width, height) = (target.width(), target.height());
        let frame = self.rate.sample_frame(index, time);
        let mut coverage = std::collections::BTreeMap::new();
        let (now, source_frame) = if self.frame_locked {
            (self.rate.time(index), index as f64)
        } else {
            (time, frame)
        };
        let status = self.timeline.composite_grouped(
            now,
            target,
            &self.lighting,
            |idx| self.groups.owner(self.parents[idx]),
            |id, layer| self.groups.finish(id, frame, layer),
            |idx, position, backdrop| {
                let result = match &mut self.sources[idx] {
                    Source::Scene(scene) => scene.render(
                        renderer,
                        scene.phase(position, source_frame),
                        frame,
                        [width, height],
                        seed,
                        self.denoiser.as_mut(),
                    ),
                    Source::Plate(plate) => {
                        self.active_plates.push(idx);
                        plate.render(
                            renderer,
                            index,
                            position,
                            frame,
                            backdrop,
                            self.groups.inner(self.parents[idx], frame, [width, height]),
                        )
                    }
                };
                let result = result.and_then(|image| {
                    self.masks
                        .apply(idx, image, now, &mut coverage, |source, at| {
                            let Source::Plate(plate) = &mut self.sources[source] else {
                                anyhow::bail!("expected plate matte")
                            };
                            self.active_plates.push(source);
                            plate.render(
                                renderer,
                                index,
                                at,
                                frame,
                                backdrop,
                                self.groups
                                    .inner(self.parents[source], frame, [width, height]),
                            )
                        })
                });
                match result {
                    Ok(frame) => Some(frame),
                    Err(e) => {
                        failure = Some(e.context(format!("rendering shot {idx}")));
                        None
                    }
                }
            },
        );
        // Keep one cached frame per visible plate only. Closing the stream
        // also reaps its decoder process when playback crosses a cut.
        for idx in previous {
            if !self.active_plates.contains(&idx)
                && let Source::Plate(plate) = &mut self.sources[idx]
            {
                plate.release();
            }
        }
        if let Some(e) = failure {
            return Err(e);
        }
        Ok(status?)
    }
}

impl Source {
    fn new(
        s: Spec,
        base: &Path,
        args: &Args,
        aspect: f32,
        duration: Duration,
        children: &plate::Children,
        luts: &plate::Luts,
    ) -> Result<Self> {
        if s.generator.is_some()
            || s.composition.is_some()
            || s.plate.is_some()
            || s.solid.is_some()
            || s.plate_files.is_some()
        {
            ensure!(
                [
                    s.generator.is_some(),
                    s.plate.is_some(),
                    s.solid.is_some(),
                    s.plate_files.is_some(),
                    s.composition.is_some()
                ]
                .into_iter()
                .filter(|&x| x)
                .count()
                    == 1,
                "choose one plate source"
            );
            ensure!(
                s.caustics.is_none() && s.caustic_radius.is_none(),
                "caustics and caustic_radius are only valid on 3D shots"
            );
            ensure!(s.denoise.is_none(), "denoise is only valid on 3D shots");
            let files = s
                .plate_files
                .map(|paths| paths.iter().map(|p| base.join(p)).collect::<Vec<_>>());
            let path = match &files {
                Some(files) => files.first().context("empty plate_files")?.clone(),
                None => base.join(s.plate.as_deref().unwrap_or(Path::new("solid.png"))),
            };
            ensure!(
                s.plate_rate.is_none() || s.plate_fps.is_none(),
                "choose plate_rate or plate_fps"
            );
            ensure!(
                s.input.is_none()
                    && s.camera_keys.is_empty()
                    && !s.ground
                    && !s.turntable
                    && s.demo.is_none()
                    && s.clip.is_none()
                    && s.gltf_camera.is_none()
                    && s.gltf_scene.is_none()
                    && s.gltf_variant.is_none()
                    && s.material.is_none()
                    && s.studio.is_none()
                    && s.light_shape.is_none()
                    && s.spread.is_none()
                    && s.pins.is_empty()
                    && !s.z_up
                    && s.zoom.is_none()
                    && s.pitch == [0.; 2]
                    && s.orbit == [0.; 2],
                "plate clips cannot also specify a 3D input or camera controls"
            );
            ensure!(
                s.plate_clock.is_none()
                    || (s.keys.is_empty() && s.plate_keys.is_none() && s.offset.is_none()),
                "plate_clock replaces remap keys and offset"
            );
            let child = s
                .composition
                .as_ref()
                .map(|name| {
                    children
                        .get(name)
                        .cloned()
                        .with_context(|| format!("unknown composition {name}"))
                })
                .transpose()?;
            let settings = plate::Settings {
                generator: s
                    .generator
                    .map(|spec| plate::Generator::new(spec, base))
                    .transpose()?,
                luts: luts.clone(),
                child,
                transform: s.transform,
                fit_align: s.fit_align,
                canvas: s.plate_canvas,
                pin: s.pin,
                clock: s.plate_clock,
                ramp: s.plate_ramp,
                effects: s.effects,
                span: s.start..s.end,
                relight: s.relight,
                matte: s.matte,
                exr_pass: s.exr_pass,
                rate: match s.plate_rate.or(s.plate_fps.map(|x| [x, 1])) {
                    Some([n, d]) => FrameRate::new(n, d)?,
                    None => args.rate()?,
                },
                rect: s.plate_rect,
                files,
                solid: s.solid,
                exposure: s.plate_exposure.unwrap_or(0.),
                first: s.first.unwrap_or(0),
                offset: s.offset.unwrap_or(0.),
                fit: s.fit.unwrap_or_default(),
                scale: s.scale.unwrap_or(1.),
                position: s.position.unwrap_or([0.5; 2]),
            };
            return Ok(Self::Plate(Box::new(plate::Plate::new(
                path, settings, duration,
            )?)));
        }
        ensure!(
            s.plate_fps.is_none()
                && s.plate_clock.is_none()
                && s.plate_canvas.is_none()
                && s.pin.is_none()
                && s.effects.is_empty()
                && s.transform.is_none()
                && s.fit_align.is_none()
                && s.plate_rate.is_none()
                && s.plate_keys.is_none()
                && s.plate_rect.is_none()
                && s.plate_exposure.is_none()
                && s.relight.is_empty()
                && s.matte.is_none()
                && s.exr_pass.is_none()
                && s.first.is_none()
                && s.offset.is_none()
                && s.fit.is_none()
                && s.scale.is_none()
                && s.position.is_none(),
            "plate controls require a plate path"
        );
        let mut local = args.clone();
        ensure!(
            s.demo.is_none() || s.input.is_none(),
            "choose either a built-in demo or a model"
        );
        motion::validate(&s.camera_keys, s.end - s.start)?;
        local.ground |= s.ground;
        local.input = s.input.as_ref().map(|p| base.join(p));
        local.clip = s.clip;
        local.gltf_camera = s.gltf_camera;
        local.gltf_scene = s.gltf_scene;
        local.gltf_variant = s.gltf_variant;
        ensure!(
            (s.gltf_camera.is_none() && s.gltf_scene.is_none() && s.gltf_variant.is_none())
                || local.input.is_some(),
            "glTF selection requires a model path"
        );
        ensure!(
            s.gltf_camera.is_none() || (!s.z_up && !args.ortho),
            "authored glTF cameras require Y-up and their own projection"
        );
        ensure!(
            s.clip.is_none() || (local.input.is_some() && !s.z_up),
            "clip requires a Y-up glTF source"
        );
        local.z_up = s.z_up;
        local.material = s.material.or(args.material);
        local.studio = s.studio.or(args.studio);
        local.spread = s.spread.or(args.spread);
        local.light_shape = s.light_shape.or(args.light_shape);
        let zoom = s.zoom.unwrap_or([1.; 2]);
        ensure!(
            zoom.iter().all(|z| (0.01..=100.).contains(z)),
            "shot zoom should be in 0.01..100"
        );
        local.transparent |= s.transparent;
        // Exported WebGPU shots may also be opened as raster previews.
        if let Some(enabled) = s.denoise {
            local.denoise = enabled && (args.trace > 0 || args.cycles);
        }
        // A budget replaces the whole CLI photon configuration. An omitted
        // radius uses automatic sizing for the shot's own scene and budget.
        if s.caustics.is_some() || s.caustic_radius.is_some() {
            local.caustics = s.caustics;
            local.caustic_radius = s.caustic_radius;
        }
        let options = ShotOptions::new(&local)?;

        let mut shot = setup(&local, aspect, s.demo)?;
        if !s.camera_keys.is_empty()
            && s.input.is_none()
            && matches!(s.demo, None | Some(Demo::Bearing))
        {
            shot.base = ironshot::camera::bearing_view(aspect);
        }
        Ok(Self::Scene(Box::new(SceneSource {
            shot,
            options,
            pitch_offset: local.pitch.to_radians(),
            custom_aperture: local.aperture.is_some(),
            spec: s,
            zoom,
            duration,
        })))
    }
}

impl Spec {
    // Match FilmTimeline.phase in the viewer. Converting through nanosecond
    // timestamps first can place a frame just before its glTF STEP key.
    // Clip validation guarantees keys span the entire local frame range.
    fn motion_phase(&self, source_frame: f64) -> f64 {
        let length = f64::from(self.end - self.start);
        let frame = (source_frame - f64::from(self.start)).clamp(0., length);
        if self.keys.is_empty() {
            return frame / length;
        }
        let next = self.keys.partition_point(|&(i, _)| f64::from(i) <= frame);
        let (i, a) = self.keys[next - 1];
        let Some(&(j, b)) = self.keys.get(next) else {
            return a;
        };
        a + (b - a) * (frame - f64::from(i)) / f64::from(j - i)
    }
}

impl SceneSource {
    fn phase(&self, position: Duration, source_frame: f64) -> f64 {
        if self.shot.motion.is_some() {
            self.spec.motion_phase(source_frame)
        } else {
            f64::from(position.div_duration_f32(self.duration).clamp(0., 1.))
        }
    }

    fn pose(&mut self, phase: f64, output_frame: f64, size: [u32; 2]) -> Result<Camera> {
        let t = phase as f32;
        let interp = |[a, b]: [f32; 2]| a + (b - a) * t;
        let mut camera = self.shot.base;
        if let Some(clip) = &self.shot.motion {
            let seconds = super::clip_seconds(phase, clip.duration());
            clip.try_pose(&mut self.shot.scene, seconds)?;
            if let Some(index) = self.spec.gltf_camera {
                camera = clip.camera_at(index, seconds)?;
                camera.lens_radius = self.shot.base.lens_radius;
                camera.focus_distance = self.shot.base.focus_distance;
            }
        } else if matches!(self.spec.demo, Some(Demo::Planetary)) {
            ironshot::planetary::animate(&mut self.shot.scene, t);
        } else if matches!(self.spec.demo, Some(Demo::Celadon)) {
            camera = ironshot::celadon::Settings::default()
                .camera(t)
                .orbit(0., self.pitch_offset);
            camera.projection = self.shot.base.projection;
            if self.custom_aperture {
                camera.lens_radius = self.shot.base.lens_radius;
                camera.focus_distance = self.shot.base.focus_distance;
            }
        } else if self.spec.input.is_none() {
            demo::animate(&mut self.shot.scene, t);
        }
        if self.spec.turntable {
            camera = camera.orbit(std::f32::consts::TAU * t.rem_euclid(1.), 0.);
        }
        let frame = output_frame - f64::from(self.spec.start);
        if let Some(key) = motion::sample(&self.spec.camera_keys, frame) {
            camera = key.apply(
                camera,
                size[0] as f32 / size[1] as f32,
                self.spec.camera_space,
            );
        } else {
            let yaw = interp(self.spec.orbit);
            let pitch = interp(self.spec.pitch);
            if self.spec.gltf_camera.is_none() || yaw != 0. || pitch != 0. {
                camera = camera.orbit(yaw.to_radians(), pitch.to_radians());
            }
            camera.projection = camera.projection.zoomed(interp(self.zoom));
        }
        if !self.spec.pins.is_empty() {
            use ironshot::{
                glam::Vec2,
                tracking::{Pin, solve},
            };
            let pins: Vec<_> = self
                .spec
                .pins
                .iter()
                .map(|p| Pin {
                    point: p.point.into(),
                    uv: Vec2::from(p.uv[0]).lerp(p.uv[1].into(), t),
                })
                .collect();
            camera = if let [pin] = pins.as_slice() {
                camera
                    .pin_subject(pin.point, size[0] as f32 / size[1] as f32, pin.uv)
                    .context("subject pin is behind the camera")?
            } else {
                solve(camera,size,&pins).context("camera solve needs a perspective lens and four agreeing non-collinear points")?.camera
            };
        }
        ensure!(camera.is_valid(), "invalid animated camera");
        Ok(camera)
    }

    fn render(
        &mut self,
        renderer: &mut Backend,
        phase: f64,
        output_frame: f64,
        [w, h]: [u32; 2],
        seed: u32,
        denoiser: Option<&mut NativeFilter>,
    ) -> Result<Frame> {
        let mut frame = Frame::new(w, h)?;
        frame.enable_linear();
        let camera = self.pose(phase, output_frame, [w, h])?;
        let scene = &self.shot.scene;
        scene.validate()?;
        renderer.render(
            scene,
            &camera,
            &mut frame,
            seed,
            &super::Capture::Beauty,
            self.options,
        )?;
        if self.options.denoise
            && let Some(filter) = denoiser
        {
            filter.apply(&mut frame, scene, &camera, false)?
        }
        Ok(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gltf_step_timing_preserves_offset_reverse_hold_and_shutter_frames() {
        let mut spec: Spec = serde_json::from_str(r#"{"start":37,"end":181,"clip":0}"#).unwrap();
        let seconds = |spec: &Spec, frame| crate::clip_seconds(spec.motion_phase(frame), 6.);
        for i in 0..144 {
            assert_eq!(seconds(&spec, 37. + f64::from(i)), i as f32 / 24.);
        }
        spec.keys = vec![(0, 1.), (72, 0.), (90, 0.), (144, 1.)];
        assert_eq!(seconds(&spec, 37.), 6.);
        assert_eq!(seconds(&spec, 103.5), 11. / 24.);
        assert_eq!(seconds(&spec, 109.), 0.);
        assert_eq!(seconds(&spec, 126.75), 0.);
        assert_eq!(seconds(&spec, 154.), 3.);
        assert_eq!(seconds(&spec, 181.), 6.);
    }
}
