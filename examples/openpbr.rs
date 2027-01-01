//! Four interlocking material swatches under a studio dome.
//! cargo run --release --example openpbr -- links.png 64 960

use ironshot::{
    Camera, Frame, Instance, Material, PathTracer, Projection, Scene,
    denoise::Denoiser,
    geometry,
    glam::{Mat4, Vec3, vec3},
    post::PostProcess,
    shading::{AreaLight, Studio},
    trace::{OpenPbr, ThinFilm},
};
use std::{error::Error, f32::consts::FRAC_PI_2, sync::Arc};

fn finishes() -> [(Material, OpenPbr); 4] {
    let velvet = Material {
        roughness: 0.72,
        ..Material::srgb([122, 5, 28])
    };
    let oxide = Material {
        clearcoat: 1.,
        coat_roughness: 0.19,
        coat_ior: 1.45,
        roughness: 0.35,
        ..Material::srgb([18, 24, 42])
    };
    let gold = Material {
        metallic: 1.,
        roughness: 0.29,
        anisotropy: 0.52,
        albedo: vec3(0.97, 0.54, 0.19),
        ..Default::default()
    };
    let glaze = Material {
        clearcoat: 0.94,
        coat_roughness: 0.11,
        roughness: 0.47,
        ..Material::srgb([10, 115, 116])
    };
    [
        (
            velvet,
            OpenPbr {
                base_diffuse_roughness: 0.91,
                specular_weight: 0.31,
                fuzz_weight: 0.96,
                fuzz_roughness: 0.45,
                fuzz_color: vec3(0.93, 0.09, 0.11),
                ..Default::default()
            },
        ),
        (
            oxide,
            OpenPbr {
                thin_film: ThinFilm {
                    weight: 1.,
                    thickness_nm: 520.,
                    ior: 2.17,
                    variation_nm: 5.,
                },
                ..Default::default()
            },
        ),
        (
            gold,
            OpenPbr {
                specular_color: vec3(1., 0.84, 0.67),
                ..Default::default()
            },
        ),
        (
            glaze,
            OpenPbr {
                coat_color: vec3(0.4, 0.98, 0.88),
                coat_anisotropy: -0.33,
                coat_darkening: 0.6,
                base_diffuse_roughness: 0.55,
                ..Default::default()
            },
        ),
    ]
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next();
    let samples = args.next().map(|s| s.parse()).transpose()?.unwrap_or(32);
    let width: u32 = args.next().map(|s| s.parse()).transpose()?.unwrap_or(800);
    if !(64..=4096).contains(&width) || samples == 0 {
        return Err("expected 64..4096 pixels and a positive sample count".into());
    }
    let mut scene = Scene::default();
    scene.lighting.ambient = vec3(0.025, 0.025, 0.04);
    scene.lighting.studio = Some(Studio {
        intensity: 0.65,
        rotation: 0.48,
    });
    scene.lighting.lights.clear();
    scene.lighting.areas = vec![
        AreaLight::new(
            vec3(-1.8, 3.7, 1.5),
            Vec3::X * 3.5,
            Vec3::Z * 2.,
            vec3(7., 6.2, 5.7),
        ),
        AreaLight::new(
            vec3(1., 2.2, -3.6),
            Vec3::X * 4.,
            Vec3::Y * 1.6,
            vec3(4., 6., 9.),
        ),
    ];
    let swatches = finishes();
    // A single shared mesh. Rotation by a quarter turn at each joint
    // leaves a gap between the tubes even where the silhouettes cross.
    let ring = Arc::new(geometry::torus(0.9, 0.27, 160, 72)?);
    for (i, &(material, _)) in swatches.iter().enumerate() {
        let transform = Mat4::from_translation(Vec3::X * ((i as f32 - 1.5) * 1.21))
            * Mat4::from_rotation_x(i as f32 * FRAC_PI_2);
        scene.push(Instance::new(ring.clone(), material).with_transform(transform));
    }
    let slate = Material {
        roughness: 0.96,
        base_ior: 1.06,
        ..Material::srgb([19, 27, 41])
    };
    scene.push(
        Instance::new(geometry::cuboid(vec3(40., 0.2, 40.))?, slate)
            .with_transform(Mat4::from_translation(Vec3::Y * -1.27)),
    );
    scene.validate()?;
    let camera = Camera {
        eye: vec3(0.6, 5.8, 7.),
        target: Vec3::ZERO,
        up: vec3(-0.17, 1., 0.),
        projection: Projection::Orthographic { height: 3.48 },
        ..Default::default()
    };
    let tracer = PathTracer {
        samples,
        bounces: 2,
        seed: 19,
    };
    let mut frame = Frame::new(width, width * 9 / 16)?;
    frame.enable_linear();
    let backend = args.next().unwrap_or_else(|| "cpu".into());
    match backend.as_str() {
        "cpu" => {
            let mut shot = tracer.prepare(&scene);
            for (i, (_, finish)) in swatches.into_iter().enumerate() {
                shot = shot.with_openpbr(i, finish)?;
            }
            shot.render(&camera, &mut frame);
        }
        #[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
        "gpu" | "ray-query" => {
            use ironshot::{Renderer, gpu::trace::GpuPathTracer};
            let mut shot = if backend == "gpu" {
                GpuPathTracer::headless(samples, tracer.bounces)?
            } else {
                GpuPathTracer::headless_with_ray_query(samples, tracer.bounces)?
            };
            println!(
                "Adapter {:?}, hardware queries {}",
                shot.adapter_name(),
                shot.uses_ray_query()
            );
            shot.seed = tracer.seed;
            for (i, (_, finish)) in swatches.into_iter().enumerate() {
                shot.set_openpbr(&scene, i, finish)?;
            }
            shot.render_frame(&scene, &camera, &mut frame)?;
        }
        _ => {
            return Err(
                "expected cpu, gpu or ray-query (GPU modes require --features gpu on native)"
                    .into(),
            );
        }
    }
    Denoiser::new(2).spatial(&mut frame, &scene, &camera)?;
    PostProcess {
        bloom: 0.06,
        vignette: 0.27,
        ..Default::default()
    }
    .apply(&mut frame, &scene.lighting, 0)?;
    if let Some(path) = path {
        #[cfg(feature = "cli")]
        {
            let file = std::io::BufWriter::new(std::fs::File::create(path)?);
            let mut encoder = png::Encoder::new(file, frame.width(), frame.height());
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header()?.write_image_data(frame.rgba())?;
        }
        #[cfg(not(feature = "cli"))]
        return Err(format!("PNG output to {path} requires the cli feature").into());
    }
    println!(
        "Rendered {} × {} at {samples} samples",
        frame.width(),
        frame.height()
    );
    Ok(())
}
