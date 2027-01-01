//! Shared scene evaluation for the browser GPU surface and Canvas2D fallback.
mod animation;
#[cfg(target_arch = "wasm32")]
pub(crate) mod bindings;
mod lens;
mod look;
mod model;
mod montage;
#[cfg(target_arch = "wasm32")]
mod surface;

use crate::{Camera, Scene, camera::view, demo, planetary};
use glam::Vec3;
use view::View;

enum Source {
    Bearing,
    Celadon,
    Planetary,
    Model,
    Animated(Box<model::Animation>, Vec3, Vec3),
}

struct Shot {
    scene: Scene,
    original: Scene,
    environment: Option<crate::shading::Hdri>,
    materials: look::Materials,
    framing: view::Framing,
    source: Source,
    rig: model::Rig,
    film: bool,
    world: bool,
}

impl Shot {
    fn new(scene: Scene, source: Source) -> Self {
        // Geometry is Arc-backed. Restoring a look never requires reimporting a mesh.
        Self {
            original: scene.clone(),
            scene,
            environment: None,
            materials: Default::default(),
            framing: Default::default(),
            source,
            rig: Default::default(),
            film: false,
            world: false,
        }
    }
    fn sample(&mut self, phase: f64, view: View) -> Camera {
        let adjust = |mut camera: Camera| {
            if self.world {
                camera = camera.orbit(view.yaw, view.pitch);
                if view.ortho {
                    camera = camera.orthographic();
                }
                camera.projection = camera.projection.zoomed(view.zoom);
                camera
            } else {
                view.adjust(camera)
            }
        };
        let mut camera = match &self.source {
            Source::Bearing if self.world => {
                demo::animate(&mut self.scene, phase as f32);
                adjust(demo::camera(view.aspect))
            }
            Source::Bearing => view::pose(&mut self.scene, true, phase as f32, view),
            Source::Model => {
                if let Some(index) = self.rig.camera {
                    adjust(self.rig.cameras[index].camera)
                } else if self.world {
                    let (lo, hi) = self.original.bounds().expect("imported model has bounds");
                    let yaw = if self.framing.fixed {
                        0.
                    } else {
                        std::f32::consts::TAU * phase as f32
                    };
                    adjust(Camera::fit(lo, hi, view.aspect).orbit(yaw, 0.))
                } else {
                    let rotation = if self.framing.fixed { 0. } else { phase as f32 };
                    view::pose(&mut self.original, false, rotation, view)
                }
            }
            Source::Animated(clip, lo, hi) => {
                // Preserve the browser's double precision until the final
                // conversion to glTF seconds, including exact STEP keys.
                let seconds = (phase * f64::from(clip.motion.duration())) as f32;
                clip.motion.pose(&mut self.scene, seconds);
                let camera = self
                    .rig
                    .camera
                    .map(|index| {
                        clip.motion
                            .camera_at(index, seconds)
                            .unwrap_or(self.rig.cameras[index].camera)
                    })
                    .unwrap_or_else(|| Camera::fit(*lo, *hi, view.aspect));
                adjust(camera)
            }
            Source::Celadon => adjust(crate::celadon::Settings::default().camera(phase as f32)),
            Source::Planetary => {
                planetary::animate(&mut self.scene, phase as f32);
                adjust(planetary::camera(view.aspect))
            }
        };
        self.framing.apply(&mut camera, view.aspect);
        if !self.film
            && let Some(floor) = self.scene.instances.get_mut(self.original.instances.len())
        {
            floor.visible = if camera.is_orthographic() {
                camera.forward().y < 0.
            } else {
                camera.eye.y > floor.transform.w_axis.y
            };
            if floor.visible {
                camera.far = camera
                    .far
                    .max(camera.eye.distance(camera.target) + floor.transform.x_axis.x);
            }
        }
        camera
    }
    fn example(name: &str) -> Result<Self, String> {
        match name {
            "bearing" => Ok(Self::new(
                demo::scene().map_err(|e| e.to_string())?,
                Source::Bearing,
            )),
            "planetary" => Ok(Self::new(planetary::scene()?, Source::Planetary)),
            "celadon" => Ok(Self::new(
                crate::celadon::Settings::default().scene()?,
                Source::Celadon,
            )),
            _ => Err("Unknown sample scene".into()),
        }
    }
    #[cfg(test)]
    fn open(name: &str, bytes: &[u8]) -> Result<Self, String> {
        Self::open_scene(name, bytes, None)
    }
    fn open_scene(name: &str, bytes: &[u8], selected: Option<usize>) -> Result<Self, String> {
        Self::from_model(model::open(
            name,
            bytes,
            selected,
            model::Playback::Preview,
        )?)
    }
    fn from_model(model: model::Model) -> Result<Self, String> {
        let model::Model { scene, motion, rig } = model;
        let source = if let Some(clip) = motion {
            let (lo, hi) = clip
                .motion
                .sampled_bounds(&scene)
                .ok_or("Empty animation")?;
            Source::Animated(Box::new(clip), lo, hi)
        } else {
            Source::Model
        };
        let mut shot = Self::new(scene, source);
        shot.rig = rig;
        Ok(shot)
    }
    // A native project can select a rest pose even when the file has
    // animation clips. Axis conversion applies before bounds and lights.
    fn film_settings(&mut self, world: bool, z_up: bool, grade: &str) -> Result<(), String> {
        use crate::shading::ToneMap;
        if self.film {
            return Err("Film settings already applied.".into());
        }
        self.original.lighting.tone_map = match grade {
            "" => self.original.lighting.tone_map,
            "agx" => ToneMap::AgX,
            "clip" => ToneMap::Clip,
            _ => return Err("Unknown film display transform.".into()),
        };
        if z_up {
            if !matches!(self.source, Source::Model) || self.rig.camera.is_some() {
                return Err(
                    "Z-up requires a static imported model without an authored camera.".into(),
                );
            }
            let rotation = crate::cad::UpAxis::Z.matrix();
            for part in &mut self.original.instances {
                part.transform = rotation * part.transform;
            }
            if self.rig.has_lighting {
                for sun in &mut self.original.lighting.lights {
                    sun.direction = rotation.transform_vector3(sun.direction);
                }
                for lamp in &mut self.original.lighting.punctual {
                    lamp.position = rotation.transform_point3(lamp.position);
                    if let Some(spot) = &mut lamp.spot {
                        spot.direction = rotation.transform_vector3(spot.direction);
                    }
                }
            }
        }
        self.world = world;
        self.film = true;
        self.scene = self.original.clone();
        Ok(())
    }
    fn select_camera(&mut self, index: Option<usize>) -> Result<(), String> {
        if index.is_some_and(|i| i >= self.rig.cameras.len()) {
            return Err("Unknown model camera.".into());
        }
        self.rig.camera = index;
        Ok(())
    }
    fn animation(&self) -> Option<&model::Animation> {
        match &self.source {
            Source::Animated(clip, ..) => Some(clip),
            _ => None,
        }
    }
    fn select_clip(&mut self, index: usize) -> Result<(), String> {
        let Source::Animated(clip, lo, hi) = &mut self.source else {
            return Err("This model has no animation clips.".into());
        };
        if index == clip.index {
            return Ok(());
        }
        // Retain the old pose on failed selection. Replace every mesh and
        // transform on success so inactive skin/morph tracks return to rest.
        let (scene, motion) = clip.load(index)?;
        let bounds = motion.sampled_bounds(&scene).ok_or("Empty animation")?;
        (*lo, *hi) = bounds;
        clip.motion = motion;
        clip.motion.set_lights_enabled(!self.rig.studio);
        clip.index = index;
        self.scene.instances = scene.instances;
        self.apply_materials();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_film_converts_z_up_and_fits_before_placing_ground() {
        let bytes = b"v 0 0 0\nv 0 2 0\nv 0 0 1\nf 1 2 3";
        let model = model::open(
            "item.obj",
            bytes,
            None,
            model::Playback::Film {
                clip: None,
                variant: None,
            },
        )
        .unwrap();
        let mut shot = Shot::from_model(model).unwrap();
        shot.film_settings(true, true, "clip").unwrap();
        let (lo, hi) = shot.scene.bounds().unwrap();
        assert!((hi.y - 1.).abs() < 1e-5 && (lo.z + 2.).abs() < 1e-5);
        let view = View {
            aspect: 1.5,
            yaw: 0.2,
            pitch: 0.1,
            zoom: 1.,
            ortho: false,
        };
        shot.framing.fixed = true;
        let camera = shot.sample(0., view);
        assert_eq!(camera, Camera::fit(lo, hi, 1.5).orbit(0.2, 0.1));
        shot.look("copper", "catalog", 0., 0., true, 1.).unwrap();
        assert_eq!(shot.scene.instances.len(), 2);
        assert_eq!(shot.scene.lighting.areas.len(), 3);
        assert_eq!(camera, shot.sample(0.5, view));
    }
    #[test]
    fn fixed_import_camera_ignores_the_default_turntable() {
        let mut shot = Shot::open("part.obj", b"v 0 0 0\nv 2 0 0\nv 0 0 1\nf 1 2 3").unwrap();
        let view = View {
            aspect: 1.5,
            yaw: 0.,
            pitch: 0.,
            zoom: 1.,
            ortho: false,
        };
        let initial = shot.sample(0., view);
        assert_ne!(shot.sample(0.25, view), initial);
        shot.framing.fixed = true;
        assert_eq!(shot.sample(0.25, view), initial);
    }
    #[test]
    fn browser_scenes_are_seekable() {
        for mut shot in [
            Shot::example("bearing").unwrap(),
            Shot::example("planetary").unwrap(),
            Shot::open("test.obj", b"v 0 0 0\nv 2 0 0\nv 0 0 1\nf 1 2 3").unwrap(),
        ] {
            let view = View {
                aspect: 1.4,
                yaw: 0.,
                pitch: 0.,
                zoom: 1.,
                ortho: false,
            };
            let camera = shot.sample(0., view);
            let first = shot.scene.instances[0].transform;
            assert!(shot.sample(0.34, view).is_valid());
            shot.scene.validate().unwrap();
            assert_eq!(shot.sample(0., view), camera);
            assert_eq!(shot.scene.instances[0].transform, first);
        }
    }
}
