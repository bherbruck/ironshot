//! Twin-bore mounting plate, concentric sleeves and two detached washers.
//! Dimensions are millimeters. Write an optional binary PPM preview with
//! cargo run --release --no-default-features --example nested_profiles -- plate.ppm

use ironshot::{
    Camera, Frame, Instance, Material, Projection, Rasterizer, Scene, Studio,
    geometry::{ExtrudeOptions, Profile, rounded_rectangle, validate_solid},
    glam::{Mat4, Vec2, vec2, vec3},
};
use std::{
    error::Error,
    f32::consts::TAU,
    fs::File,
    io::{BufWriter, Write},
};

fn circle(center: Vec2, radius: f32) -> Vec<Vec2> {
    (0..64)
        .map(|i| center + radius * Vec2::from_angle(i as f32 * TAU / 64.))
        .collect()
}

fn main() -> Result<(), Box<dyn Error>> {
    // A DXF-like contour list, with the plate boundary deliberately last.
    let mut rings = vec![rounded_rectangle(6., 36., 3., 12)?];
    for sign in [-1., 1.] {
        let hub = vec2(30. * sign, 0.);
        // Main cutout, outer race, its bore, inner sleeve and shaft bore.
        for radius in [24., 21.5, 16.5, 14., 7.] {
            rings.push(circle(hub, radius));
        }
        for y in [-29., 29.] {
            rings.push(circle(vec2(60. * sign, y), 3.75));
        }
        // Washers are independent outer contours beyond the plate.
        let washer = vec2(85. * sign, 0.);
        rings.push(circle(washer, 4.));
        rings.push(circle(washer, 9.));
    }
    rings.push(rounded_rectangle(140., 78., 9., 12)?);
    let paths: Vec<_> = rings.iter().map(Vec::as_slice).collect();
    let sketch = Profile::from_contours(&paths)?;
    assert_eq!(sketch.component_count(), 7);

    // For a flat-stock estimate use the sharp, welded mesh. The later
    // finishing operations remove material and use different part heights.
    let blank = sketch.extrude(8.)?;
    validate_solid(&blank)?;
    println!(
        "{} parts, {:.2} mm total perimeter, {:.2} mm³ of 8 mm stock",
        sketch.component_count(),
        sketch.perimeter(),
        8. * sketch.area()
    );

    let mut scene = Scene::default();
    scene.lighting.studio = Some(Studio::default());
    for (id, part) in sketch.components()? {
        let depth = sketch.contours()[id].depth;
        let (height, lift, rgb) = match depth {
            0 if part.area() > 1000. => (8., 0., [42, 122, 143]),
            0 => (3., 0., [205, 218, 225]),
            2 => (10., 3., [196, 211, 224]),
            _ => (12., 7., [230, 163, 66]),
        };
        let mesh = part.extrude_with(ExtrudeOptions {
            depth: height,
            bevel: 0.8,
            hole_bevel: Some(0.5),
            bevel_segments: 5,
            ..Default::default()
        })?;
        let material = Material {
            metallic: 0.62,
            roughness: 0.26,
            ..Material::srgb(rgb)
        };
        let transform = Mat4::from_translation(vec3(0., 0., lift));
        scene.push(Instance::new(mesh, material).with_transform(transform));
    }
    let mut frame = Frame::new(1120, 640)?;
    let camera = Camera {
        eye: vec3(81., 102., 200.),
        projection: Projection::Orthographic { height: 114. },
        ..Default::default()
    };
    scene.validate()?;
    Rasterizer::default().render(&scene, &camera, &mut frame);
    for part in &scene.instances {
        assert!(
            frame.ids().contains(&part.id),
            "part {} not visible",
            part.id
        );
    }
    if let Some(path) = std::env::args_os().nth(1) {
        let mut writer = BufWriter::new(File::create_new(path)?);
        write!(writer, "P6\n{} {}\n255\n", frame.width(), frame.height())?;
        for pixel in frame.rgba().as_chunks::<4>().0 {
            writer.write_all(&pixel[..3])?;
        }
        writer.flush()?;
    }
    Ok(())
}
