//! Shared scene evaluation for the browser GPU surface and Canvas2D fallback.
#[cfg(target_arch = "wasm32")]
mod bindings;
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
}

struct Shot {
    scene: Scene,
    source: Source,
}

impl Shot {
    fn sample(&mut self, phase: f32, view: View) -> Camera {
        match self.source {
            Source::Bearing => view::pose(&mut self.scene, true, phase, view),
            Source::Model => view::pose(&mut self.scene, false, phase, view),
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
        }
    }
    fn example(name: &str) -> Result<Self, String> {
        match name {
            "bearing" => Ok(Self {
                scene: demo::scene().map_err(|e| e.to_string())?,
                source: Source::Bearing,
            }),
            "planetary" => Ok(Self {
                scene: planetary::scene()?,
                source: Source::Planetary,
            }),
            _ => Err("Unknown sample scene".into()),
        }
    }
    fn open(name: &str, bytes: &[u8]) -> Result<Self, String> {
        Ok(Self {
            scene: model::load(name, bytes)?,
            source: Source::Model,
        })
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
