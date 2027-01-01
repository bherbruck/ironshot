//! A windy autumn evening over a mountain lake.
//!
//! cargo run --release --example nature -- storm.png
//! cargo run --release --example nature -- storm.gif

use ironshot::{
    Camera, DirectionalLight, Frame, Instance, Material, Mesh, Projection, Rasterizer, Scene,
    geometry,
    glam::{Mat4, Vec3, vec2, vec3},
    nature::{ArcChannel, ArcFlash, Discharge, Tree, TreePalette, TreeSpec, TreeSpecies, TreeWind},
    post::PostProcess,
    texture::{Texture, TextureMap, TextureSet, Wrap},
};
use std::{error::Error, time::Duration};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn hash(x: i32, y: i32) -> f32 {
    let h = (x as u32).wrapping_mul(0x5928_1ce7) ^ (y as u32).wrapping_mul(0x9e37_79b9);
    let h = (h ^ (h >> 16)).wrapping_mul(0x68bc_21eb);
    let h = (h ^ (h >> 13)).wrapping_mul(0x02e5_be93);
    (h >> 8) as f32 / 16777216.
}

fn noise(x: f32, y: f32) -> f32 {
    let i = x.floor() as i32;
    let j = y.floor() as i32;
    let curve = |t: f32| t * t * (3. - 2. * t);
    let (s, t) = (curve(x - x.floor()), curve(y - y.floor()));
    let row = |j| hash(i, j) * (1. - s) + hash(i + 1, j) * s;
    row(j) * (1. - t) + row(j + 1) * t
}

fn glow(emission: Vec3) -> Material {
    Material {
        albedo: Vec3::ZERO,
        base_ior: 1.,
        emission,
        ..Default::default()
    }
}

// A procedural cloud deck and warm horizon. Only this distant background
// is a texture. Tree, mountains, plasma channels and shoreline are meshes.
fn sky() -> Result<Instance> {
    let mut bytes = Vec::new();
    for j in 0..720 {
        let y = 10.75 - j as f32 * 13.5 / 720.;
        for i in 0..1280 {
            let x = i as f32 * 24. / 1280. - 12.;
            let mut cloud = 0.;
            for k in 0..7 {
                let frequency = 2_f32.powi(k);
                cloud += (noise(x * 0.16 * frequency, (y * 0.37 + x * 0.04) * frequency) - 0.5)
                    / frequency.powf(0.85);
            }
            let t = (y * 0.09 + 0.05 * cloud).clamp(0., 1.);
            let horizon = vec3(246., 135., 91.);
            let dusk = vec3(90., 78., 141.);
            let night = vec3(9., 22., 56.);
            let mut c = horizon
                .lerp(dusk, (t * 2.2).min(1.))
                .lerp(night, (t * 1.43 - 0.42).max(0.));
            c *= 1. - cloud * 0.5;
            let halo = ((x - 4.) * 0.19).powi(2) + ((y - 6.) * 0.15).powi(2);
            c += vec3(8., 44., 89.) * (-halo).exp() * (1. - 0.9 * cloud);
            if y > 4. && hash(i, j) > 0.99955 {
                c += Vec3::splat(128. * hash(i + 7, j + 5));
            }
            if y < -0.62 {
                let ripple = noise(x * 4., y * 103.) + 0.6 * noise(x * 1.4, y * 70.);
                let path = ((x - 5.6) * 0.57 + (ripple - 0.83) * 0.94).powi(2);
                c = vec3(44., 44., 85.) * (0.7 + 0.6 * ripple)
                    + vec3(56., 116., 158.) * (-path).exp() * ripple.powi(3);
            }
            let [r, g, b] = c.to_array().map(|c| c as u8);
            bytes.extend([r, g, b, 255]);
        }
    }
    let mut map = TextureMap::new(Texture::from_rgba8(1280, 720, bytes)?);
    map.wrap_u = Wrap::Clamp;
    map.wrap_v = Wrap::Clamp;
    let plane = Mesh::new(
        vec![
            vec3(-12., -2.75, -20.),
            vec3(12., -2.75, -20.),
            vec3(12., 10.75, -20.),
            vec3(-12., 10.75, -20.),
        ],
        vec![[0, 1, 2], [0, 2, 3]],
    )?
    .with_uvs(vec![vec2(0., 1.), vec2(1., 1.), vec2(1., 0.), vec2(0., 0.)])?;
    Ok(
        Instance::new(plane, glow(Vec3::ONE)).with_textures(TextureSet {
            emission: Some(map),
            ..Default::default()
        }),
    )
}

