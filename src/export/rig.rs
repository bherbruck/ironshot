//! Serialize a glTF camera and punctual-light rig as independent root nodes.
use super::ExportError;
use crate::{Lighting, Projection, import::GltfCamera};
use glam::{Mat3, Quat, Vec3};
use serde_json::{Value, json};

const LIGHTS: &str = "KHR_lights_punctual";

fn rotation(forward: Vec3, up: Vec3) -> Quat {
    let right = forward.cross(up).normalize();
    Quat::from_mat3(&Mat3::from_cols(right, right.cross(forward), -forward)).normalize()
}

fn aim(forward: Vec3) -> Quat {
    rotation(
        forward,
        if forward.y.abs() < 0.999 {
            Vec3::Y
        } else {
            Vec3::X
        },
    )
}

// Keep the same ordering in static node records and TransformClip tracks.
pub(super) fn poses(
    lighting: &Lighting,
    views: &[GltfCamera],
) -> Result<Vec<(Vec3, Quat, Vec3)>, ExportError> {
    let mut poses =
        Vec::with_capacity(views.len() + lighting.lights.len() + lighting.punctual.len());
    for view in views {
        let c = view.camera;
        if !c.is_valid()
            || view
                .aspect_ratio
                .is_some_and(|ratio| ratio <= 0. || !ratio.is_finite())
            || c.is_orthographic() && view.aspect_ratio.is_none()
        {
            return Err(ExportError::Camera);
        }
        poses.push((Vec3::ONE, rotation(c.forward(), c.up.normalize()), c.eye));
    }
    for light in &lighting.lights {
        poses.push((Vec3::ONE, aim(-light.direction), Vec3::ZERO));
    }
    for light in &lighting.punctual {
        poses.push((
            Vec3::ONE,
            light
                .spot
                .map_or(Quat::IDENTITY, |spot| aim(spot.direction)),
            light.position,
        ));
    }
    Ok(poses)
}

// glTF TRS animations cannot animate lens, intensity, range or cone angles.
pub(super) fn compatible(
    a: &Lighting,
    b: &Lighting,
    cameras: &[GltfCamera],
    next: &[GltfCamera],
) -> bool {
    a.ambient == b.ambient
        && a.background == b.background
        && a.exposure == b.exposure
        && a.lights.len() == b.lights.len()
        && a.punctual.len() == b.punctual.len()
        && cameras.len() == next.len()
        && a.lights
            .iter()
            .zip(&b.lights)
            .all(|(a, b)| a.radiance == b.radiance)
        && a.punctual.iter().zip(&b.punctual).all(|(a, b)| {
            a.intensity == b.intensity
                && a.range == b.range
                && a.spot.map(|s| (s.inner, s.outer)) == b.spot.map(|s| (s.inner, s.outer))
        })
        && cameras.iter().zip(next).all(|(a, b)| {
            let (x, y) = (a.camera, b.camera);
            a.aspect_ratio == b.aspect_ratio
                && x.near == y.near
                && x.far == y.far
                && x.projection == y.projection
                && x.lens_radius == y.lens_radius
                && x.focus_distance == y.focus_distance
        })
}

fn camera(view: &GltfCamera) -> Result<Value, ExportError> {
    let c = view.camera;
    let mut value = match c.projection {
        Projection::Perspective { fov_y } => {
            let mut p = json!({"yfov":fov_y,"znear":c.near,"zfar":c.far});
            if let Some(aspect) = view.aspect_ratio {
                p["aspectRatio"] = json!(aspect);
            }
            json!({"type":"perspective","perspective":p})
        }
        Projection::Orthographic { height } => {
            let y = height * 0.5;
            let x = y * view.aspect_ratio.ok_or(ExportError::Camera)?;
            if !(x > 0. && x.is_finite()) {
                return Err(ExportError::Camera);
            }
            json!({"type":"orthographic","orthographic":{"xmag":x,"ymag":y,"znear":c.near,"zfar":c.far}})
        }
    };
    if let Some(name) = &view.name {
        value["name"] = json!(name);
    }
    let mut optics = json!({"targetDistance":c.eye.distance(c.target),"lensRadius":c.lens_radius});
    if let Some(focus) = c.focus_distance {
        optics["focusDistance"] = json!(focus);
    }
    value["extras"] = json!({"ironshot":optics});
    Ok(value)
}

fn lamp(kind: &str, intensity: Vec3) -> Value {
    let peak = intensity.max_element();
    let color = if peak == 0. {
        Vec3::ONE
    } else {
        intensity / peak
    };
    json!({"type":kind,"color":color.to_array(),"intensity":peak})
}

pub(super) fn write(
    lighting: &Lighting,
    views: &[GltfCamera],
    doc: &mut Value,
) -> Result<(), ExportError> {
    let poses = poses(lighting, views)?;
    let mut lights = Vec::new();
    for light in &lighting.lights {
        lights.push(lamp("directional", light.radiance));
    }
    for light in &lighting.punctual {
        let mut value = lamp(
            if light.spot.is_some() {
                "spot"
            } else {
                "point"
            },
            light.intensity,
        );
        if let Some(spot) = light.spot {
            value["spot"] = json!({"innerConeAngle":spot.inner,"outerConeAngle":spot.outer});
        }
        if let Some(range) = light.range {
            value["range"] = json!(range);
        }
        lights.push(value);
    }
    if !lights.is_empty() {
        doc["extensions"][LIGHTS] = json!({"lights":lights});
        if doc["extensionsUsed"].is_null() {
            doc["extensionsUsed"] = json!([]);
        }
        doc["extensionsUsed"]
            .as_array_mut()
            .unwrap()
            .push(json!(LIGHTS));
    }
    if !views.is_empty() {
        doc["cameras"] = Value::Array(views.iter().map(camera).collect::<Result<_, _>>()?);
    }
    let nodes = doc["nodes"].as_array_mut().unwrap();
    for (i, (_, rotation, translation)) in poses.into_iter().enumerate() {
        let mut node = json!({"translation":translation.to_array(),"rotation":rotation.to_array()});
        if let Some(view) = views.get(i) {
            node["camera"] = json!(i);
            node["extras"] = json!({"ironshot_camera":i});
            if let Some(name) = &view.name {
                node["name"] = json!(name);
            }
        } else {
            node["extensions"][LIGHTS] = json!({"light":i-views.len()});
        }
        nodes.push(node);
    }
    let count = nodes.len();
    doc["scenes"][0]["nodes"] = json!((0..count).collect::<Vec<_>>());
    doc["scenes"][0]["extras"] = json!({"ironshot":{
        "ambient":lighting.ambient.to_array(),"background":lighting.background.to_array(),"exposure":lighting.exposure,
        "useSceneLights":true
    }});
    Ok(())
}
