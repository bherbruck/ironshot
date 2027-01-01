use super::{
    Shot, View,
    surface::{Pass, SurfaceRenderer},
};
use crate::{Camera, Frame, Rasterizer};
use wasm_bindgen::{Clamped, prelude::*};
use web_sys::{HtmlCanvasElement, ImageData};

/// Return `[required_source_frames, ordinal0, seconds0, ordinal1, seconds1, ...]`.
/// The final pair is the exclusive end of the clip. Its ordinal can equal
/// the source length and must not be used to decode an image.
#[wasm_bindgen]
pub fn ramp_clock(
    json: &str,
    n: u32,
    d: u32,
    first: u32,
    duration: u32,
) -> Result<Vec<f64>, JsValue> {
    crate::plate::ramp::browser_clock(json, n, d, first, duration)
        .map_err(|e| JsValue::from_str(&format!("{e:#}")))
}

/// Absolute fractional positions of the box shutter taps, in frame order.
/// Average all taps in linear light, including repeated timestamps at zero.
#[wasm_bindgen]
pub fn shutter_frames(
    frame: u32,
    n: u32,
    d: u32,
    samples: u8,
    degrees: u16,
) -> Result<Vec<f64>, JsValue> {
    use crate::animation::{FrameRate, Shutter, ShutterKernel};

    let rate = FrameRate::new(n, d).map_err(|e| e.to_string())?;
    let shutter = Shutter::new(samples, degrees, ShutterKernel::Box).map_err(|e| e.to_string())?;
    let frame = u64::from(frame);
    Ok(shutter
        .samples(rate, frame)
        .map(|(time, _)| rate.sample_frame(frame, time))
        .collect())
}

/// Encode straight RGBA before a canvas premultiplies it in eight bits.
/// At low coverage that round trip can discard most of a channel's precision.
pub(crate) fn still_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, JsValue> {
    use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};

    if width == 0 || height == 0 || u64::from(width) * u64::from(height) * 4 != rgba.len() as u64 {
        return Err("No completed frame to export".into());
    }
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(rgba, width, height, ExtendedColorType::Rgba8)
        .map_err(|e| e.to_string())?;
    Ok(png)
}

/// A reusable, CPU or WebGPU ready animation. The device has a separate lifetime.
#[wasm_bindgen]
pub struct Player {
    shot: Shot,
    camera: Camera,
    cpu: Rasterizer,
    frame: Option<Frame>,
}
impl Player {
    pub(crate) fn composite_frame(
        &mut self,
        width: u32,
        height: u32,
        transparent: bool,
    ) -> anyhow::Result<Frame> {
        let scene = &self.shot.scene;
        let mut frame = Frame::new(width, height)?;
        frame.enable_linear();
        if transparent {
            self.cpu.render_transparent(scene, &self.camera, &mut frame);
        } else {
            self.cpu.render(scene, &self.camera, &mut frame);
        }
        let gain = scene.lighting.exposure.exp2();
        for c in frame.planes_mut().linear.unwrap() {
            *c *= gain;
        }
        Ok(frame)
    }
}
#[wasm_bindgen]
impl Player {
    #[wasm_bindgen(constructor)]
    pub fn new(name: &str) -> Result<Player, JsValue> {
        let shot = Shot::example(name)?;
        Ok(Self {
            shot,
            camera: Camera::default(),
            cpu: Rasterizer::default(),
            frame: None,
        })
    }

    pub fn example(&mut self, name: &str) -> Result<(), JsValue> {
        self.shot = Shot::example(name)?;
        Ok(())
    }

    pub fn open(&mut self, name: &str, bytes: &[u8], scene: Option<usize>) -> Result<(), JsValue> {
        self.shot = Shot::open_scene(name, bytes, scene)?;
        Ok(())
    }

    pub fn open_film(
        &mut self,
        name: &str,
        bytes: &[u8],
        scene: Option<usize>,
        clip: Option<usize>,
        variant: Option<usize>,
    ) -> Result<(), JsValue> {
        let model = super::model::open(
            name,
            bytes,
            scene,
            super::model::Playback::Film { clip, variant },
        )?;
        self.shot = Shot::from_model(model)?;
        Ok(())
    }
    /// For mixed footage, defer the common output transform to the compositor.
    pub fn defer_grade(&mut self) {
        self.shot.original.lighting.tone_map = crate::shading::ToneMap::Clip;
        self.shot.scene.lighting.tone_map = crate::shading::ToneMap::Clip;
    }
    pub fn film_settings(&mut self, world: bool, z_up: bool, grade: &str) -> Result<(), JsValue> {
        self.shot.film_settings(world, z_up, grade)?;
        Ok(())
    }
    pub fn scene_index(&self) -> Option<usize> {
        self.shot.rig.scene
    }
    pub fn scene_count(&self) -> usize {
        self.shot.rig.scenes.len()
    }
    pub fn scene_name(&self, index: usize) -> Option<String> {
        self.shot.rig.scenes.get(index).cloned()
    }
    pub fn camera_index(&self) -> Option<usize> {
        self.shot.rig.camera
    }
    pub fn camera_count(&self) -> usize {
        self.shot.rig.cameras.len()
    }
    pub fn camera_name(&self, index: usize) -> Option<String> {
        self.shot.rig.cameras.get(index)?.name.clone()
    }
    pub fn select_camera(&mut self, index: Option<usize>) -> Result<(), JsValue> {
        self.shot.select_camera(index)?;
        Ok(())
    }