fn ridge(depth: f32, bottom: f32, color: Vec3, contour: impl Fn(f32) -> f32) -> Result<Instance> {
    let mut points = Vec::new();
    let mut faces = Vec::new();
    for i in 0..=720 {
        let x = i as f32 / 30. - 12.;
        points.extend([
            vec3(x, bottom, depth),
            vec3(x, contour(x).max(bottom), depth),
        ]);
        let j = 2 * i;
        if i != 0 {
            faces.extend([[j - 2, j, j + 1], [j - 2, j + 1, j - 1]]);
        }
    }
    Ok(Instance::new(Mesh::new(points, faces)?, glow(color)))
}

fn landscape() -> Result<Scene> {
    let mut scene = Scene::default();
    scene.push(sky()?);
    for (i, color) in [
        vec3(0.122, 0.078, 0.173),
        vec3(0.059, 0.041, 0.105),
        vec3(0.023, 0.022, 0.058),
        vec3(0.008, 0.011, 0.026),
    ]
    .into_iter()
    .enumerate()
    {
        let k = i as f32;
        scene.push(ridge(-16. + k, -0.63, color, |x| {
            let h = (0..7)
                .map(|j| {
                    let f = 2_f32.powi(j);
                    (noise(x * 0.21 * f + 17. * k, 3.13 + k) - 0.4) / f.powf(0.93)
                })
                .sum::<f32>();
            -0.48 + (4. - k) * (0.63 + h * 0.81 - 0.32 * (-0.07 * (x - 4.).powi(2)).exp())
        })?);
    }
    // The near headland supports the main tree. Small conifers recede
    // along the far shore, sharing a single generated model.
    let mound = |x: f32| {
        0.45 - 0.066 * (x + 6.6).powi(2) + 0.31 * noise(x * 1.3, 0.) + 0.12 * noise(x * 9., 0.)
    };
    let bank = vec3(0.004, 0.004, 0.01);
    scene.push(ridge(5., -2.75, bank, mound)?);
    let mut grass = Vec::new();
    let mut blades = Vec::new();
    for i in 0..1650 {
        let x = -12. + 12. * hash(i, 81);
        let h = 0.065 + 0.34 * noise(1.7 * x, 2.) * hash(i, 76);
        let p = vec3(x, mound(x) - 0.032, 5.1);
        let w = 0.013 + h * 0.039;
        let tip = vec3(h * (hash(i, 19) - 0.21), h, 0.);
        grass.extend([p - Vec3::X * w, p + Vec3::X * w, p + tip]);
        let j = grass.len() as u32;
        blades.push([j - 3, j - 2, j - 1]);
    }
    scene.push(Instance::new(Mesh::new(grass, blades)?, glow(bank)));
    let pine = TreeSpec {
        sites: 90,
        leaves: 2,
        leaf_length: 0.061,
        ..TreeSpec::new(TreeSpecies::Pine, 1., 21)
    }
    .grow()?;
    let model: Vec<_> = pine
        .pose(Duration::ZERO, TreeWind::default())?
        .instances(pine.palette())
        .collect();
    for i in 0..16 {
        let x = 7.45 + 4.68 * hash(i, 5);
        let height = 0.81 + hash(i, 13) * 2.3;
        for part in &model {
            let mut part = part.clone();
            part.material = glow(vec3(0.008, 0.011, 0.026));
            part.transform = Mat4::from_translation(vec3(x, -0.62, -10.))
                * Mat4::from_rotation_y(x * 1.7)
                * Mat4::from_scale(Vec3::splat(height));
            scene.push(part);
        }
    }
    let spark = std::sync::Arc::new(geometry::sphere(1., 6, 4)?);
    for i in 0..125 {
        let x = 12. * hash(i, 93) - 12.;
        let y = mound(x) + 0.11 + hash(i, 42).powi(2) * 3.6;
        let p = vec3(x, y, 5.8);
        let r = 0.009 + 0.023 * hash(i, 112).powi(3);
        scene.push(
            Instance::new(spark.clone(), glow(vec3(4.5, 1.35, 0.18)))
                .with_transform(Mat4::from_translation(p) * Mat4::from_scale(Vec3::splat(r))),
        );
    }
    Ok(scene)
}

