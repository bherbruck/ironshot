//! Frame-indexed assembly edits with camera and lens motion per layer.
use super::{Args, Backend, Finish, Set, Shot, plate, setup};
use anyhow::{Context, Result, ensure};
use ironshot::{
    Camera, Frame, Lighting, ToneMap,
    animation::FrameRate,
    demo,
    denoise::Denoiser,
    edit::{Clip, Fades, Timeline, Track},
};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Project {
    #[serde(default)]
    sound: Vec<Vec<super::sound::Strip>>,
    tracks: Vec<Vec<Spec>>,
    tone_map: Option<Grade>,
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    #[serde(default)]
    pins: Vec<Landmark>,
    start: u32,
    end: u32,
    input: Option<PathBuf>,
    plate: Option<PathBuf>,
    exr_pass: Option<String>,
    plate_fps: Option<u32>,
    first: Option<u32>,
    offset: Option<f64>,
    fit: Option<plate::Fit>,
    scale: Option<f32>,
    position: Option<[f32; 2]>,
    clip: Option<usize>,
    gltf_scene: Option<usize>,
    gltf_camera: Option<usize>,
    studio: Option<Set>,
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
    spec: Spec,
    zoom: [f32; 2],
    duration: Duration,
}

pub(super) struct Edit {
    pub sound: Vec<Vec<super::sound::Strip>>,
    timeline: Timeline,
    sources: Vec<Source>,
    active_plates: Vec<usize>,
    denoiser: Option<Denoiser>,
    pub lighting: Lighting,
    pub end: u32,
}

