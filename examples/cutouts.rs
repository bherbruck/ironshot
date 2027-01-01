//! Exploded axial fan with an opaque rotor, two overlapping tinted filters
//! and a cutout grille. Generate a portable animated GLB and a CPU preview.
//! cargo run --release --example cutouts -- cutouts.glb
use ironshot::{
    Camera, DirectionalLight, Frame, Instance, Material, Mesh, Projection, Rasterizer, Scene,
    export::{MaterialVariant, TransformClip},
    geometry::{self as geo, ExtrudeOptions},
    glam::{Mat4, Vec2, Vec3, vec2, vec3},
    import::{GltfCamera, GltfOptions},
    shading::AlphaMode,
    texture::{Texture, TextureMap, TextureSet, Wrap},
};
use std::{
    error::Error,
    f32::consts::{FRAC_PI_2, PI, TAU},
    path::PathBuf,
    sync::Arc,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const BACK: f32 = -2.7;
const FRONT: f32 = 2.7;
const CORNER: f32 = 1.31;
const HALF: f32 = 1.55;

fn alloy(rgb: [u8; 3]) -> Material {
    Material {
        metallic: 0.58,
        roughness: 0.31,
        ..Material::srgb(rgb)
    }
}

fn plate() -> Result<Mesh> {
    Ok(Mesh::new(
        vec![
            vec3(-HALF, -HALF, 0.),
            vec3(HALF, -HALF, 0.),
            vec3(HALF, HALF, 0.),
            vec3(-HALF, HALF, 0.),
        ],
        vec![[0, 1, 2], [0, 2, 3]],
    )?
    .with_uvs(vec![Vec2::Y, Vec2::ONE, Vec2::X, Vec2::ZERO])?)
}

// The entire grille, including the open gaps between wires, is two triangles.
fn grille(p: Vec2) -> [u8; 4] {
    let r = p.length();
    let angle = p.y.atan2(p.x);
    let edge = (p.abs() - Vec2::splat(1.29)).max(Vec2::ZERO).length();
    let rib = (angle * 3.).sin().abs() * r < 0.076;
    let ring = (((r - 0.22) / 0.121).round() * 0.121 + 0.22 - r).abs() < 0.016;
    let solid = edge <= 0.257 && (r > 1.32 || r < 0.225 || ring || rib);
    let shade = if r > 1.32 {
        if edge > 0.232 {
            [107, 132, 152]
        } else {
            [34, 52, 73]
        }
    } else if r < 0.225 {
        if r > 0.18 {
            [242, 130, 32]
        } else {
            [40, 59, 78]
        }
    } else if rib {
        [105, 131, 157]
    } else {
        [172, 194, 211]
    };
    [shade[0], shade[1], shade[2], if solid { 255 } else { 0 }]
}

// Both sheets use straight alpha. Faint ruled lines reveal their overlap.
fn filter(p: Vec2, warm: bool) -> [u8; 4] {
    let edge = (p.abs() - Vec2::splat(1.29)).max(Vec2::ZERO).length();
    let r = p.length();
    let x = if warm { p.x } else { p.y };
    let tint = if warm { [255, 135, 26] } else { [4, 186, 237] };
    let grid = ((x * 8.).round() - x * 8.).abs() < 0.025;
    let ticks = (p.y.atan2(p.x) * 36.).cos() > 0.91 && (1.17..1.28).contains(&r);
    let mark = (r - 1.27).abs() < 0.009 || ticks || edge > 0.22;
    let alpha = if edge > 0.257 {
        0
    } else if mark {
        246
    } else if grid {
        155
    } else {
        (85. + 40. * (r / 1.5).min(1.)) as u8
    };
    [tint[0], tint[1], tint[2], alpha]
}

fn sheet(
    scene: &mut Scene,
    mesh: &Arc<Mesh>,
    z: f32,
    mode: AlphaMode,
    paint: impl Fn(Vec2) -> [u8; 4],
) -> Result<()> {
    let size = 1024;
    let pixels = image::RgbaImage::from_fn(size, size, |x, y| {
        let uv = (vec2(x as f32, y as f32) + Vec2::splat(0.5)) / size as f32;
        image::Rgba(paint((uv - Vec2::splat(0.5)) * vec2(2. * HALF, -2. * HALF)))
    });
    let maps = TextureSet {
        base_color: Some(TextureMap {
            wrap_u: Wrap::Clamp,
            wrap_v: Wrap::Clamp,
            ..TextureMap::new(Texture::from_rgba8(size, size, pixels.into_raw())?)
        }),
        ..Default::default()
    };
    let material = Material {
        albedo: Vec3::ONE,
        metallic: if mode == AlphaMode::Blend { 0.12 } else { 0.4 },
        roughness: 0.43,
        alpha_mode: mode,
        opacity: 0.90,
        ..Default::default()
    };
    scene.push(
        Instance::new(mesh.clone(), material)
            .with_textures(maps)
            .with_transform(Mat4::from_translation(Vec3::Z * z)),
    );
    Ok(())
}

fn assembly() -> Result<Scene> {
    let mut scene = Scene::default();
    scene.lighting.ambient = vec3(0.15, 0.18, 0.22);
    scene.lighting.background = vec3(0.007, 0.012, 0.022);
    scene.lighting.lights = vec![
        DirectionalLight::new(vec3(-0.45, 1.1, 1.), vec3(3.1, 3.2, 3.3)),
        DirectionalLight::new(vec3(0.86, -0.61, 0.24), vec3(1.3, 1.5, 1.8)),
        DirectionalLight::new(vec3(-0.9, 0.53, -1.), vec3(3.3, 3.7, 4.1)),
    ];
    let dark = alloy([44, 60, 78]);
    let steel = alloy([180, 199, 218]);
    let orange = alloy([255, 111, 22]);
    let frame = geo::rounded_rectangle(HALF * 2., HALF * 2., 0.25, 10)?;
    let opening = geo::rounded_rectangle(2.72, 2.72, 1.36, 36)?;
    let body = geo::extrude_with_holes(&frame, &[&opening], 0.42)?;
    let rear = Mat4::from_translation(Vec3::Z * BACK);
    let upright = Mat4::from_rotation_x(FRAC_PI_2);
    scene.push(Instance::new(body, dark).with_transform(rear));
    scene.push(
        Instance::new(geo::torus(1.368, 0.026, 128, 12)?, steel)
            .with_transform(rear * Mat4::from_translation(Vec3::Z * 0.204) * upright),
    );
    for (radius, depth, z, finish) in [
        (0.40, 0.32, 0., dark),
        (0.33, 0.04, 0.18, steel),
        (0.28, 0.04, 0.2, dark),
        (0.12, 0.04, 0.22, orange),
    ] {
        scene.push(
            Instance::new(geo::cylinder(radius, depth, 80)?, finish)
                .with_transform(rear * Mat4::from_translation(Vec3::Z * z) * upright),
        );
    }

    // Insert the sheets out of depth order to exercise per-pixel sorting.
    let panel = Arc::new(plate()?);
    sheet(&mut scene, &panel, 0.8, AlphaMode::Blend, |p| {
        filter(p, false)
    })?;
    sheet(
        &mut scene,
        &panel,
        FRONT,
        AlphaMode::Mask { cutoff: 0.5 },
        grille,
    )?;
    sheet(&mut scene, &panel, -0.8, AlphaMode::Blend, |p| {
        filter(p, true)
    })?;

    let rod = Arc::new(geo::cylinder(0.03, FRONT - BACK, 24)?);
    let collar = Arc::new(geo::cylinder(0.104, 0.075, 40)?);
    let socket = Arc::new(geo::cylinder(0.061, 0.012, 6)?);
    for (x, y) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
        let mount = |z| Mat4::from_translation(vec3(x * CORNER, y * CORNER, z)) * upright;
        scene.push(Instance::new(rod.clone(), steel).with_transform(mount(0.)));
        for z in [BACK + 0.22, -0.8, 0.8, FRONT + 0.03] {
            scene.push(Instance::new(collar.clone(), steel).with_transform(mount(z)));
            scene.push(Instance::new(socket.clone(), dark).with_transform(mount(z + 0.04)));
        }
    }
    Ok(scene)
}