fn shot(
    background: &Scene,
    tree: &Tree,
    arc: &ArcChannel,
    time: Duration,
    flash: ArcFlash,
) -> Result<Scene> {
    let mut scene = background.clone();
    // The cloud deck and reflected light on the lake follow the return
    // stroke, with some sky radiance remaining between strikes.
    scene.instances[0].material.emission *= 0.56 + 0.44 * flash.intensity;
    let phase = std::f32::consts::TAU * time.as_secs_f32() / 2.4;
    for (i, light) in scene.instances.iter_mut().rev().take(125).enumerate() {
        let t = phase + i as f32 * 0.777;
        light.transform.w_axis.x += t.sin() * 0.16;
        light.transform.w_axis.y += (2. * t).cos() * 0.09;
        light.material.emission *= 0.72 + 0.48 * (3. * t).cos();
    }
    let autumn = TreePalette::new(
        vec3(0.071, 0.026, 0.017),
        [
            vec3(0.23, 0.012, 0.004),
            vec3(0.69, 0.073, 0.006),
            vec3(0.99, 0.38, 0.026),
        ],
    );
    let wind = TreeWind {
        velocity: vec3(6.5, 0., 1.2),
        period: Some(Duration::from_millis(2400)),
        stiffness: 1.,
    };
    let transform = Mat4::from_translation(vec3(-5.65, 0.36, 0.));
    for part in tree.pose(time, wind)?.instances(autumn) {
        scene.push(part.with_transform(transform));
    }
    for part in arc.instances(flash)? {
        scene.push(part.with_transform(Mat4::from_translation(vec3(0., 0., -11.))));
    }
    scene.lighting.ambient = vec3(0.115, 0.054, 0.082);
    scene.lighting.lights = vec![
        DirectionalLight::new(vec3(-0.4, 0.67, 0.74), vec3(3.2, 1.72, 0.85)),
        DirectionalLight::new(
            vec3(1., 0.12, 0.38),
            vec3(0.4, 0.92, 1.75) * (1. + 2. * flash.intensity),
        ),
    ];
    Ok(scene)
}

// Box-filter four display samples per output pixel to retain fine forks
// and small, high-contrast leaf silhouettes.
#[cfg(feature = "cli")]
fn resolve(frame: &Frame) -> Vec<u8> {
    let stride = frame.width() as usize * 4;
    let mut pixels = Vec::with_capacity(frame.rgba().len() / 4);
    for rows in frame.rgba().chunks_exact(2 * stride) {
        for x in (0..stride).step_by(8) {
            for i in x..x + 4 {
                let sum = [i, i + 4, i + stride, i + stride + 4]
                    .map(|j| u16::from(rows[j]))
                    .into_iter()
                    .sum::<u16>();
                pixels.push(((sum + 2) / 4) as u8);
            }
        }
    }
    pixels
}

fn main() -> Result<()> {
    let background = landscape()?;
    let tree = TreeSpec {
        crown_radius: 4.82,
        sites: 1150,
        leaf_length: 0.227,
        leaves: 5,
        ..TreeSpec::new(TreeSpecies::Maple, 8.9, 35)
    }
    .grow()?;
    let arc = Discharge {
        source: vec3(2.5, 11.65, 0.),
        sink: vec3(5.5, -0.61, 0.),
        radius: 0.029,
        seed: 72,
        forks: 13,
        wander: 0.14,
        emission: vec3(26., 62., 190.),
        ..Default::default()
    }
    .build()?;
    let camera = Camera {
        eye: vec3(0., 4., 32.),
        target: vec3(0., 4., 0.),
        projection: Projection::Orthographic { height: 13.5 },
        ..Default::default()
    };
    let post = PostProcess {
        bloom: 0.155,
        vignette: 0.24,
        grain: 0.005,
        ..Default::default()
    };
    let mut raster = Rasterizer::default();
    let mut render = |frame: &mut Frame, t, flash| -> Result<()> {
        let scene = shot(&background, &tree, &arc, t, flash)?;
        scene.validate()?;
        frame.enable_linear();
        raster.render(&scene, &camera, frame);
        post.apply(frame, &scene.lighting, 53)?;
        Ok(())
    };
    #[cfg(feature = "cli")]
    let file = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    #[cfg(feature = "cli")]
    if let Some(path) = &file
        && path.extension().is_some_and(|x| x == "gif")
    {
        let mut encoder = gif::Encoder::new(std::fs::File::create(path)?, 640, 360, &[])?;
        encoder.set_repeat(gif::Repeat::Infinite)?;
        let mut frame = Frame::new(1280, 720)?;
        let ms = Duration::from_millis;
        let envelope = ironshot::nature::ArcEnvelope {
            leader: ms(300),
            rise: ms(50),
            decay: ms(255),
            restrikes: 1,
            interval: ms(340),
            ..Default::default()
        };
        for i in 0..48 {
            let time = ms(50 * i);
            render(
                &mut frame,
                time,
                envelope.sample(time.saturating_sub(ms(500))),
            )?;
            let mut image = gif::Frame::from_rgba_speed(640, 360, &mut resolve(&frame), 12);
            image.delay = 5;
            encoder.write_frame(&image)?;
        }
        return Ok(());
    }
    let mut frame = Frame::new(2560, 1440)?;
    render(&mut frame, Duration::from_millis(850), ArcFlash::PEAK)?;
    #[cfg(feature = "cli")]
    if let Some(path) = file {
        let mut encoder = png::Encoder::new(
            std::fs::File::create(path)?,
            frame.width() / 2,
            frame.height() / 2,
        );
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut png = encoder.write_header()?;
        png.write_image_data(&resolve(&frame))?;
        png.finish()?;
    }
    println!(
        "{} nodes and {} foliage attachments",
        tree.nodes().len(),
        tree.leaf_count()
    );
    Ok(())
}