impl Edit {
    pub fn load(path: &Path, args: &Args, aspect: f32) -> Result<Self> {
        let file: Project = if args.overrides.is_empty() {
            serde_json::from_slice(&std::fs::read(path)?)
        } else {
            serde_json::from_value(super::batch::project(path, &args.overrides)?)
        }
        .with_context(|| format!("parsing project {}", path.display()))?;
        let rate = FrameRate::new(args.fps, 1)?;
        let mut timeline = Timeline::default();
        let mut sources = Vec::new();
        let mut end = 0;
        for clips in file.tracks {
            let mut track = Track::default();
            for s in clips {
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
                track
                    .push(clip)
                    .with_context(|| format!("shot {}", sources.len()))?;
                let base = path.parent().unwrap_or(Path::new("."));
                sources.push(
                    Source::new(s, base, args, aspect, duration)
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
        ensure!(args.at < end, "requested frame is outside the project");
        Ok(Self {
            sound: file.sound,
            timeline,
            sources,
            active_plates: vec![],
            lighting,
            end,
            denoiser: (args.denoise && !args.cycles).then(Denoiser::default),
        })
    }

    pub fn render(
        &mut self,
        renderer: &mut Backend,
        time: Duration,
        target: &mut Frame,
        seed: u32,
    ) -> Result<()> {
        let mut failure = None;
        let previous = std::mem::take(&mut self.active_plates);
        let (width, height) = (target.width(), target.height());
        let status = self
            .timeline
            .composite(time, target, &self.lighting, |idx, position| {
                let result = match &mut self.sources[idx] {
                    Source::Scene(scene) => scene.render(
                        renderer,
                        position,
                        [width, height],
                        seed,
                        self.denoiser.as_mut(),
                    ),
                    Source::Plate(plate) => {
                        self.active_plates.push(idx);
                        plate.render(position, [width, height])
                    }
                };
                match result {
                    Ok(frame) => Some(frame),
                    Err(e) => {
                        failure = Some(e.context(format!("rendering shot {idx}")));
                        None
                    }
                }
            });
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
    fn new(mut s: Spec, base: &Path, args: &Args, aspect: f32, duration: Duration) -> Result<Self> {
        if let Some(path) = &s.plate {
            ensure!(
                s.input.is_none()
                    && s.clip.is_none()
                    && s.gltf_camera.is_none()
                    && s.gltf_scene.is_none()
                    && s.material.is_none()
                    && s.studio.is_none()
                    && s.pins.is_empty()
                    && !s.z_up
                    && s.zoom.is_none()
                    && s.pitch == [0.; 2]
                    && s.orbit == [0.; 2],
                "plate clips cannot also specify a 3D input or camera controls"
            );
            let settings = plate::Settings {
                exr_pass: s.exr_pass,
                fps: s.plate_fps.unwrap_or(args.fps),
                first: s.first.unwrap_or(0),
                offset: s.offset.unwrap_or(0.),
                fit: s.fit.unwrap_or_default(),
                scale: s.scale.unwrap_or(1.),
                position: s.position.unwrap_or([0.5; 2]),
            };
            return Ok(Self::Plate(Box::new(plate::Plate::new(
                base.join(path),
                settings,
                duration,
            )?)));
        }
        ensure!(
            s.plate_fps.is_none()
                && s.exr_pass.is_none()
                && s.first.is_none()
                && s.offset.is_none()
                && s.fit.is_none()
                && s.scale.is_none()
                && s.position.is_none(),
            "plate controls require a plate path"
        );
        let mut local = args.clone();
        local.input = s.input.as_ref().map(|p| base.join(p));
        local.clip = s.clip;
        local.gltf_camera = s.gltf_camera;
        local.gltf_scene = s.gltf_scene;
        ensure!(
            (s.gltf_camera.is_none() && s.gltf_scene.is_none()) || local.input.is_some(),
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
        let zoom = s.zoom.unwrap_or([1.; 2]);
        ensure!(
            zoom.iter().all(|z| (0.01..=100.).contains(z)),
            "shot zoom should be in 0.01..100"
        );
        s.transparent |= args.transparent;

        let shot = setup(&local, aspect)?;
        Ok(Self::Scene(Box::new(SceneSource {
            shot,
            spec: s,
            zoom,
            duration,
        })))
    }
}

impl SceneSource {
    fn pose(&mut self, position: Duration, size: [u32; 2]) -> Result<Camera> {
        let t = position.div_duration_f32(self.duration).clamp(0., 1.);
        let interp = |[a, b]: [f32; 2]| a + (b - a) * t;
        if let Some(clip) = &self.shot.motion {
            clip.try_pose(&mut self.shot.scene, t * clip.duration())?;
        } else if self.spec.input.is_none() {
            demo::animate(&mut self.shot.scene, t);
        }
        let mut camera = self.shot.base;
        if let (Some(index), Some(clip)) = (self.spec.gltf_camera, &self.shot.motion) {
            camera = clip.camera_at(index, t * clip.duration())?;
            camera.lens_radius = self.shot.base.lens_radius;
            camera.focus_distance = self.shot.base.focus_distance;
        }
        let yaw = interp(self.spec.orbit);
        let pitch = interp(self.spec.pitch);
        if self.spec.gltf_camera.is_none() || yaw != 0. || pitch != 0. {
            camera = camera.orbit(yaw.to_radians(), pitch.to_radians());
        }
        let zoom = interp(self.zoom);
        camera.projection = camera.projection.zoomed(zoom);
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
        position: Duration,
        [w, h]: [u32; 2],
        seed: u32,
        denoiser: Option<&mut Denoiser>,
    ) -> Result<Frame> {
        let mut frame = Frame::new(w, h)?;
        frame.enable_linear();
        let camera = self.pose(position, [w, h])?;
        let scene = &self.shot.scene;
        scene.validate()?;
        if let Backend::Cycles(worker) = renderer {
            worker.settings.transparent = self.spec.transparent;
        }
        renderer.draw(scene, &camera, &mut frame, seed)?;
        if self.spec.transparent && !matches!(renderer, Backend::Cycles(_)) {
            frame.holdout(|id| id == 0);
        }
        if let Some(filter) = denoiser {
            filter.spatial(&mut frame, scene, &camera)?
        }
        Ok(frame)
    }
}