// A swept blade profile, rotated as an assembly around the axle.
fn rotor(scene: &mut Scene) -> Result<usize> {
    let first = scene.instances.len();
    let outline = [
        vec2(0.30, -0.09),
        vec2(0.66, -0.20),
        vec2(1.15, -0.12),
        vec2(1.30, 0.06),
        vec2(1.25, 0.38),
        vec2(1.12, 0.57),
        vec2(0.86, 0.31),
        vec2(0.62, 0.16),
        vec2(0.30, 0.10),
    ];
    let blade = Arc::new(geo::extrude_polygon(
        &outline,
        &[],
        ExtrudeOptions {
            depth: 0.09,
            bevel: 0.018,
            bevel_segments: 2,
            ..Default::default()
        },
    )?);
    for _ in 0..9 {
        scene.push(Instance::new(blade.clone(), alloy([255, 117, 29])));
    }
    Ok(first)
}

// Each alternative changes the chassis, rotor and printed sheets together.
// Keep the stamped alpha patterns, sampler state and geometry identical.
fn finishes(scene: &Scene, rotor_start: usize) -> Result<Vec<MaterialVariant>> {
    let mut variants = Vec::new();
    for (name, housing, blades, front, rear) in [
        (
            "Arctic",
            [210, 224, 236],
            [12, 197, 254],
            [87, 246, 235],
            [23, 78, 255],
        ),
        (
            "Ember",
            [90, 35, 40],
            [254, 178, 61],
            [255, 65, 27],
            [255, 198, 55],
        ),
        (
            "Orchid",
            [72, 51, 117],
            [255, 95, 184],
            [186, 125, 255],
            [255, 94, 171],
        ),
    ] {
        let mut variant = MaterialVariant::new(name);
        for (i, part) in scene.instances.iter().enumerate() {
            if let Some(maps) = part.textures.as_deref() {
                let mut maps = maps.clone();
                let map = maps.base_color.as_mut().unwrap();
                let mut pixels = map.texture.rgba().to_vec();
                for pixel in pixels.as_chunks_mut::<4>().0 {
                    let rgb = match pixel[..3] {
                        [4, 186, 237] => front,
                        [255, 135, 26] => rear,
                        [34, 52, 73] | [40, 59, 78] => housing,
                        [242, 130, 32] => blades,
                        _ => continue,
                    };
                    pixel[..3].copy_from_slice(&rgb);
                }
                map.texture =
                    Texture::from_rgba8(map.texture.width(), map.texture.height(), pixels)?;
                variant.insert(part.id, part.material, Some(Arc::new(maps)));
            } else if i >= rotor_start || part.material.albedo == scene.instances[5].material.albedo
            {
                variant.insert(part.id, alloy(blades), None);
            } else if part.material.albedo == scene.instances[0].material.albedo {
                variant.insert(part.id, alloy(housing), None);
            }
        }
        variants.push(variant);
    }
    Ok(variants)
}

