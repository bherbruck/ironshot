//! Reversible model-wide surface and studio overrides.
use super::Shot;
use crate::{
    Instance, Material, Mesh, Studio,
    shading::{AreaLight, AreaShape, Hdri},
};
use glam::{Mat4, Quat, Vec3, vec3};

#[derive(Default)]
pub(super) struct Materials {
    base: Option<Material>,
    // A present entry containing None explicitly preserves authored PBR maps.
    parts: std::collections::HashMap<u32, Option<Material>>,
}

/// Leave either field unset to keep each panel's authored shape or spread.
pub(super) struct StudioLook<'a> {
    pub name: &'a str,
    pub spread: Option<f32>,
    pub light_shape: Option<&'a str>,
}

impl<'a> From<&'a str> for StudioLook<'a> {
    fn from(name: &'a str) -> Self {
        Self {
            name,
            spread: None,
            light_shape: None,
        }
    }
}

fn preset(finish: &str) -> Result<Option<Material>, String> {
    let material = match finish {
        "original" => None,
        "aluminum" => Some(Material::brushed_aluminum()),
        "steel" => Some(Material::steel()),
        "copper" => Some(Material::copper()),
        "anodized" => Some(Material::anodized(vec3(0.018, 0.19, 0.49))),
        "plastic" => Some(Material::plastic(vec3(0.84, 0.115, 0.035))),
        "rubber" => Some(Material::rubber()),
        "glass" => Some(Material::glass()),
        _ => return Err("Unknown material".into()),
    };

    Ok(material)
}

impl Shot {
    /// Restore all picked instances in one pass. A malformed project cannot
    /// leave a partially applied finish list on the active scene.
    pub(super) fn part_finishes(&mut self, json: &str) -> Result<(), String> {
        use std::collections::{HashMap, HashSet};
        if json.len() > 512 * 1024 {
            return Err("Part finish list exceeds 512 KiB.".into());
        }
        let entries: Vec<(u32, String)> =
            serde_json::from_str(json).map_err(|_| "Invalid part finish list.")?;
        let mut available: HashSet<_> = self.original.instances.iter().map(|p| p.id).collect();
        let mut parts = HashMap::new();
        for (id, finish) in entries {
            if !available.remove(&id) {
                return Err(format!("Part {id} is missing or repeated."));
            }
            if finish != "inherit" {
                parts.insert(id, preset(&finish)?);
            }
        }
        self.materials.parts = parts;
        self.apply_materials();
        Ok(())
    }

    pub(super) fn part_finish(&mut self, id: u32, finish: &str) -> Result<(), String> {
        if !self.original.instances.iter().any(|part| part.id == id) {
            return Err("Part is not in this model".into());
        }
        if finish == "inherit" {
            self.materials.parts.remove(&id);
        } else {
            self.materials.parts.insert(id, preset(finish)?);
        }
        self.apply_materials();
        Ok(())
    }

    pub(super) fn clear_part_finishes(&mut self) {
        self.materials.parts.clear();
        self.apply_materials();
    }

    pub(super) fn apply_materials(&mut self) {
        for (part, original) in self
            .scene
            .instances
            .iter_mut()
            .zip(&self.original.instances)
        {
            let choice = self
                .materials
                .parts
                .get(&part.id)
                .copied()
                .unwrap_or(self.materials.base);
            part.material = choice.unwrap_or(original.material);
            if let super::Source::Animated(clip, ..) = &mut self.source {
                clip.motion.set_material_enabled(part.id, choice.is_none());
            }
            part.textures = if choice.is_some() {
                None
            } else {
                original.textures.clone()
            };
        }
    }