    pub fn clip_count(&self) -> usize {
        self.shot.animation().map_or(0, |clip| clip.len())
    }
    pub fn clip_index(&self) -> Option<usize> {
        self.shot.animation().map(|clip| clip.index)
    }
    pub fn clip_name(&self, index: usize) -> Option<String> {
        self.shot.animation()?.name(index).map(str::to_owned)
    }
    /// Time of the last authored key in seconds. Zero means a single pose.
    pub fn clip_duration(&self) -> Option<f32> {
        self.shot.animation().map(|clip| clip.motion.duration())
    }
    pub fn select_clip(&mut self, index: usize) -> Result<(), JsValue> {
        self.shot.select_clip(index)?;
        Ok(())
    }

    pub fn parts(&self) -> usize {
        self.shot.original.instances.len()
    }

    /// Set image shifts as fractions of the viewport and roll in radians.
    /// The turntable switch affects only static local models. Call before pose.
    pub fn framing(&mut self, x: f32, y: f32, roll: f32, turntable: bool) -> Result<(), JsValue> {
        if !(-1.0..=1.0).contains(&x) || !(-1.0..=1.0).contains(&y) || !roll.is_finite() {
            return Err("Invalid camera framing".into());
        }
        self.shot.framing = super::view::Framing {
            shift: glam::vec2(x, y),
            roll,
            fixed: !turntable,
        };
        Ok(())
    }
    pub fn environment(&mut self, bytes: &[u8]) -> Result<(), JsValue> {
        self.shot.load_environment(bytes)?;
        Ok(())
    }
    pub fn triangles(&self) -> usize {
        self.shot
            .original
            .instances
            .iter()
            .map(|i| i.mesh.indices().len())
            .sum()
    }

    pub fn part_finish(&mut self, id: u32, finish: &str) -> Result<(), JsValue> {
        self.shot.part_finish(id, finish)?;
        Ok(())
    }

    /// Replace all overrides using a JSON list of [part ID, finish] pairs.
    pub fn part_finishes(&mut self, json: &str) -> Result<(), JsValue> {
        self.shot.part_finishes(json)?;
        Ok(())
    }

    pub fn clear_part_finishes(&mut self) {
        self.shot.clear_part_finishes();
    }

    /// Select the assembly's default material and lighting. Native film
    /// rigs optionally override the full beam angle in degrees and shape.
    #[allow(clippy::too_many_arguments)]
    pub fn look(
        &mut self,
        finish: &str,
        studio: &str,
        exposure: f32,
        angle: f32,
        floor: bool,
        strength: Option<f32>,
        spread: Option<f32>,
        light_shape: Option<String>,
    ) -> Result<(), JsValue> {
        self.shot.look(
            finish,
            super::look::StudioLook {
                name: studio,
                spread,
                light_shape: light_shape.as_deref(),
            },
            exposure,
            angle,
            floor,
            strength.unwrap_or(1.),
        )?;
        Ok(())
    }

    /// Set aperture diameter and axial focus as fractions of target distance.
    pub fn lens(&mut self, aperture: f32, focus: f32) -> Result<(), JsValue> {
        super::lens::configure(&mut self.camera, aperture, focus)?;
        Ok(())
    }

    /// Return normalized focus distance for a top-left-origin viewport pick.
    pub fn focus_at(&self, aspect: f32, x: f32, y: f32) -> Option<f32> {
        self.hit(aspect, x, y).map(|hit| hit.focus)
    }

    /// Select the nearest visible model instance. The floor is excluded.
    pub fn part_at(&self, aspect: f32, x: f32, y: f32) -> Option<u32> {
        self.hit(aspect, x, y).map(|hit| hit.part)
    }

    fn hit(&self, aspect: f32, x: f32, y: f32) -> Option<super::lens::Hit> {
        let shot = &self.shot;
        super::lens::pick(
            &shot.scene.instances[..shot.original.instances.len()],
            &self.camera,
            aspect,
            glam::vec2(x, y),
        )
    }

