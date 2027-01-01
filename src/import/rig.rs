//! Bind camera and light nodes to the same transforms as mesh animation.
use super::{
    ImportError::{self, Invalid},
    Motion,
    budget::Budget,
};
use crate::{
    Camera, DirectionalLight, Lighting, Projection,
    shading::{PunctualLight, Spot},
};
use glam::{Mat4, Vec3};
use gltf::{camera::Projection as Lens, khr_lights_punctual::Kind};

/// One placed camera. Use a frame matching `aspect_ratio` to reproduce the
/// original framing. An unspecified perspective aspect follows the viewport.
#[derive(Clone, Debug, PartialEq)]
pub struct GltfCamera {
    pub camera: Camera,
    pub aspect_ratio: Option<f32>,
    /// The node name, falling back to the camera definition's name.
    pub name: Option<String>,
}

// gltf 1.4 unwraps the projection named by type, but only checks that
// *some* projection exists. The same caution applies to node.light().
pub(super) fn validate(root: &gltf::json::Root) -> Result<(), ImportError> {
    use gltf::json::{camera::Type, validation::Checked::Valid};
    for camera in &root.cameras {
        if !matches!(
            (&camera.type_, &camera.orthographic, &camera.perspective),
            (Valid(Type::Orthographic), Some(_), None) | (Valid(Type::Perspective), None, Some(_))
        ) {
            return Err(Invalid("glTF camera type and projection disagree"));
        }
    }
    let count = root
        .extensions
        .as_ref()
        .and_then(|e| e.khr_lights_punctual.as_ref())
        .map_or(0, |e| e.lights.len());
    for node in &root.nodes {
        if node
            .extensions
            .as_ref()
            .and_then(|e| e.khr_lights_punctual.as_ref())
            .is_some_and(|e| e.light.value() >= count)
        {
            return Err(Invalid("glTF light index is out of range"));
        }
    }
    Ok(())
}

fn forward(world: Mat4) -> Result<Vec3, ImportError> {
    (-world.z_axis.truncate())
        .try_normalize()
        .ok_or(Invalid("invalid glTF camera or light direction"))
}

fn place(mut camera: Camera, world: Mat4) -> Result<Camera, ImportError> {
    let dir = forward(world)?;
    let distance = camera.eye.distance(camera.target);
    camera.eye = world.w_axis.truncate();
    // Preserve roll while removing inherited nonuniform scale and shear.
    let up = world.y_axis.truncate();
    camera.up = (up - dir * dir.dot(up)).normalize_or_zero();
    let step = (camera.eye.abs().max_element() * 4. * f32::EPSILON).max(distance);
    camera.target = camera.eye + dir * step;
    camera
        .is_valid()
        .then_some(camera)
        .ok_or(Invalid("invalid glTF camera"))
}

fn view(
    src: gltf::Camera<'_>,
    name: Option<&str>,
    world: Mat4,
    budget: &mut Budget,
) -> Result<GltfCamera, ImportError> {
    let (projection, aspect_ratio, near, far) = match src.projection() {
        Lens::Perspective(p) => {
            let near = p.znear();
            let far = p.zfar().unwrap_or_else(|| 1.0e9f32.max(near * 1.0e4));
            (
                Projection::Perspective { fov_y: p.yfov() },
                p.aspect_ratio(),
                near,
                far,
            )
        }
        Lens::Orthographic(p) => {
            let near = if p.znear() == 0. {
                1e-6f32.min(p.zfar() * 0.001)
            } else {
                p.znear()
            };
            (
                Projection::Orthographic {
                    height: 2. * p.ymag(),
                },
                Some(p.xmag() / p.ymag()),
                near,
                p.zfar(),
            )
        }
    };
    if aspect_ratio.is_some_and(|ratio| !ratio.is_finite() || ratio <= 0.) {
        return Err(Invalid("invalid glTF camera aspect ratio"));
    }
    let mut camera = Camera {
        eye: Vec3::ZERO,
        target: Vec3::NEG_Z,
        projection,
        near,
        far,
        ..Camera::default()
    };
    // Standard glTF stores orientation but no look-at distance or lens.
    if let Some(extras) = src.extras() {
        budget.bytes(extras.get().len(), 1)?;
        let extra: serde_json::Value = serde_json::from_str(extras.get())
            .map_err(|_| Invalid("invalid glTF camera extras"))?;
        if let Some(options) = extra.get("ironshot") {
            let scalar = |name: &str| {
                options
                    .get(name)
                    .map(|v| {
                        v.as_f64()
                            .map(|v| v as f32)
                            .filter(|n| n.is_finite())
                            .ok_or(Invalid("invalid glTF camera optics"))
                    })
                    .transpose()
            };
            let distance = scalar("targetDistance")?.unwrap_or(1.);
            if distance <= 0. {
                return Err(Invalid("invalid glTF camera target distance"));
            }
            camera.target *= distance;
            camera.lens_radius = scalar("lensRadius")?.unwrap_or(0.);
            camera.focus_distance = scalar("focusDistance")?;
        }
    }
    let camera = place(camera, world)?;
    let name = name.or_else(|| src.name());
    budget.bytes(1, 256)?;
    budget.bytes(name.map_or(0, str::len), 1)?;
    Ok(GltfCamera {
        camera,
        aspect_ratio,
        name: name.map(String::from),
    })
}

#[derive(Debug, Clone, Copy)]
enum LightSlot {
    Directional(usize),
    Punctual(usize),
}