    pub(super) fn load_environment(&mut self, bytes: &[u8]) -> Result<(), String> {
        if bytes.len() > 16 * 1024 * 1024 {
            return Err("Choose a Radiance HDR file no larger than 16 MiB.".into());
        }
        let (width, height) =
            image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Hdr)
                .into_dimensions()
                .map_err(|e| e.to_string())?;
        if width.saturating_mul(height) > 4_194_304 {
            return Err("Use an HDR environment no larger than four megapixels.".into());
        }
        self.environment = Some(Hdri::decode(bytes).map_err(|e| e.to_string())?);
        Ok(())
    }
    pub(super) fn look<'a>(
        &mut self,
        finish: &str,
        studio: impl Into<StudioLook<'a>>,
        exposure: f32,
        angle: f32,
        floor: bool,
        strength: f32,
    ) -> Result<(), String> {
        let StudioLook {
            name: studio,
            spread,
            light_shape,
        } = studio.into();
        let shape = match light_shape {
            Some("ellipse") => Some(AreaShape::Ellipse),
            Some("rectangle") => Some(AreaShape::Rectangle),
            None => None,
            _ => return Err("Use ellipse or rectangle for the light shape.".into()),
        };
        let product_rig = match studio {
            "strip" => Some(crate::product::Rig::Strip),
            "focus" => Some(crate::product::Rig::Focus),
            "catalog" => Some(crate::product::Rig::Catalog),
            "film-softbox" => Some(crate::product::Rig::Softbox),
            _ => None,
        };
        if product_rig.is_none() && (spread.is_some() || shape.is_some()) {
            return Err("Choose a native film studio to adjust light panels.".into());
        }
        if !(0.0..=8.0).contains(&strength) {
            return Err("Invalid environment strength".into());
        }
        if !(-4.0..=4.0).contains(&exposure) || !(-180.0..=180.0).contains(&angle) {
            return Err("Invalid exposure or rotation".into());
        }
        let material = preset(finish)?;
        let (lo, hi) = match &self.source {
            super::Source::Animated(_, lo, hi) => (*lo, *hi),
            _ => self.original.bounds().ok_or("Empty scene")?,
        };
        let center = lo * 0.5 + hi * 0.5;
        let radius = (hi - lo).length() * 0.5;
        let replaces_lights = self.rig.has_lighting && studio != "original";
        let mut light = if replaces_lights {
            crate::Lighting::default()
        } else {
            self.original.lighting.clone()
        };
        let yaw = angle.to_radians();
        let rotate = Quat::from_rotation_y(yaw);
        let card = |offset: Vec3, width: f32, height: f32, radiance| {
            let offset = rotate * offset;
            let normal = -offset.normalize();
            let u = normal.cross(Vec3::Y).normalize();
            let v = normal.cross(u);
            AreaLight::new(
                center + radius * offset,
                u * (width * radius),
                v * (height * radius),
                radiance,
            )
        };
        match (studio, product_rig) {
            ("original", _) => {}
            (_, Some(rig)) => {
                let mut staging = self.original.clone();
                if let Some(clip) = self.animation() {
                    clip.motion
                        .try_pose_geometry(&mut staging, 0.)
                        .map_err(|e| e.to_string())?;
                }
                if !rig.apply(&mut staging) {
                    return Err("Studio requires nondegenerate bounds.".into());
                }
                light = staging.lighting;
                if !crate::product::override_panels(&mut light, spread, shape) {
                    return Err("Use a light spread above 0° and at most 180°.".into());
                }
                for card in &mut light.areas {
                    card.center = center + rotate * (card.center - center);
                    card.u = rotate * card.u;
                    card.v = rotate * card.v;
                }
            }
            ("hdri", _) => {
                let image = self.environment.clone().ok_or("Open an HDR file first.")?;
                light.hdri = Some(
                    image
                        .with_rotation(yaw)
                        .and_then(|i| i.with_strength(strength))
                        .map_err(|e| e.to_string())?
                        .into(),
                );
                light.studio = None;
                light.areas.clear();
                light.ambient = Vec3::splat(0.02);
                for key in &mut light.lights {
                    key.radiance *= 0.12;
                }
            }
            ("strips", _) => {
                // Two tall cards produce narrow reflections along rounded
                // edges. Counterbalance cool rim light with a warm key.
                light.background = vec3(0.007, 0.009, 0.015);
                light.ambient = Vec3::splat(0.04);
                light.studio = Some(Studio {
                    intensity: 0.18,
                    rotation: 0.,
                });
                for lamp in &mut light.lights {
                    lamp.radiance *= 0.2;
                }
                light.areas = vec![
                    card(vec3(-1.35, 0.75, 1.05), 0.45, 2.2, vec3(8., 7.2, 6.4)),
                    card(vec3(1.25, 0.45, -1.1), 0.36, 2.5, vec3(4.8, 7.5, 11.)),
                ];
            }
            ("softbox" | "warm", _) => {
                let warm = studio == "warm";
                light.background = if warm {
                    vec3(0.067, 0.037, 0.027)
                } else {
                    vec3(0.12, 0.14, 0.17)
                };
                light.ambient = if warm {
                    vec3(0.07, 0.048, 0.033)
                } else {
                    Vec3::splat(0.085)
                };
                light.studio = Some(Studio {
                    intensity: 0.44,
                    rotation: 0.,
                });
                // A rectangular source supplies a broad highlight and penumbra.
                for key in &mut light.lights {
                    key.radiance *= 0.32;
                }
                let color = if warm {
                    vec3(7.5, 4.3, 2.1)
                } else {
                    vec3(5.8, 6., 6.2)
                };
                light.areas = vec![card(vec3(-1.1, 1.65, 1.2), 1.8, 1.25, color)];
            }
            _ => return Err("Unknown studio".into()),
        }
        if let Some(studio) = &mut light.studio {
            studio.rotation += yaw;
            studio.intensity *= strength;
        }
        light.ambient *= strength;
        for lamp in &mut light.lights {
            lamp.direction = rotate * lamp.direction;
        }
        light.exposure += exposure;
        if !light.is_valid() {
            return Err("Model scale is outside the studio range".into());
        }

        let parts = self.original.instances.len();
        if self.film {
            self.scene.instances.truncate(parts);
            if floor {
                let mut staging = self.original.clone();
                if let Some(clip) = self.animation() {
                    clip.motion
                        .try_pose_geometry(&mut staging, 0.)
                        .map_err(|e| e.to_string())?;
                }
                let mut receiver = Material::srgb(if studio == "catalog" {
                    [232; 3]
                } else {
                    [86, 91, 101]
                });
                receiver.roughness = 0.75;
                crate::product::ground(&mut staging, receiver)
                    .ok_or("Failed to place the film ground plane.")?;
                self.scene
                    .instances
                    .push(staging.instances.pop().expect("ground appended"));
            }
        } else if floor && self.scene.instances.len() == parts {
            let position = vec3(center.x, lo.y - radius * 0.001, center.z);
            let span = radius * 30.;
            let transform =
                Mat4::from_translation(position) * Mat4::from_scale(vec3(span, 1., span));
            let mesh = Mesh::new(
                vec![
                    vec3(-1., 0., -1.),
                    vec3(-1., 0., 1.),
                    vec3(1., 0., 1.),
                    vec3(1., 0., -1.),
                ],
                vec![[0, 1, 2], [0, 2, 3]],
            )
            .map_err(|e| e.to_string())?;
            let slate = Material {
                albedo: vec3(0.125, 0.147, 0.17),
                roughness: 0.54,
                ..Default::default()
            };
            self.scene
                .push(Instance::new(mesh, slate).with_transform(transform));
        } else if !floor {
            self.scene.instances.truncate(parts);
        }
        self.rig.studio = replaces_lights;
        if let super::Source::Animated(clip, ..) = &mut self.source {
            clip.motion.set_lights_enabled(!replaces_lights);
        }
        self.scene.lighting = light;
        self.materials.base = material;
        self.apply_materials();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::View;
    const VIEW: View = View {
        aspect: 1.5,
        yaw: 0.,
        pitch: 0.,
        zoom: 1.,
        ortho: false,
    };

    #[test]
    fn per_part_finishes_survive_seeking_and_preserve_shared_meshes() {
        let mut shot = Shot::example("bearing").unwrap();
        let id = shot.scene.instances[0].id;
        assert!(shot.part_finish(0, "plastic").is_err());
        assert!(shot.part_finish(id, "invalid").is_err());
        shot.part_finish(id, "copper").unwrap();
        shot.look("steel", "softbox", 0., 0., true, 1.).unwrap();
        shot.sample(0.45, VIEW);
        assert_eq!(shot.scene.instances[0].material, Material::copper());
        assert_eq!(shot.scene.instances[1].material, Material::steel());
        assert!(std::sync::Arc::ptr_eq(
            &shot.scene.instances[0].mesh,
            &shot.scene.instances[1].mesh
        ));
        shot.part_finish(id, "original").unwrap();
        assert_eq!(
            shot.scene.instances[0].material,
            shot.original.instances[0].material
        );
        shot.part_finish(id, "inherit").unwrap();
        assert_eq!(shot.scene.instances[0].material, Material::steel());
        shot.part_finish(id, "glass").unwrap();
        shot.clear_part_finishes();
        assert_eq!(shot.scene.instances[0].material, Material::steel());
    }
    #[test]
    fn hdr_can_rotate_and_failed_import_keeps_the_previous_environment() {
        let mut shot = Shot::example("bearing").unwrap();
        shot.load_environment(b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 1\n\x80\x40\x20\x81")
            .unwrap();
        assert!(shot.load_environment(b"invalid").is_err());
        shot.look("original", "hdri", 0., 60., false, 2.25).unwrap();
        let image = shot.scene.lighting.hdri.as_ref().unwrap();
        assert_eq!(image.dimensions(), (1, 1));
        assert_eq!(image.rotation(), 60_f32.to_radians());
        assert_eq!(image.strength(), 2.25);
    }

    #[test]
    fn floor_is_excluded_from_fit_and_hidden_below_the_model() {
        let mut shot = Shot::open("panel.obj", b"v 0 0 0\nv 1 0 0\nv 0 0 2\nf 1 2 3").unwrap();
        let camera = shot.sample(0., VIEW);
        shot.look("steel", "softbox", 0., 30., true, 1.).unwrap();
        let on_floor = shot.sample(0., VIEW);
        assert_eq!(on_floor.eye, camera.eye);
        assert_eq!(on_floor.target, camera.target);
        assert!(shot.scene.instances[1].visible);
        assert_eq!(shot.scene.lighting.areas.len(), 1);
        shot.sample(
            0.,
            View {
                pitch: -1.2,
                ..VIEW
            },
        );
        assert!(!shot.scene.instances[1].visible);
        shot.scene.validate().unwrap();
    }

    #[test]
    fn project_restore_validates_all_part_ids_before_replacing_finishes() {
        let mut shot = Shot::example("bearing").unwrap();
        shot.look("steel", "warm", 0., 0., false, 1.).unwrap();
        shot.part_finishes(r#"[[1,"copper"],[2,"inherit"],[3,"original"]]"#)
            .unwrap();
        assert_eq!(shot.scene.instances[0].material, Material::copper());
        assert_eq!(shot.scene.instances[1].material, Material::steel());
        assert_eq!(
            shot.scene.instances[2].material,
            shot.original.instances[2].material
        );
        for invalid in [
            r#"[[1,"glass"],[1,"steel"]]"#,
            r#"[[0,"inherit"]]"#,
            r#"[[1,"bad"]]"#,
            "null",
        ] {
            assert!(shot.part_finishes(invalid).is_err());
            assert_eq!(shot.scene.instances[0].material, Material::copper());
        }
    }

    #[test]
    fn product_panels_rotate_with_the_rig_and_restore_preset_defaults() {
        let mut shot = Shot::example("bearing").unwrap();
        let (lo, hi) = shot.original.bounds().unwrap();
        let center = (lo + hi) * 0.5;
        for name in ["focus", "strip", "catalog", "film-softbox"] {
            shot.look("original", name, 0., 0., false, 1.).unwrap();
            let preset = shot.scene.lighting.clone();
            assert_eq!(preset.areas.len(), 3);
            if name == "focus" {
                assert_eq!(preset.areas[0].shape, AreaShape::Ellipse);
                assert_ne!(preset.areas[0].spread, preset.areas[2].spread);
            }
            let panels = StudioLook {
                name,
                spread: Some(75.),
                light_shape: Some("ellipse"),
            };
            shot.look("original", panels, 0., 90., false, 1.).unwrap();
            shot.sample(0.3, VIEW);
            let rotation = Quat::from_rotation_y(90_f32.to_radians());
            for (panel, original) in shot.scene.lighting.areas.iter().zip(&preset.areas) {
                assert_eq!(panel.shape, AreaShape::Ellipse);
                assert!((panel.spread.to_degrees() - 75.).abs() < 1e-4);
                let expected = center + rotation * (original.center - center);
                assert!((panel.center - expected).length() < 1e-5);
            }
            shot.look("original", name, 0., 0., false, 1.).unwrap();
            assert_eq!(shot.scene.lighting, preset);
        }
    }

    #[test]
    fn invalid_panel_controls_preserve_the_last_valid_look() {
        let mut shot = Shot::example("bearing").unwrap();
        shot.look("steel", "focus", 0., 0., false, 1.).unwrap();
        let original = shot.scene.lighting.clone();
        for (name, spread, light_shape) in [
            ("original", Some(45.), None),
            ("softbox", None, Some("ellipse")),
            ("focus", Some(0.), None),
            ("strip", Some(181.), None),
            ("catalog", Some(f32::NAN), None),
            ("film-softbox", None, Some("circle")),
        ] {
            let panels = StudioLook {
                name,
                spread,
                light_shape,
            };
            assert!(shot.look("copper", panels, 0., 0., false, 1.).is_err());
            assert_eq!(shot.scene.lighting, original);
            assert_eq!(shot.scene.instances[0].material, Material::steel());
        }
    }

    #[test]
    fn strip_lights_face_the_model_and_rotate_together() {
        let mut shot = Shot::example("bearing").unwrap();
        let (lo, hi) = shot.original.bounds().unwrap();
        let center = (lo + hi) * 0.5;
        shot.look("original", "strips", 0., 0., false, 1.).unwrap();
        let first = shot.scene.lighting.areas.clone();
        assert_eq!(first.len(), 2);
        shot.look("original", "strips", 0., 90., false, 1.).unwrap();
        for (a, b) in first.iter().zip(&shot.scene.lighting.areas) {
            assert!(b.u.cross(b.v).dot(center - b.center) > 0.);
            assert!(b.u.length() < b.v.length() / 4.);
            assert!((a.center - b.center).length() > 0.1);
        }
        shot.scene.validate().unwrap();
    }
    #[test]
    fn material_changes_are_reversible_and_preserve_pose() {
        let mut shot = Shot::example("bearing").unwrap();
        shot.sample(0.42, VIEW);
        let pose = shot.scene.instances[0].transform;
        for preset in [
            "aluminum", "steel", "copper", "anodized", "plastic", "rubber", "glass",
        ] {
            shot.look(preset, "warm", -0.2, 75., true, 1.).unwrap();
            shot.scene.validate().unwrap();
            assert_eq!(
                shot.scene.instances.len(),
                shot.original.instances.len() + 1
            );
        }
        assert_eq!(shot.scene.instances[0].material, Material::glass());
        shot.look("original", "original", 0., 0., false, 1.)
            .unwrap();
        assert_eq!(shot.scene.instances.len(), shot.original.instances.len());
        assert_eq!(shot.scene.instances[0].transform, pose);
        assert_eq!(shot.scene.lighting, shot.original.lighting);
        for (a, b) in shot.scene.instances.iter().zip(&shot.original.instances) {
            assert_eq!(a.material, b.material);
        }
    }
}