    pub fn pose(
        &mut self,
        phase: f64,
        aspect: f32,
        yaw: f32,
        pitch: f32,
        zoom: f32,
        ortho: bool,
    ) -> Result<(), JsValue> {
        if !(phase as f32).is_finite()
            || ![aspect, yaw, pitch, zoom].into_iter().all(f32::is_finite)
            || aspect <= 0.
            || zoom <= 0.
        {
            return Err("Invalid view".into());
        }
        self.camera = self.shot.sample(
            phase,
            View {
                aspect,
                yaw,
                pitch,
                zoom,
                ortho,
            },
        );
        if !self.camera.is_valid() {
            return Err("Invalid camera for these model bounds".into());
        }
        Ok(())
    }

    pub fn pixels(&mut self, width: u32, height: u32) -> Result<ImageData, JsValue> {
        if width.saturating_mul(height) > 8_388_608 {
            return Err("Canvas exceeds eight megapixels".into());
        }
        if self
            .frame
            .as_ref()
            .is_none_or(|f| f.width() != width || f.height() != height)
        {
            self.frame = Some(Frame::new(width, height).map_err(|e| e.to_string())?);
        }
        let frame = self.frame.as_mut().unwrap();
        self.cpu.render(&self.shot.scene, &self.camera, frame);
        ImageData::new_with_u8_clamped_array_and_sh(Clamped(frame.rgba()), width, height)
    }
}

#[wasm_bindgen]
pub struct WebGpu(SurfaceRenderer);

/// A decoded, scene-linear RGB(A) plane. Reuse for repeated frames and call
/// free() when the last visible shot using this source leaves the edit.
#[wasm_bindgen]
pub struct LinearPlate {
    image: super::montage::linear::Image,
}
impl LinearPlate {
    pub(crate) fn from_frame(frame: Frame) -> Result<Self, JsValue> {
        Ok(Self {
            image: super::montage::linear::Image::from_frame(frame)?,
        })
    }

    pub(crate) fn pixels(&self) -> (usize, &[[f32; 4]]) {
        (self.image.width, &self.image.pixels)
    }
}

#[wasm_bindgen]
impl LinearPlate {
    /// Straight linear RGBA for a reusable constant plate.
    pub fn solid(color: &[f32]) -> Result<Self, JsValue> {
        let [r, g, b, a] = *color else {
            return Err("Expected a four-channel solid color.".into());
        };
        if !color.iter().all(|x| (0.0..=1.0).contains(x)) {
            return Err("Solid channels must be between zero and one.".into());
        }
        Ok(Self {
            image: super::montage::linear::Image {
                width: 1,
                pixels: vec![[r * a, g * a, b * a, a]],
            },
        })
    }

    pub fn inspect(kind: &str, bytes: &[u8]) -> Result<String, JsValue> {
        Ok(super::montage::linear::Image::inspect(kind, bytes)?)
    }

    #[wasm_bindgen(constructor)]
    pub fn new(kind: &str, bytes: &[u8], pass: &str) -> Result<Self, JsValue> {
        Ok(Self {
            image: super::montage::linear::Image::decode(kind, bytes, pass)?,
        })
    }
}

/// Reusable storage for one output frame and an optional overlapping pair.
#[wasm_bindgen]
#[derive(Default)]
pub struct FrameMixer {
    mixer: super::montage::Mixer,
    width: u32,
    height: u32,
}

#[wasm_bindgen]
impl FrameMixer {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn begin(&mut self, width: u32, height: u32) -> Result<(), JsValue> {
        self.mixer.begin(width, height)?;
        self.width = width;
        self.height = height;
        Ok(())
    }
    pub fn render(
        &mut self,
        player: &mut Player,
        transparent: bool,
        operation: &str,
        amount: f32,
        opacity: f32,
    ) -> Result<(), JsValue> {
        self.mixer.render(
            &mut player.cpu,
            &player.shot.scene,
            &player.camera,
            transparent,
        )?;
        self.mixer.submit(operation, amount, opacity)?;
        Ok(())
    }
    pub fn grade(&mut self, name: &str) -> Result<(), JsValue> {
        self.mixer.grade(name)?;
        Ok(())
    }
    /// Placement is [center_x, center_y, scale, transition_fraction, opacity, exposure_ev].
    /// Optionally append a normalized [left, top, width, height] crop rectangle.
    pub fn plate(
        &mut self,
        rgba: &[u8],
        width: usize,
        fit: &str,
        placement: &[f32],
        operation: &str,
    ) -> Result<(), JsValue> {
        self.mixer.plate(rgba, width, fit, placement, operation)?;
        Ok(())
    }
    pub fn linear_plate(
        &mut self,
        source: &LinearPlate,
        fit: &str,
        placement: &[f32],
        operation: &str,
    ) -> Result<(), JsValue> {
        self.mixer
            .linear_plate(&source.image, fit, placement, operation)?;
        Ok(())
    }
    pub fn capture(
        &mut self,
        rgba: &[u8],
        operation: &str,
        amount: f32,
        opacity: f32,
    ) -> Result<(), JsValue> {
        self.mixer.capture(rgba, operation, amount, opacity)?;
        Ok(())
    }
    pub fn png(&self) -> Result<Vec<u8>, JsValue> {
        still_png(self.width, self.height, &self.mixer.output)
    }

