//! Optional bridge to a local Blender 4.2+ Cycles renderer.
//! The Rust host keeps the scene, picking buffers, compositing and export.
//! Blender runs out of process and returns premultiplied linear float EXR.
//! Set IRONSHOT_BLENDER to the executable if it is not on PATH.
//!
//! Rectangles and ellipses become Cycles area lamps, one per emitting side.
//! Skewed ellipses use their principal diameters. A sheared rectangle instead
//! uses a camera-invisible mesh with the same angular falloff, which can need
//! more samples than a native lamp for very narrow spreads.
//!
//! [Settings::shadow_caustics] enables Cycles' manifold next event estimation
//! (MNEE) for refractive shadows in renders and saved Blender scenes. It
//! applies to directional, point, spot and native area lamps. Environment
//! lighting and emissive meshes, including sheared cards, remain ordinary
//! emitters. Casters are selected per instance before texture modulation.
//!
//! ```no_run
//! use ironshot::{cycles::Cycles, demo, Frame, Renderer};
//! let scene = demo::scene()?;
//! let mut frame = Frame::new(1280, 720)?;
//! let mut engine = Cycles::default();
//! engine.render_frame(&scene, &demo::camera(frame.aspect()), &mut frame)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
use crate::{Camera, Frame, Projection, Rasterizer, RenderError, Renderer, Scene};
use anyhow::{Context, Result, bail, ensure};
use glam::Vec3;
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdout, Command, Stdio},
};
use tempfile::TempDir;

#[derive(Clone, Debug)]
pub struct Settings {
    pub blender: OsString,
    pub samples: u32,
    pub bounces: u32,
    pub gpu: bool,
    pub denoise: bool,
    pub adaptive: bool,
    pub transparent: bool,
    /// Enable Cycles shadow caustics. Instances with positive material
    /// transmission cast caustics. Other instances receive them.
    pub shadow_caustics: bool,
    pub seed: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            blender: std::env::var_os("IRONSHOT_BLENDER").unwrap_or_else(|| "blender".into()),
            samples: 64,
            bounces: 8,
            gpu: false,
            denoise: true,
            adaptive: false,
            transparent: false,
            shadow_caustics: false,
            seed: 0,
        }
    }
}

/// One reusable Blender process per renderer. Dropping it closes its input.
#[derive(Default)]
pub struct Cycles {
    pub settings: Settings,
    worker: Option<Worker>,
    preview: Rasterizer,
}

impl Cycles {
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            ..Self::default()
        }
    }

    /// Write an editable, packed snapshot of the current pose and lighting.
    pub fn save_blend(
        &mut self,
        scene: &Scene,
        camera: &Camera,
        size: [u32; 2],
        path: impl AsRef<Path>,
    ) -> Result<()> {
        let dir = self.submit(scene, camera, size, true, None)?;
        fs::copy(dir.join("scene.blend"), path)?;
        Ok(())
    }

    /// Save a packed Blender scene with an editable object transform timeline.
    pub fn save_animation(
        &mut self,
        clip: &crate::export::TransformClip,
        camera: &Camera,
        size: [u32; 2],
        path: impl AsRef<Path>,
    ) -> Result<()> {
        let dir = self.submit(clip.scene(), camera, size, true, Some(clip))?;
        fs::copy(dir.join("scene.blend"), path)?;
        Ok(())
    }

    fn submit(
        &mut self,
        scene: &Scene,
        camera: &Camera,
        size: [u32; 2],
        save: bool,
        clip: Option<&crate::export::TransformClip>,
    ) -> Result<&Path> {
        crate::renderer::validate(scene, camera)?;
        ensure!(
            size.iter().all(|d| (4..=65536).contains(d)),
            "Cycles needs dimensions from 4 to 65536"
        );
        let settings = &self.settings;
        ensure!(
            (1..=16_777_216).contains(&settings.samples) && settings.bounces <= 1024,
            "invalid Cycles sampling settings"
        );
        if self
            .worker
            .as_ref()
            .is_none_or(|w| w.binary != settings.blender)
        {
            self.worker = Some(Worker::start(&settings.blender)?);
        }
        let w = self.worker.as_mut().unwrap();
        let dir = w.tmp.path();
        let glb = match clip {
            Some(c) => c.glb()?,
            None => crate::export::glb(scene)?,
        };
        fs::write(dir.join("model.glb"), glb)?;
        if w.lighting.as_ref() != Some(&scene.lighting) {
            bake_dome(dir, &scene.lighting)?;
            w.lighting = Some(scene.lighting.clone());
        }
        let mut job = describe(scene, camera, size, settings, save);
        if let Some(clip) = clip {
            job["fps"] = json!(clip.fps());
            job["frames"] = json!(clip.frames());
            job["animated_camera"] = json!(
                clip.cameras()
                    .iter()
                    .position(|view| view.camera == *camera)
            );
        }
        fs::write(dir.join("job.json"), serde_json::to_vec(&job)?)?;
        if let Err(err) = w.run() {
            self.worker = None;
            return Err(err);
        }
        Ok(self.worker.as_ref().unwrap().tmp.path())
    }

    fn draw(&mut self, scene: &Scene, camera: &Camera, frame: &mut Frame) -> Result<()> {
        let (width, height) = (frame.width() as usize, frame.height() as usize);
        let path = self
            .submit(scene, camera, [width as u32, height as u32], false, None)?
            .join("frame.exr");
        let image = exr::prelude::read_first_rgba_layer_from_file(
            path,
            |size, _| (size.width(), vec![[0f32; 4]; size.area()]),
            |(stride, pixels), p, (r, g, b, a): (f32, f32, f32, f32)| {
                pixels[p.y() * *stride + p.x()] = [r, g, b, a]
            },
        )?;
        ensure!(
            image.layer_data.size.width() == width && image.layer_data.size.height() == height,
            "unexpected Cycles output size"
        );
        // Keep exact center-hit body and face keys, even for glass.
        self.preview.render(scene, camera, frame);
        let mut planes = frame.planes_mut();
        for (i, [r, g, b, a]) in image
            .layer_data
            .channel_data
            .pixels
            .1
            .into_iter()
            .enumerate()
        {
            let alpha = a.clamp(0., 1.);
            let rgb = if alpha > 0. {
                Vec3::new(r, g, b) / alpha
            } else {
                Vec3::ZERO
            };
            let mut rgba = scene.lighting.rgba(rgb);
            rgba[3] = (alpha * 255.).round() as u8;
            planes.rgba[4 * i..4 * i + 4].copy_from_slice(&rgba);
            if let Some(linear) = &mut planes.linear {
                linear[i] = rgb;
            }
        }
        Ok(())
    }
}

