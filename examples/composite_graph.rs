//! An exploded optical assembly with a luminous calibration overlay.
//! cargo run --release --example composite_graph -- optics.png

#[cfg(not(feature = "graphics"))]
fn main() {
    eprintln!("Enable the graphics feature to render this example.");
}

#[cfg(feature = "graphics")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    optics::render()
}

#[cfg(feature = "graphics")]
mod optics {
    use ironshot::{
        Camera, Frame, Instance, Material, Projection, Rasterizer, Scene, Studio,
        animation::{Channel, Keyframe},
        compositor::{
            Layer, PathBuilder, Placement, Stroke,
            graph::{Composite, Glow, Grade, Image, Mask},
        },
        geometry,
        glam::{Mat4, Vec3, vec2, vec3},
    };
    use std::{error::Error, f32::consts::TAU, sync::Arc, time::Duration};

    type Result<T> = std::result::Result<T, Box<dyn Error>>;

    fn assembly() -> Result<Scene> {
        let mut scene = Scene::default();
        scene.lighting.studio = Some(Studio {
            intensity: 0.22,
            rotation: 0.82,
        });
        scene.lighting.ambient *= 0.35;
        let navy = Material::anodized(vec3(0.016, 0.053, 0.116));
        let copper = Material::copper();
        let metal = Material::brushed_aluminum();
        let emitter = Material {
            emission: vec3(0.18, 4.5, 8.2),
            ..navy
        };
        let profile = [
            vec2(0.37, -0.22),
            vec2(1.14, -0.22),
            vec2(1.22, -0.16),
            vec2(1.22, 0.18),
            vec2(1.17, 0.24),
            vec2(1.13, 0.24),
            vec2(1.11, 0.16),
            vec2(1.11, 0.),
            vec2(0.59, 0.),
            vec2(0.59, 0.22),
            vec2(0.54, 0.28),
            vec2(0.37, 0.28),
            vec2(0.37, -0.22),
        ];
        scene.push(Instance::new(
            geometry::lathe_profile(&profile, 160, 30.)?,
            navy,
        ));
        for (r, y, s, mat) in [
            (1.206, -0.08, 0.034, metal),
            (1.158, 0.222, 0.032, copper),
            (1.092, 0.16, 0.018, emitter),
            (0.628, 0.16, 0.02, emitter),
            (0.543, 0.279, 0.023, metal),
            (0.384, 0.28, 0.017, copper),
            (0.30, 0.19, 0.015, emitter),
        ] {
            scene.push(
                Instance::new(geometry::torus(r, s, 144, 10)?, mat)
                    .with_transform(Mat4::from_translation(Vec3::Y * y)),
            );
        }
        let blade = Arc::new(geometry::cuboid(vec3(0.411, 0.12, 0.063))?);
        for i in 0..56 {
            let angle = i as f32 * TAU / 56.;
            let transform = Mat4::from_rotation_y(angle)
                * Mat4::from_translation(vec3(0.861, 0.11, 0.))
                * Mat4::from_rotation_y(0.38)
                * Mat4::from_rotation_x(0.24);
            let mat = if i % 7 == 0 { metal } else { copper };
            scene.push(Instance::new(blade.clone(), mat).with_transform(transform));
        }
        let lens = Material {
            albedo: vec3(0.003, 0.01, 0.022),
            metallic: 0.53,
            roughness: 0.15,
            clearcoat: 1.,
            ..Default::default()
        };
        scene.push(
            Instance::new(geometry::sphere(0.349, 64, 32)?, lens).with_transform(
                Mat4::from_translation(Vec3::Y * 0.10) * Mat4::from_scale(vec3(1., 0.68, 1.)),
            ),
        );
        Ok(scene)
    }

    fn compose() -> Result<Composite> {
        let photo = Image::input();
        let silhouette = Mask::object(0).invert();
        let cutout = photo.mask(&silhouette).grade(Grade {
            stops: -0.75,
            saturation: 1.19,
            ..Default::default()
        });
        let rim = silhouette
            .expand(3)
            .subtract(&silhouette)
            .paint(vec3(0.01, 0.51, 0.79))
            .opacity(0.52);
        let object = cutout
            .over(&rim)
            .shadow(vec2(0., 21.), 19., Vec3::ZERO, 0.84);

        let center = vec2(480., 320.);
        let mut marks = PathBuilder::new();
        for i in 0..180 {
            let dir = ironshot::glam::Vec2::from_angle(i as f32 * TAU / 180.);
            let a = center + dir * 271.;
            let b = center
                + dir
                    * if i % 15 == 0 {
                        296.
                    } else if i % 5 == 0 {
                        285.
                    } else {
                        276.
                    };
            marks.move_to(a.x, a.y);
            marks.line_to(b.x, b.y);
        }
        for radius in [260., 289., 346.] {
            marks.push_circle(center.x, center.y, radius);
        }
        let ticks = Layer::stroke(
            &marks.finish().unwrap(),
            &Stroke {
                width: 1.,
                ..Default::default()
            },
            vec3(0.045, 0.26, 0.38),
        )?;
        let mut cursor = Layer::new(
            PathBuilder::from_circle(480., 60., 5.).unwrap(),
            vec3(4.5, 1.05, 0.11),
        );
        cursor.placement = Placement {
            pivot: center,
            rotation: Some(Channel::new([
                Keyframe::new(Duration::ZERO, 0.),
                Keyframe::new(Duration::from_secs(4), TAU),
            ])?),
            ..Default::default()
        };
        let grid = Image::layers([ticks, cursor]);
        let sky = Image::gradient(
            vec2(280., 0.),
            vec2(600., 640.),
            vec3(0.019, 0.082, 0.125),
            vec3(0.002, 0.004, 0.012),
        );
        let background = grid.over(&sky);
        Ok(object
            .over(&background)
            .glow(Glow {
                threshold: 1.1,
                sigma: 13.,
                intensity: 0.48,
                ..Default::default()
            })
            .compile()?)
    }

    pub(super) fn render() -> Result<()> {
        let mut frame = Frame::new(960, 640)?;
        frame.enable_linear();
        let scene = assembly()?;
        scene.validate()?;
        let camera = Camera {
            eye: vec3(0.53, 4., 1.89),
            target: Vec3::ZERO,
            projection: Projection::Orthographic { height: 3.28 },
            ..Default::default()
        };
        Rasterizer::default().render(&scene, &camera, &mut frame);
        let graph = compose()?;
        graph.apply(&mut frame, &scene.lighting, Duration::from_millis(578))?;
        #[cfg(feature = "cli")]
        if let Some(path) = std::env::args_os().nth(1) {
            let mut encoder =
                png::Encoder::new(std::fs::File::create(path)?, frame.width(), frame.height());
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut png = encoder.write_header()?;
            png.write_image_data(frame.rgba())?;
            png.finish()?;
        }
        println!("{} compositing nodes", graph.node_count());
        Ok(())
    }
}
