//! CAD inspection arm. The probe follows a circular survey with the optical
//! head vertical. Run with a path ending in .gif or .png to save the result.

use ironshot::{
    Camera, Exposure, Frame, Instance, Material, Mesh, Rasterizer, Scene, Studio, Transform,
    animation::rig::{IkChain, IkTarget, Joint, JointLimit, Pose, Skeleton},
    geometry::{self, ExtrudeOptions, GeometryError},
    glam::{Mat4, Quat, Vec3, vec2, vec3},
};
use std::{
    error::Error,
    f32::consts::{FRAC_PI_2, TAU},
    sync::Arc,
};

const LINKS: [f32; 3] = [1.3, 1.24, 0.78];
const BASE: f32 = -1.24;
const FIXTURE: f32 = 1.0;
const RADIUS: f32 = 0.53;
const FRAMES: usize = 80;

fn survey() -> Result<Vec<Pose>, Box<dyn Error>> {
    let mut joints = vec![Joint {
        parent: None,
        bind: Transform {
            translation: vec3(BASE, 0.73, 0.),
            ..Default::default()
        },
    }];
    for (i, length) in LINKS.into_iter().enumerate() {
        joints.push(Joint {
            parent: Some(i),
            bind: Transform {
                translation: Vec3::X * length,
                ..Default::default()
            },
        });
    }
    let rig = Skeleton::new(joints)?;
    let chain = IkChain::new(
        &rig,
        0,
        3,
        [
            (0, JointLimit::swing_twist(Vec3::X, 1.85, -0.6, 0.6)?),
            (1, JointLimit::hinge(Vec3::Z, -2.45, -0.12)?),
            (2, JointLimit::hinge(Vec3::Z, -1.95, -0.16)?),
        ],
    )?;
    // A bent reference gives the redundant third link a consistent pose
    // even when adjacent frames are evaluated on different workers.
    let mut home = rig.bind_pose()?.local_transforms().to_vec();
    home[1].rotation = Quat::from_rotation_z(-1.4);
    home[2].rotation = Quat::from_rotation_z(-0.6);
    let mut poses = Vec::with_capacity(FRAMES);
    let mut worst = 0_f64;
    for i in 0..FRAMES {
        let t = TAU * i as f32 / FRAMES as f32;
        // Solve each time independently so the sequence also supports
        // random-access playback and parallel frame export.
        let position = vec3(FIXTURE + RADIUS * t.cos(), 0.85, RADIUS * t.sin());
        let heading = -position.z.atan2(position.x - BASE);
        home[0].rotation = Quat::from_rotation_y(heading) * Quat::from_rotation_z(1.05);
        let solution = chain.solve(
            &rig.pose(&home)?,
            IkTarget {
                position,
                rotation: Some(Quat::IDENTITY),
                ..Default::default()
            },
        )?;
        worst = worst.max(solution.position_error);
        poses.push(solution.pose);
    }
    println!("{FRAMES} poses, maximum probe error {worst:.3e} model units");
    if worst > 1e-4 {
        return Err("probe left the survey path".into());
    }
    Ok(poses)
}

fn body(length: f32, height: f32, depth: f32) -> Result<Mesh, GeometryError> {
    let profile = geometry::rounded_rectangle(length, height, height * 0.45, 12)?;
    geometry::extrude_contours(
        &[&profile],
        ExtrudeOptions {
            depth,
            bevel: (depth * 0.22).min(0.026),
            bevel_segments: 3,
            ..Default::default()
        },
    )
}

#[derive(Default)]
struct Assembly {
    scene: Scene,
    bindings: Vec<(usize, usize, Mat4)>,
}

impl Assembly {
    fn attach(&mut self, joint: usize, mesh: impl Into<Arc<Mesh>>, mat: Material, offset: Mat4) {
        self.bindings
            .push((self.scene.instances.len(), joint, offset));
        self.scene.push(Instance::new(mesh, mat));
    }