impl Renderer for Cycles {
    fn render_frame(
        &mut self,
        scene: &Scene,
        camera: &Camera,
        frame: &mut Frame,
    ) -> Result<(), RenderError> {
        self.draw(scene, camera, frame)
            .map_err(|e| RenderError::Backend(e.into_boxed_dyn_error()))
    }
}

fn xyz(v: Vec3) -> [f32; 3] {
    [v.x, -v.z, v.y]
}

fn describe(scene: &Scene, c: &Camera, size: [u32; 2], s: &Settings, save: bool) -> Value {
    let l = &scene.lighting;
    let (ortho, extent) = match c.projection {
        Projection::Perspective { fov_y } => (false, 2. * (fov_y * 0.5).tan()),
        Projection::Orthographic { height } => (true, height),
    };
    let punctual = l
        .punctual
        .iter()
        .map(|light| {
            json!({
                "position": xyz(light.position),
                "intensity": light.intensity.to_array(),
                "range": light.range,
                "cone": light.spot.map(|s| (xyz(s.direction), s.inner, s.outer)),
            })
        })
        .collect::<Vec<_>>();
    let suns = l
        .lights
        .iter()
        .map(|d| json!([xyz(d.direction), d.radiance.to_array()]))
        .collect::<Vec<_>>();
    let areas = l
        .areas
        .iter()
        .map(|a| {
            json!({
                "center": xyz(a.center), "u": xyz(a.u), "v": xyz(a.v),
                "ellipse": a.shape == crate::shading::AreaShape::Ellipse,
                "spread": a.spread, "profile": a.spread_coefficients(),
                "rgb": a.radiance.to_array(), "two_sided": a.two_sided
            })
        })
        .collect::<Vec<_>>();
    let parts = scene
        .instances
        .iter()
        .filter(|p| p.visible)
        .map(|p| {
            let m = p.material;
            (
                p.id.to_string(),
                json!({
                    "caustics_caster":m.transmission > 0.,
                    "anisotropy":m.anisotropy, "subsurface":m.subsurface,
                    "coat":m.clearcoat,"coat_roughness":m.coat_roughness,"coat_ior":m.coat_ior,
                    "absorption":m.absorption.to_array(),"scatter":m.scattering,"phase":m.phase_g,
                }),
            )
        })
        .collect::<serde_json::Map<_, _>>();
    json!({
        "size":size,"save":save,"gpu":s.gpu,"samples":s.samples,"bounces":s.bounces,
        "shadow_caustics":s.shadow_caustics,
        "denoise":s.denoise,"adaptive":s.adaptive,"seed":s.seed & 0x7fff_ffff,
        "transparent":s.transparent, "eye":xyz(c.eye),"up":xyz(c.up),"forward":xyz(c.forward()),
        "near":c.near,"far":c.far,"ortho":ortho,"extent":extent,"radius":c.lens_radius,
        "focus":c.focus_distance.unwrap_or_else(||c.eye.distance(c.target)),
        "suns":suns,"punctual":punctual,"areas":areas,"materials":parts,"background":l.background.to_array(),
        "ambient":l.ambient.to_array(),"dome":l.hdri.is_some()||l.studio.is_some(),"exposure":l.exposure
    })
}