    pub fn finish(&mut self, flatten: bool) -> Result<ImageData, JsValue> {
        ImageData::new_with_u8_clamped_array_and_sh(
            Clamped(self.mixer.finish(flatten)?),
            self.width,
            self.height,
        )
    }
}

/// An isolated still. Append the returned chunks in order until all rows
/// have been written, or drop the job after an awaited chunk to cancel.
#[wasm_bindgen]
pub struct LightPassExport(crate::gpu::trace::LightExport);

#[wasm_bindgen]
impl LightPassExport {
    pub async fn next_band(&mut self) -> Result<Vec<u8>, JsValue> {
        self.0.next().await
    }
    pub fn rows_written(&self) -> u32 {
        self.0.rows_written
    }
}

#[wasm_bindgen]
impl WebGpu {
    pub async fn attach(canvas: HtmlCanvasElement) -> Result<WebGpu, JsValue> {
        Ok(Self(SurfaceRenderer::new(canvas).await?))
    }
    pub fn draw(&mut self, player: &Player, width: u32, height: u32) -> Result<(), JsValue> {
        self.0.draw(
            &player.shot.scene,
            &player.camera,
            width,
            height,
            Pass::Preview,
        )?;
        Ok(())
    }
    pub fn trace_error(&self) -> Option<String> {
        self.0.trace_error()
    }
    pub fn light_passes(
        &self,
        player: &Player,
        width: u32,
        height: u32,
        samples: u32,
        transparent: bool,
    ) -> Result<LightPassExport, JsValue> {
        Ok(LightPassExport(self.0.light_export(
            &player.shot.scene,
            &player.camera,
            [width, height],
            samples,
            transparent,
        )?))
    }
    pub fn transparent(&mut self, enabled: bool) {
        self.0.transparent(enabled);
    }
    /// Filter the progressive display without discarding or altering its
    /// samples. Call `snapshot` to present immediately, even after convergence.
    /// Raster frames and additive light-pass exports stay unfiltered.
    pub fn set_denoise(&mut self, enabled: bool) -> Result<(), JsValue> {
        self.0.set_denoise(enabled)?;
        Ok(())
    }
    /// Render one raster frame for immediate canvas readback. Unlike an
    /// interactive draw, this reports a timeout instead of skipping a frame.
    pub fn capture(&mut self, player: &Player, width: u32, height: u32) -> Result<(), JsValue> {
        self.0.draw(
            &player.shot.scene,
            &player.camera,
            width,
            height,
            Pass::Capture,
        )?;
        Ok(())
    }
    pub fn bounces(&mut self, depth: u32) -> Result<(), JsValue> {
        self.0.bounces(depth)?;
        Ok(())
    }
    pub fn guiding(&mut self, paths: u32) -> Result<(), JsValue> {
        self.0.guiding(paths)?;
        Ok(())
    }
    pub fn guiding_cells(&self) -> usize {
        self.0.guiding_cells()
    }
    /// Enable refractive caustics. Zero photons disables the pass. A zero
    /// radius selects a kernel from the glass geometry and launch budget.
    pub fn caustics(&mut self, photons: u32, radius: f32) -> Result<(), JsValue> {
        self.0.caustics(photons, radius)?;
        Ok(())
    }
    pub fn caustic_launches(&self) -> u32 {
        self.0.caustic_launches()
    }
    pub fn caustic_radius(&self) -> Option<f32> {
        self.0.caustic_radius()
    }
    pub fn refine(&mut self, player: &Player, width: u32, height: u32) -> Result<u32, JsValue> {
        Ok(self.0.draw(
            &player.shot.scene,
            &player.camera,
            width,
            height,
            Pass::Refine,
        )?)
    }
    pub fn snapshot(&mut self, player: &Player, width: u32, height: u32) -> Result<(), JsValue> {
        self.0.draw(
            &player.shot.scene,
            &player.camera,
            width,
            height,
            Pass::Snapshot,
        )?;
        Ok(())
    }
}
