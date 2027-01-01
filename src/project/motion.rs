//! Camera timing in output frames, independent of any source retiming.
use anyhow::{Result, ensure};
use ironshot::{
    Camera,
    camera::{Framing, View},
    edit,
    glam::Vec2,
};
use serde::Deserialize;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Demo {
    Bearing,
    Celadon,
    Planetary,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Transition {
    Cut,
    Dissolve,
    Wipe,
    Black,
}

impl From<Transition> for edit::Transition {
    fn from(value: Transition) -> Self {
        match value {
            Transition::Cut => Self::Cut,
            Transition::Dissolve => Self::Dissolve,
            Transition::Wipe => Self::Wipe,
            Transition::Black => Self::Black,
        }
    }
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum CameraSpace {
    #[default]
    Image,
    World,
}

fn one() -> f32 {
    1.
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CameraKey {
    frame: u32,
    #[serde(default)]
    orbit: f32,
    #[serde(default)]
    pitch: f32,
    #[serde(default = "one")]
    zoom: f32,
    #[serde(default)]
    pan_x: f32,
    #[serde(default)]
    pan_y: f32,
    #[serde(default)]
    roll: f32,
    #[serde(default)]
    ortho: bool,
    #[serde(default)]
    aperture: f32,
    #[serde(default = "one")]
    focus: f32,
}

pub(super) fn validate(keys: &[CameraKey], frames: u32) -> Result<()> {
    ensure!(
        keys.windows(2).all(|p| p[0].frame < p[1].frame),
        "camera keys must be strictly increasing"
    );
    for k in keys {
        ensure!(
            k.frame <= frames
                && (0.05..=100.).contains(&k.zoom)
                && (0.0..=0.12).contains(&k.aperture)
                && (0.1..=2.).contains(&k.focus)
                && [k.pan_x, k.pan_y, k.orbit, k.pitch, k.roll]
                    .into_iter()
                    .all(f32::is_finite),
            "invalid camera key at local frame {}",
            k.frame
        );
    }
    Ok(())
}

pub(super) fn sample(keys: &[CameraKey], frame: f64) -> Option<CameraKey> {
    let i = keys.partition_point(|k| f64::from(k.frame) <= frame);
    if i == 0 {
        return keys.first().copied();
    }
    let a = keys[i - 1];
    let Some(b) = keys.get(i) else { return Some(a) };
    let t = ((frame - f64::from(a.frame)) / f64::from(b.frame - a.frame)) as f32;
    let mix = |x: f32, y: f32| x + (y - x) * t;
    Some(CameraKey {
        orbit: mix(a.orbit, b.orbit),
        pitch: mix(a.pitch, b.pitch),
        zoom: mix(a.zoom, b.zoom),
        pan_x: mix(a.pan_x, b.pan_x),
        pan_y: mix(a.pan_y, b.pan_y),
        roll: mix(a.roll, b.roll),
        aperture: mix(a.aperture, b.aperture),
        focus: mix(a.focus, b.focus),
        ..a
    })
}
impl CameraKey {
    pub(super) fn apply(self, mut camera: Camera, aspect: f32, space: CameraSpace) -> Camera {
        let mut view = View {
            aspect,
            yaw: self.orbit.to_radians(),
            pitch: self.pitch.to_radians(),
            zoom: self.zoom,
            ortho: self.ortho,
        };
        if matches!(space, CameraSpace::World) {
            camera = camera.orbit(view.yaw, view.pitch);
            view.yaw = 0.;
            view.pitch = 0.;
        }
        camera = view.adjust(camera);
        Framing {
            shift: Vec2::new(self.pan_x, self.pan_y),
            roll: self.roll.to_radians(),
            fixed: true,
        }
        .apply(&mut camera, aspect);
        let distance = camera.eye.distance(camera.target);
        camera.lens_radius = if camera.is_orthographic() {
            0.
        } else {
            0.5 * distance * self.aperture
        };
        camera.focus_distance = Some(distance * self.focus);
        camera
    }
}