// Pre-rotate the studio and HDR image into Blender's equirectangular basis.
fn bake_dome(dir: &Path, l: &crate::Lighting) -> Result<()> {
    if l.hdri.is_none() && l.studio.is_none() {
        return Ok(());
    }
    let (w, h) = l.hdri.as_ref().map_or((1024, 512), |m| m.dimensions());
    let w = w.clamp(1024, 8192) as usize;
    let h = h.clamp(512, 4096) as usize;
    exr::prelude::write_rgb_file(dir.join("world.exr"), w, h, |x, y| {
        let a = (0.5 - (x as f32 + 0.5) / w as f32) * std::f32::consts::TAU;
        let b = (y as f32 + 0.5) / h as f32 * std::f32::consts::PI;
        let d = Vec3::new(a.cos() * b.sin(), b.cos(), -a.sin() * b.sin());
        let v = l.environment(d);
        (v.x, v.y, v.z)
    })?;
    Ok(())
}

struct Worker {
    lighting: Option<crate::Lighting>,
    binary: OsString,
    tmp: TempDir,
    child: Child,
    stdout: BufReader<ChildStdout>,
}

impl Worker {
    fn start(binary: &OsString) -> Result<Self> {
        let tmp = tempfile::tempdir()?;
        let script = tmp.path().join("render.py");
        fs::write(&script, include_str!("cycles.py"))?;
        let mut child = Command::new(binary)
            .args([
                "--background",
                "--factory-startup",
                "--disable-autoexec",
                "--python-exit-code",
                "1",
                "--python",
            ])
            .arg(script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("Install Blender 4.2+ and set IRONSHOT_BLENDER to the executable")?;
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Ok(Self {
            binary: binary.clone(),
            lighting: None,
            tmp,
            child,
            stdout,
        })
    }

    fn run(&mut self) -> Result<()> {
        writeln!(self.child.stdin.as_mut().unwrap(), "render")?;
        let mut line = Vec::new();
        let mut tail = std::collections::VecDeque::new();
        loop {
            line.clear();
            if self.stdout.read_until(b'\n', &mut line)? == 0 {
                let status = self.child.wait()?;
                bail!(
                    "Cycles worker exited with {status}\n{}",
                    tail.into_iter().collect::<String>()
                );
            }
            let s = String::from_utf8_lossy(&line);
            if s.trim() == "IRONSHOT_DONE" {
                return Ok(());
            }
            if s.starts_with("IRONSHOT_DEVICE") {
                eprint!("{s}");
            }
            if tail.len() == 12 {
                tail.pop_front();
            }
            tail.push_back(s.into_owned());
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = std::io::copy(&mut self.stdout, &mut std::io::sink());
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shading::AreaLight;

    #[test]
    fn shadow_caustics_are_opt_in_and_follow_each_instance_material() {
        use crate::{Instance, Material, geometry};

        let mut scene = Scene::default();
        let mesh = std::sync::Arc::new(geometry::cuboid(Vec3::ONE).unwrap());
        let glass = scene.push(Instance::new(
            mesh.clone(),
            Material {
                transmission: 0.25,
                ..Material::glass()
            },
        ));
        let solid = scene.push(Instance::new(mesh.clone(), Material::default()));
        let mut hidden = Instance::new(mesh, Material::glass());
        hidden.visible = false;
        scene.push(hidden);
        let camera = Camera::default();
        let mut settings = Settings::default();
        let ordinary = describe(&scene, &camera, [32, 24], &settings, false);
        assert_eq!(ordinary["shadow_caustics"], false);
        settings.shadow_caustics = true;
        for save in [false, true] {
            let job = describe(&scene, &camera, [32, 24], &settings, save);
            assert_eq!(job["shadow_caustics"], true);
            let parts = job["materials"].as_object().unwrap();
            assert_eq!(parts.len(), 2);
            assert_eq!(parts[&glass.to_string()]["caustics_caster"], true);
            assert_eq!(parts[&solid.to_string()]["caustics_caster"], false);
        }
    }

    #[test]
    fn area_job_converts_world_basis_without_losing_skew() {
        let mut scene = Scene::default();
        let mut light = AreaLight::ellipse(
            Vec3::new(1., 2., 3.),
            Vec3::X * 2.,
            Vec3::X + Vec3::Z,
            Vec3::new(4., 2., 1.),
        )
        .with_spread(1.);
        light.two_sided = true;
        scene.lighting.areas.push(light);
        let job = describe(
            &scene,
            &Camera::default(),
            [8, 8],
            &Settings::default(),
            false,
        );
        let panel = &job["areas"][0];
        assert_eq!(panel["center"], json!([1., -3., 2.]));
        assert_eq!(panel["u"], json!([2., 0., 0.]));
        assert_eq!(panel["v"], json!([1., -1., 0.]));
        assert_eq!(panel["ellipse"], true);
        assert_eq!(panel["two_sided"], true);
        assert_eq!(panel["spread"], 1.);
        assert_eq!(panel["profile"], json!(light.spread_coefficients()));
        assert_eq!(panel["rgb"], json!([4., 2., 1.]));
    }
}