fn main() -> Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| "cutouts.glb".into());
    let mut scene = assembly()?;
    let start = rotor(&mut scene)?;
    let cameras = [GltfCamera {
        name: Some("Exploded view".into()),
        aspect_ratio: Some(1.5),
        camera: Camera {
            eye: vec3(-8., 2.4, 6.7),
            projection: Projection::Orthographic { height: 5.0 },
            ..Default::default()
        },
    }];
    let pose = |scene: &mut Scene, phase: f32| {
        for (i, blade) in scene.instances[start..].iter_mut().enumerate() {
            blade.transform = Mat4::from_translation(Vec3::Z * BACK)
                * Mat4::from_rotation_z(TAU * (i as f32 / 9. - phase.fract()))
                * Mat4::from_rotation_x(PI * 0.065);
        }
    };
    pose(&mut scene, 0.);
    let mut clip = TransformClip::new_with_cameras(&scene, &cameras, 24)?;
    for i in 1..=48 {
        pose(&mut scene, i as f32 / 48.);
        clip.push_with_cameras(&scene, &cameras)?;
    }
    let variants = finishes(&scene, start)?;
    std::fs::write(&path, clip.glb_with_variants(&variants)?)?;

    let options = GltfOptions {
        scene: Some(0),
        clip: Some(0),
    };
    let mut model = options.load(&path)?;
    model.try_pose(0.42)?;
    let mut frame = Frame::new(2880, 1920)?;
    Rasterizer::default().render(&model.scene, &model.cameras[0].camera, &mut frame);
    let preview = image::RgbaImage::from_raw(2880, 1920, frame.rgba().to_vec()).unwrap();
    let png = path.with_extension("png");
    image::imageops::resize(&preview, 1440, 960, image::imageops::FilterType::Lanczos3)
        .save(&png)?;
    let strip = path.with_file_name(format!(
        "{}-variants.png",
        path.file_stem().unwrap().to_string_lossy()
    ));
    let mut proofs = image::RgbaImage::new(600 * variants.len() as u32, 400);
    let mut frame = Frame::new(1200, 800)?;
    for i in 0..variants.len() {
        let mut model = options.load_variant(&path, i)?;
        model.try_pose(0.42)?;
        Rasterizer::default().render(&model.scene, &model.cameras[0].camera, &mut frame);
        let proof = image::RgbaImage::from_raw(1200, 800, frame.rgba().to_vec()).unwrap();
        let proof =
            image::imageops::resize(&proof, 600, 400, image::imageops::FilterType::Lanczos3);
        image::imageops::replace(&mut proofs, &proof, 600 * i as i64, 0);
    }
    proofs.save(&strip)?;
    println!(
        "Wrote {}, {} and {}",
        path.display(),
        png.display(),
        strip.display()
    );
    Ok(())
}
