//! Shared scene evaluation for the browser GPU surface and Canvas2D fallback.
mod animation;
#[cfg(target_arch = "wasm32")]
mod bindings;
mod lens;
mod look;
mod model;
mod planetary;
#[cfg(target_arch = "wasm32")]
mod surface;
mod view;

use crate::{Camera, Projection, Scene, demo};
use glam::Vec3;
use view::View;

enum Source {
    Bearing,
    Planetary,
    Model,
    Animated(Box<crate::import::Motion>, Vec3, Vec3),
}

struct Shot {
    scene: Scene,
    original: Scene,
    environment: Option<crate::shading::Hdri>,
    materials: look::Materials,
    source: Source,
}

impl Shot {
    fn new(scene: Scene, source: Source) -> Self {
        // Geometry is Arc-backed. Restoring a look never requires reimporting a mesh.
        Self {
            original: scene.clone(),
            scene,
            environment: None,
            materials: Default::default(),
            source,
        }
    }
    fn sample(&mut self, phase: f32, view: View) -> Camera {
        let mut camera = match &self.source {
            Source::Bearing => view::pose(&mut self.scene, true, phase, view),
            Source::Model => view::pose(&mut self.original, false, phase, view),
            Source::Animated(clip, lo, hi) => {
                clip.pose(&mut self.scene, phase * clip.duration());
                view::adjust(Camera::fit(*lo, *hi, view.aspect), view)
            }
            Source::Planetary => {
                planetary::animate(&mut self.scene, phase);
                let height = 8.8 / view.aspect.min(1.);
                let camera = Camera {
                    eye: Vec3::Z * 16.,
                    projection: Projection::Perspective {
                        fov_y: 2. * (height / 32.).atan(),
                    },
                    near: 1.,
                    far: 64.,
                    ..Camera::default()
                };
                view::adjust(camera, view)
            }
        };
        if let Some(floor) = self.scene.instances.get_mut(self.original.instances.len()) {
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
            _ => Err("Unknown sample scene".into()),
        }
    }
    fn open(name: &str, bytes: &[u8]) -> Result<Self, String> {
        let (scene, motion) = model::open(name, bytes)?;
        let source = if let Some(clip) = motion {
            let (lo, hi) = clip.sampled_bounds(&scene).ok_or("Empty animation")?;
            Source::Animated(Box::new(clip), lo, hi)
        } else {
            Source::Model
        };
        Ok(Self::new(scene, source))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