#[derive(Debug, Default, Clone)]
pub(super) struct Rig {
    pub lights_paused: bool,
    views: Vec<GltfCamera>,
    cameras: Vec<(usize, Camera)>,
    lights: Vec<(usize, LightSlot)>,
}

impl Rig {
    pub fn is_empty(&self) -> bool {
        self.cameras.is_empty() && self.lights.is_empty()
    }

    pub fn unbind_lights(&mut self) {
        self.lights.clear();
    }

    pub fn restore_environment(
        &self,
        extras: &gltf::json::Extras,
        lighting: &mut Lighting,
    ) -> Result<bool, ImportError> {
        let has_lights = !self.lights.is_empty();
        let Some(raw) = extras else {
            return Ok(has_lights);
        };
        let invalid = || Invalid("invalid glTF scene lighting extras");
        let value: serde_json::Value = serde_json::from_str(raw.get()).map_err(|_| invalid())?;
        let Some(options) = value.get("ironshot") else {
            return Ok(has_lights);
        };
        if self.lights.is_empty()
            && options.get("useSceneLights").and_then(|v| v.as_bool()) == Some(true)
        {
            lighting.lights.clear();
        }
        for (name, color) in [
            ("ambient", &mut lighting.ambient),
            ("background", &mut lighting.background),
        ] {
            if let Some(rgb) = options.get(name) {
                *color =
                    Vec3::from_array(serde_json::from_value(rgb.clone()).map_err(|_| invalid())?);
            }
        }
        if let Some(ev) = options.get("exposure") {
            lighting.exposure = ev.as_f64().ok_or_else(invalid)? as f32;
        }
        if !lighting.is_valid() {
            return Err(invalid());
        }
        Ok(has_lights
            || ["useSceneLights", "ambient", "background", "exposure"]
                .iter()
                .any(|key| options.get(key).is_some()))
    }

    pub fn visit(
        &mut self,
        node: &gltf::Node<'_>,
        world: Mat4,
        lighting: &mut Lighting,
        budget: &mut Budget,
    ) -> Result<(), ImportError> {
        if let Some(camera) = node.camera() {
            let placed = view(camera, node.name(), world, budget)?;
            self.cameras.push((node.index(), placed.camera));
            self.views.push(placed);
        }
        let Some(src) = node.light() else {
            return Ok(());
        };
        if self.lights.len()
            >= if cfg!(target_arch = "wasm32") {
                256
            } else {
                4096
            }
        {
            return Err(Invalid("too many glTF lights"));
        }
        if self.lights.is_empty() {
            lighting.lights.clear();
            lighting.ambient = Vec3::ZERO;
        }
        let color = Vec3::from_array(src.color());
        let intensity = color * src.intensity();
        if !color.is_finite()
            || color.min_element() < 0.
            || color.max_element() > 1.
            || src.intensity() < 0.
            || !intensity.is_finite()
        {
            return Err(Invalid("invalid glTF light color or intensity"));
        }
        let slot = match src.kind() {
            Kind::Directional => {
                if src.range().is_some() {
                    return Err(Invalid("directional glTF lights cannot have a range"));
                }
                lighting
                    .lights
                    .push(DirectionalLight::new(-forward(world)?, intensity));
                LightSlot::Directional(lighting.lights.len() - 1)
            }
            kind => {
                let spot = if let Kind::Spot {
                    inner_cone_angle,
                    outer_cone_angle,
                } = kind
                {
                    Some(Spot {
                        direction: forward(world)?,
                        inner: inner_cone_angle,
                        outer: outer_cone_angle,
                    })
                } else {
                    None
                };
                let light = PunctualLight {
                    position: world.w_axis.truncate(),
                    intensity,
                    range: src.range(),
                    spot,
                };
                if !light.is_valid() {
                    return Err(Invalid("invalid glTF light range or spot cone"));
                }
                lighting.punctual.push(light);
                LightSlot::Punctual(lighting.punctual.len() - 1)
            }
        };
        self.lights.push((node.index(), slot));
        Ok(())
    }

    pub fn finish(mut self, motion: Option<&mut Motion>) -> Vec<GltfCamera> {
        let views = std::mem::take(&mut self.views);
        if let Some(motion) = motion {
            motion.rig = self;
        }
        views
    }

    pub fn camera_at(&self, index: usize, worlds: &[Mat4]) -> Result<Camera, ImportError> {
        let &(node, camera) = self.cameras.get(index).ok_or(ImportError::Camera {
            requested: index,
            available: self.cameras.len(),
        })?;
        place(camera, worlds[node])
    }

    pub fn pose(
        &self,
        lighting: &mut Lighting,
        cameras: Option<&mut [GltfCamera]>,
        worlds: &[Mat4],
    ) -> Result<(), ImportError> {
        if let Some(cameras) = cameras {
            if cameras.len() != self.cameras.len() {
                return Err(Invalid("glTF camera count changed during playback"));
            }
            for (i, camera) in cameras.iter_mut().enumerate() {
                camera.camera = self.camera_at(i, worlds)?;
            }
        }
        if self.lights_paused {
            return Ok(());
        }
        for &(node, slot) in &self.lights {
            let world = worlds[node];
            match slot {
                LightSlot::Directional(i) => {
                    if let Some(light) = lighting.lights.get_mut(i) {
                        light.direction = -forward(world)?;
                    }
                }
                LightSlot::Punctual(i) => {
                    if let Some(light) = lighting.punctual.get_mut(i) {
                        light.position = world.w_axis.truncate();
                        if !light.position.is_finite() {
                            return Err(Invalid("invalid glTF light position"));
                        }
                        if let Some(spot) = &mut light.spot {
                            spot.direction = forward(world)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