    fn update(&mut self, pose: &Pose) {
        for &(instance, joint, local) in &self.bindings {
            self.scene.instances[instance].transform = pose.joint_matrices()[joint] * local;
        }
    }
}

fn inspection_cell() -> Result<Assembly, GeometryError> {
    let mut cell = Assembly::default();
    cell.scene.lighting.studio = Some(Studio {
        intensity: 0.42,
        rotation: 0.4,
    });
    cell.scene.lighting.background = vec3(0.011, 0.023, 0.044);
    let graphite = Material::anodized(vec3(0.075, 0.11, 0.16));
    let black = Material::rubber();
    let steel = Material::brushed_aluminum();
    let white = Material::plastic(vec3(0.72, 0.8, 0.88));
    let orange = Material::plastic(vec3(0.95, 0.135, 0.012));
    let laser = Material {
        emission: vec3(0.02, 2.3, 3.8),
        ..black
    };
    let shift = Mat4::from_translation;
    let axle = Mat4::from_rotation_x(FRAC_PI_2);
    let cylinder = Arc::new(geometry::cylinder(1., 1., 48)?);
    let scale = |radius, height| Mat4::from_scale(vec3(radius, height, radius));

    // Machined plinth, indexing plate and a stepped annular workpiece.
    cell.scene.push(
        Instance::new(body(4.42, 1.99, 0.13)?, graphite)
            .with_transform(shift(Vec3::Y * 0.065) * axle),
    );
    for (x, y, r, h, material) in [
        (BASE, 0.18, 0.6, 0.10, black),
        (BASE, 0.28, 0.52, 0.12, steel),
        (BASE, 0.36, 0.50, 0.04, orange),
        (BASE, 0.425, 0.45, 0.09, graphite),
        (BASE, 0.485, 0.26, 0.03, black),
        (FIXTURE, 0.19, 0.86, 0.12, black),
        (FIXTURE, 0.26, 0.80, 0.06, graphite),
    ] {
        cell.scene.push(
            Instance::new(cylinder.clone(), material)
                .with_transform(shift(vec3(x, y, 0.)) * scale(r, h)),
        );
    }
    let ring = geometry::lathe_profile(
        &[
            vec2(0.31, 0.29),
            vec2(0.68, 0.29),
            vec2(0.68, 0.32),
            vec2(0.60, 0.32),
            vec2(0.60, 0.385),
            vec2(0.585, 0.40),
            vec2(0.34, 0.40),
            vec2(0.31, 0.37),
            vec2(0.31, 0.29),
        ],
        96,
        30.,
    )?;
    let titanium = Material::anodized(vec3(0.24, 0.29, 0.38));
    cell.scene
        .push(Instance::new(ring, titanium).with_transform(shift(Vec3::X * FIXTURE)));
    cell.scene.push(
        Instance::new(geometry::torus(RADIUS, 0.009, 128, 8)?, laser)
            .with_transform(shift(vec3(FIXTURE, 0.401, 0.))),
    );
    let bolt = Arc::new(geometry::cylinder(0.036, 0.03, 6)?);
    for i in 0..12 {
        let angle = TAU * i as f32 / 12.;
        let center = vec3(FIXTURE + 0.735 * angle.cos(), 0.305, 0.735 * angle.sin());
        cell.scene
            .push(Instance::new(bolt.clone(), steel).with_transform(shift(center)));
    }

    for (i, length) in LINKS.into_iter().enumerate() {
        let r = [0.23, 0.188, 0.15][i];
        let half = length * 0.5;
        let depth = 0.32 - 0.065 * i as f32;
        let mat = if i == 1 { white } else { orange };
        cell.attach(
            i,
            body(length + 1.85 * r, 2. * r, depth)?,
            mat,
            shift(Vec3::X * half),
        );
        // Recessed side covers and status bars.
        for sign in [-1., 1.] {
            let z = sign * depth * 0.5;
            cell.attach(
                i,
                body(length * 0.57, r * 0.72, 0.025)?,
                graphite,
                shift(vec3(half, 0., z)),
            );
            cell.attach(
                i,
                body(length * 0.33, 0.025, 0.01)?,
                laser,
                shift(vec3(half, 0., z + sign * 0.014)),
            );
        }
        for (radius, width, material) in [
            (r * 1.15, depth + 0.09, graphite),
            (r * 0.95, depth + 0.115, steel),
            (r * 0.82, depth + 0.13, black),
            (r * 0.55, depth + 0.155, mat),
            (r * 0.22, depth + 0.165, steel),
        ] {
            cell.attach(i, cylinder.clone(), material, axle * scale(radius, width));
        }
    }
    // The scanner stays upright even as the final link turns.
    cell.attach(
        3,
        geometry::sphere(0.185, 48, 24)?,
        graphite,
        Mat4::IDENTITY,
    );
    for (y, radius, height, material) in [
        (-0.012, 0.13, 0.25, black),
        (-0.155, 0.111, 0.06, steel),
        (-0.222, 0.081, 0.077, black),
        (-0.269, 0.066, 0.02, laser),
        (-0.36, 0.011, 0.18, laser),
        (-0.443, 0.046, 0.013, laser),
    ] {
        cell.attach(
            3,
            cylinder.clone(),
            material,
            shift(Vec3::Y * y) * scale(radius, height),
        );
    }
    Ok(cell)
}

