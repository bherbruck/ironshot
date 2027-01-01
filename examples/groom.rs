//! Fibre-optic desk sculpture. Run with `-- lamp.gif` for the animation or
//! `-- lamp.png 18` for the eighteenth frame after pre-roll.
use ironshot::{
    Camera, Exposure, Frame, Instance, Material, Mesh, Rasterizer, Scene, Studio,
    geometry::{self, StrandOptions, StrandPoint, StrandProfile},
    glam::{Mat4, Vec3, vec2, vec3},
    hair::{Clump, Collider, FiberContacts, Groom, Playback, Root, Settings},
    post::PostProcess,
};
use std::{error::Error, f32::consts::TAU, sync::Arc};

const LOCKS: usize = 8;
const FIBRES: usize = 7;
const FRAMES: u64 = 64;
const SOCKET: f32 = 0.032;
type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn direction(angle: f32) -> Vec3 {
    vec3(angle.cos(), 0., angle.sin())
}

fn lamp() -> Result<Groom> {
    let mut guides = Vec::new();
    for group in 0..LOCKS {
        let azimuth = TAU * group as f32 / LOCKS as f32;
        let spread = [0.055, 0.083, 0.061, 0.074][group % 4];
        for fibre in 0..FIBRES {
            let phase = TAU * fibre as f32 / (FIBRES - 1) as f32;
            let height = 0.184 - 0.8 * spread + 0.015 * phase.cos();
            let path: [_; 13] = std::array::from_fn(|i| {
                let t = i as f32 / 12.;
                let center = direction(azimuth + 0.37 * t) * (0.018 + spread * t * t)
                    + Vec3::Y * (SOCKET + height * t * (1.16 - 0.16 * t));
                // Each lock has a central guide and six loosely wound fibres.
                let offset = if fibre == 0 {
                    Vec3::ZERO
                } else {
                    direction(phase + azimuth + 2.4 * t) * (0.0026 + 0.017 * t * t * t)
                };
                StrandPoint {
                    position: center + offset,
                    radius: 0.00121 - 0.00077 * t,
                }
            });
            guides.push(path);
        }
    }
    let paths: Vec<_> = guides.iter().map(|g| g.as_slice()).collect();
    let mut groom = Groom::new(&paths)?;
    groom.settings = Settings {
        gravity: Vec3::NEG_Y * 0.28,
        drag: 8.,
        damping: 4.,
        bend_compliance: 0.000001,
        root_compliance: 0.,
        substeps: 8,
        iterations: 7,
        ..Default::default()
    };
    groom.contacts = Some(FiberContacts {
        friction: 0.32,
        gap: 0.00012,
        ..Default::default()
    });
    groom.colliders.push(Collider::Plane {
        normal: Vec3::Y,
        offset: SOCKET - 0.004,
    });
    for group in 0..LOCKS {
        let center = group * FIBRES;
        for i in 1..FIBRES {
            groom.add_clump(Clump {
                guides: [center + i, center],
                strength: 0.29,
                compliance: 0.00006,
            })?;
        }
    }
    Ok(groom)
}

fn breeze(frame: u64, settings: &mut Settings, _: &mut [Root]) {
    let t = TAU * (frame % FRAMES) as f32 / FRAMES as f32;
    settings.wind = vec3(0.16 * t.sin(), 0.03 * (2. * t).sin(), 0.08 * t.cos());
}

fn bulb_scene() -> Result<Scene> {
    let mut scene = Scene::default();
    scene.lighting.studio = Some(Studio {
        intensity: 0.42,
        rotation: 1.1,
    });
    scene.lighting.background = vec3(0.003, 0.006, 0.017);
    let midnight = Material::anodized(vec3(0.048, 0.076, 0.12));
    let band = Material {
        emission: vec3(0.03, 1.32, 1.71),
        ..midnight
    };
    let socket = geometry::lathe_profile(
        &[
            vec2(0., 0.),
            vec2(0.043, 0.),
            vec2(0.046, 0.003),
            vec2(0.046, 0.015),
            vec2(0.044, 0.017),
            vec2(0.032, 0.018),
            vec2(0.028, 0.024),
            vec2(0.028, SOCKET),
            vec2(0., SOCKET),
        ],
        96,
        25.,
    )?;
    scene.push(Instance::new(socket, midnight));
    for (radius, height, y, mat) in [
        (0.0462, 0.0016, 0.005, band),
        (0.0462, 0.001, 0.008, Material::brushed_aluminum()),
        (0.0285, 0.004, 0.029, Material::copper()),
    ] {
        scene.push(
            Instance::new(geometry::cylinder(radius, height, 96)?, mat)
                .with_transform(Mat4::from_translation(Vec3::Y * y)),
        );
    }
    Ok(scene)
}