fn main() -> Result<(), Box<dyn Error>> {
    let poses = survey()?;
    let mut cell = inspection_cell()?;
    let camera = Camera {
        eye: vec3(1.75, 2.63, 4.42),
        target: vec3(0., 0.85, 0.),
        ..Default::default()
    };
    let mut raster = Rasterizer::default();
    let mut draw = |pose: &Pose, exposure: &mut Exposure, frame: &mut Frame| {
        cell.update(pose);
        exposure.render(
            frame,
            &cell.scene.lighting,
            std::iter::once(((), 1.)),
            |(), sample| {
                raster.render(&cell.scene, &camera, sample);
            },
        );
    };
    #[cfg(feature = "cli")]
    let path = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    #[cfg(feature = "cli")]
    if let Some(path) = &path {
        match path.extension().and_then(|e| e.to_str()) {
            Some("gif") => {
                let mut gif = gif::Encoder::new(std::fs::File::create(path)?, 640, 440, &[])?;
                gif.set_repeat(gif::Repeat::Infinite)?;
                let mut frame = Frame::new(640, 440)?;
                let mut exposure = Exposure::new(&frame, 2)?;
                for pose in &poses {
                    draw(pose, &mut exposure, &mut frame);
                    let mut image =
                        gif::Frame::from_rgba_speed(640, 440, &mut frame.rgba().to_owned(), 10);
                    image.delay = 4;
                    gif.write_frame(&image)?;
                }
                return Ok(());
            }
            Some("png") => {}
            _ => return Err("supply an output path ending in .gif or .png".into()),
        }
    }
    let index = std::env::args()
        .nth(2)
        .map(|value| value.parse())
        .transpose()?
        .unwrap_or(12usize);
    let mut frame = Frame::new(1280, 880)?;
    let mut exposure = Exposure::new(&frame, 2)?;
    draw(&poses[index % FRAMES], &mut exposure, &mut frame);
    #[cfg(feature = "cli")]
    if let Some(path) = path {
        let mut png = png::Encoder::new(
            std::io::BufWriter::new(std::fs::File::create(path)?),
            1280,
            880,
        );
        png.set_color(png::ColorType::Rgba);
        png.set_depth(png::BitDepth::Eight);
        png.write_header()?.write_image_data(frame.rgba())?;
    }
    Ok(())
}

#[test]
fn survey_loop_has_no_joint_flips() {
    let poses = survey().unwrap();
    for (a, b) in poses.iter().zip(poses.iter().cycle().skip(1)) {
        for (left, right) in a.local_transforms().iter().zip(b.local_transforms()) {
            assert!(left.rotation.angle_between(right.rotation) < 0.06);
        }
    }
}