fn add_fibres(groom: &Groom, scene: &mut Scene, bulb: &Arc<Mesh>) -> Result<()> {
    let paths: Vec<_> = groom.guides().collect();
    let palette = [
        vec3(0.008, 0.48, 0.58),
        vec3(0.94, 0.17, 0.028),
        vec3(0.025, 0.15, 0.74),
        vec3(0.078, 0.68, 0.42),
    ];
    for (i, lock) in paths.as_chunks::<FIBRES>().0.iter().enumerate() {
        let color = palette[i % palette.len()];
        let mesh = geometry::strands(
            lock,
            StrandOptions {
                profile: StrandProfile::Tube { sides: 7 },
                steps: 2,
                ..Default::default()
            },
        )?;
        let finish = Material {
            emission: color * 0.075,
            ..Material::plastic(color * 0.48)
        };
        scene.push(Instance::new(mesh, finish));
        for path in lock {
            let tip = path.last().unwrap().position;
            let light = Material {
                emission: color * 12. + Vec3::splat(0.1),
                ..finish
            };
            scene.push(
                Instance::new(bulb.clone(), light).with_transform(Mat4::from_translation(tip)),
            );
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let mut player = Playback::new(lamp()?, 0.04, breeze)?;
    let mut scene = bulb_scene()?;
    let fixed = scene.instances.len();
    let bulb = Arc::new(geometry::sphere(0.0017, 12, 8)?);
    let camera = Camera {
        eye: vec3(0.105, 0.168, 0.37),
        target: vec3(0., 0.09, 0.),
        ..Default::default()
    };
    let path = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    let animation = match path
        .as_deref()
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
    {
        Some("gif") => true,
        Some("png") => false,
        _ if path.is_none() => false,
        _ => return Err("supply a path ending in .gif or .png".into()),
    };
    #[cfg(not(feature = "cli"))]
    if path.is_some() {
        return Err("enable the cli feature to save a render".into());
    }
    let (w, h) = if animation {
        (560u16, 480u16)
    } else {
        (1120, 960)
    };
    let mut raster = Rasterizer::default();
    let mut frame = Frame::new(w.into(), h.into())?;
    frame.enable_linear();
    let grade = PostProcess {
        bloom: 0.34,
        vignette: 0.2,
        ..Default::default()
    };
    let mut exposure = Exposure::new(&frame, 2)?;
    #[cfg(feature = "cli")]
    let mut gif = if animation {
        let mut encoder =
            gif::Encoder::new(std::fs::File::create(path.as_ref().unwrap())?, w, h, &[])?;
        encoder.set_repeat(gif::Repeat::Infinite)?;
        Some(encoder)
    } else {
        None
    };
    let index = std::env::args()
        .nth(2)
        .map(|s| s.parse::<u64>())
        .transpose()?
        .unwrap_or(18)
        % FRAMES;
    let range = if animation {
        0..FRAMES
    } else {
        index..index + 1
    };
    player.seek(FRAMES)?;
    player.checkpoint();
    let mut projections = 0;
    for i in range {
        let groom = player.seek(FRAMES + i)?;
        projections += groom.contact_stats().corrections;
        scene.instances.truncate(fixed);
        add_fibres(groom, &mut scene, &bulb)?;
        exposure.render(
            &mut frame,
            &scene.lighting,
            std::iter::once(((), 1.)),
            |(), sample| {
                raster.render(&scene, &camera, sample);
            },
        );
        grade.apply(&mut frame, &scene.lighting, i as u32)?;
        #[cfg(feature = "cli")]
        if let Some(gif) = &mut gif {
            let mut image = gif::Frame::from_rgba_speed(w, h, &mut frame.rgba().to_owned(), 12);
            image.delay = 4;
            gif.write_frame(&image)?;
        } else if let Some(path) = &path {
            let mut encoder = png::Encoder::new(
                std::io::BufWriter::new(std::fs::File::create(path)?),
                w.into(),
                h.into(),
            );
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header()?.write_image_data(frame.rgba())?;
        }
    }
    println!(
        "{} fibres, {projections} contact projections across rendered frames",
        LOCKS * FIBRES
    );
    Ok(())
}
