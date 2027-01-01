#![cfg(all(feature = "import", not(target_arch = "wasm32")))]

use ironshot::{
    Camera, Frame, Rasterizer,
    cad::UpAxis,
    export,
    glam::{DVec3, Vec3},
    import::{
        self,
        step::{StepError, StepOptions},
    },
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("ironshot-step-{}-{nonce}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir.join("geometry with spaces.STP"))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        let _ = fs::remove_dir(self.0.parent().unwrap());
    }
}

#[test]
fn coupling_screws_stay_concentric_between_rendered_frames() {
    let mut model = import::GltfOptions {
        clip: Some(0),
        scene: None,
    }
    .load(Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/coupling.glb"))
    .unwrap();
    let motion = model.motion.unwrap();
    assert_eq!(motion.duration(), 6.);
    assert_eq!(model.scene.instances.len(), 15);
    let axes = model.scene.instances[3..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| pair[0].transform.w_axis.truncate().with_y(0.))
        .collect::<Vec<_>>();
    for i in 0..=288 {
        let t = i as f32 / 48.;
        motion.try_pose(&mut model.scene, t).unwrap();
        for (parts, axis) in model.scene.instances[3..]
            .as_chunks::<2>()
            .0
            .iter()
            .zip(&axes)
        {
            let screw = parts[0].transform.w_axis.truncate();
            assert!((axis.length() - 41.).abs() < 1e-4);
            assert!(screw.with_y(0.).distance(*axis) < 1e-4);
            let washer_top = parts[1].transform.w_axis.y + 2.2;
            assert!(screw.y + 1e-4 >= washer_top);
            if i == 144 {
                assert!((screw.y - 14.2).abs() < 1e-4);
                assert!((screw.y - washer_top).abs() < 1e-4);
            }
        }
    }
}

#[test]
fn bad_files_and_settings_are_rejected_before_running_python() {
    let file = Fixture::new();
    let mut options = StepOptions {
        python: file.0.with_extension("missing"),
        ..Default::default()
    };
    fs::write(&file.0, b"not a STEP model").unwrap();
    assert!(matches!(options.load(&file.0), Err(StepError::Invalid(_))));
    fs::write(&file.0, b"ISO-10303-21;").unwrap();
    assert!(matches!(
        options.load(&file.0),
        Err(StepError::Interpreter(..))
    ));
    for tolerance in [-1., 0., f64::INFINITY, f64::NAN] {
        options.linear_deflection_mm = tolerance;
        assert!(matches!(options.load(&file.0), Err(StepError::Invalid(_))));
    }
    options.linear_deflection_mm = 0.1;
    options.angular_deflection_rad = 4.;
    assert!(matches!(options.load(&file.0), Err(StepError::Invalid(_))));
    options.angular_deflection_rad = 0.2;
    options.timeout = Duration::ZERO;
    assert!(matches!(options.load(&file.0), Err(StepError::Invalid(_))));
}

fn generate(command: &mut Command, path: &Path) {
    let output = command.arg(path).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[ignore = "requires Python with cadquery-ocp"]
fn nested_colored_occurrences_share_meshes_and_render() {
    let file = Fixture::new();
    let options = StepOptions::default();
    generate(
        Command::new(&options.python)
            .args(["-I", "-B"])
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("integration/step_coupling.py")),
        &file.0,
    );
    let bytes = fs::read(&file.0).unwrap();
    let model = options.load(&file.0).unwrap();
    assert_eq!(fs::read(&file.0).unwrap(), bytes);
    let parts = &model.parts;
    let scene = &model.scene;
    assert_eq!(parts.len(), 15);
    assert_eq!(parts.len(), scene.instances.len());
    let screws: Vec<_> = parts
        .iter()
        .enumerate()
        .filter(|(_, p)| p.name == "M8 socket screw")
        .collect();
    assert_eq!(screws.len(), 6);
    let first = &scene.instances[screws[0].0];
    for &(index, part) in &screws {
        let instance = &scene.instances[index];
        assert!(Arc::ptr_eq(&instance.mesh, &first.mesh));
        assert_eq!(part.definition, screws[0].1.definition);
        assert_eq!(part.path.len(), 3);
        assert_eq!(part.id, instance.id);
        let xyz = part.placement.w_axis.truncate();
        assert!((xyz.truncate().length() - 41.).abs() < 1e-6);
        assert!((xyz.z - 57.).abs() < 1e-6);
    }
    let orange = parts
        .iter()
        .find(|p| p.name == "Elastomer")
        .unwrap()
        .color
        .unwrap();
    assert!(orange[0] > 0.99 && orange[1] < 0.2 && orange[2] < 0.015);
    for part in &scene.instances {
        let mesh = &part.mesh;
        let normals = mesh.normals().unwrap();
        assert_eq!(mesh.face_labels().unwrap().len(), mesh.indices().len());
        for tri in mesh.indices() {
            let [a, b, c] = tri.map(|i| mesh.positions()[i as usize]);
            let n = tri.map(|i| normals[i as usize]).into_iter().sum::<Vec3>();
            assert!(
                (b - a).cross(c - a).dot(n) >= -1e-5,
                "inverted face on {}",
                part.id
            );
        }
    }
    let (lo, hi) = scene.bounds().unwrap();
    assert!((lo.y + 41.).abs() < 1e-4 && (hi.y - 63.9).abs() < 1e-4);
    let mut frame = Frame::new(240, 180).unwrap();
    Rasterizer::default().render(scene, &Camera::fit(lo, hi, frame.aspect()), &mut frame);
    let picked = (0..180)
        .flat_map(|y| (0..240).map(move |x| (x, y)))
        .find_map(|(x, y)| frame.pick(x, y))
        .unwrap();
    let hit = scene.instances.iter().find(|p| p.id == picked.id).unwrap();
    assert!(hit.mesh.face_labels().unwrap().contains(&picked.face));
    let glb = export::glb(scene).unwrap();
    assert_eq!(gltf::Gltf::from_slice(&glb).unwrap().meshes().len(), 5);
    let restored = import::gltf_scene(&glb).unwrap();
    assert_eq!(restored.instances.len(), parts.len());
    assert!(restored.bounds().unwrap().0.abs_diff_eq(lo, 1e-4));
}

#[test]
#[ignore = "requires Python with cadquery-ocp"]
fn face_colors_keep_source_labels_and_step_units() {
    let file = Fixture::new();
    let mut options = StepOptions::default();
    generate(
        Command::new(&options.python).args([
            "-I",
            "-B",
            "-c",
            r#"
from OCP.BRepPrimAPI import BRepPrimAPI_MakeBox
from OCP.STEPCAFControl import STEPCAFControl_Writer
from OCP.STEPControl import STEPControl_AsIs
from OCP.TCollection import TCollection_ExtendedString
from OCP.TDocStd import TDocStd_Document
from OCP.XCAFDoc import XCAFDoc_DocumentTool, XCAFDoc_ColorSurf
from OCP.Quantity import Quantity_Color, Quantity_TOC_RGB
from OCP.TopExp import TopExp_Explorer
from OCP.TopAbs import TopAbs_FACE
from OCP.IFSelect import IFSelect_RetDone
import sys
doc = TDocStd_Document(TCollection_ExtendedString("BinXCAF"))
shapes = XCAFDoc_DocumentTool.ShapeTool_s(doc.Main())
colors = XCAFDoc_DocumentTool.ColorTool_s(doc.Main())
box=BRepPrimAPI_MakeBox(40.,20.,10.).Shape()
base=shapes.AddShape(box,False)
colors.SetColor(base,Quantity_Color(0.,0.,1.,Quantity_TOC_RGB),XCAFDoc_ColorSurf)
first=TopExp_Explorer(box,TopAbs_FACE).Current()
label=shapes.AddSubShape(base,first)
colors.SetColor(label,Quantity_Color(1.,0.,0.,Quantity_TOC_RGB),XCAFDoc_ColorSurf)
writer=STEPCAFControl_Writer()
writer.SetColorMode(True)
assert writer.Transfer(doc,STEPControl_AsIs)
assert writer.Write(sys.argv[1])==IFSelect_RetDone
"#,
        ]),
        &file.0,
    );
    let scene = import::load(&file.0).unwrap();
    assert_eq!(scene.instances.len(), 2);
    let mut labels = Vec::new();
    for part in &scene.instances {
        labels.extend_from_slice(part.mesh.face_labels().unwrap());
    }
    labels.sort_unstable();
    labels.dedup();
    assert_eq!(labels, [0, 1, 2, 3, 4, 5]);
    assert!(
        scene
            .instances
            .iter()
            .any(|p| p.material.albedo == Vec3::X && p.mesh.indices().len() == 2)
    );
    assert!(
        scene
            .instances
            .iter()
            .any(|p| p.material.albedo == Vec3::Z && p.mesh.indices().len() == 10)
    );
    assert_eq!(
        scene.bounds().unwrap(),
        (Vec3::new(0., 0., -20.), Vec3::new(40., 10., 0.))
    );
    options.space.up = UpAxis::Y;
    options.space.origin = DVec3::new(20., 10., 5.);
    let centered = options.load(&file.0).unwrap().scene;
    assert_eq!(
        centered.bounds().unwrap(),
        (Vec3::new(-20., -10., -5.), Vec3::new(20., 10., 5.))
    );
}

#[test]
#[ignore = "requires Python with cadquery-ocp"]
fn worker_reports_truncation_and_obeys_timeout() {
    let file = Fixture::new();
    fs::write(&file.0, b"ISO-10303-21;HEADER;").unwrap();
    let mut options = StepOptions::default();
    let error = options.load(&file.0).unwrap_err();
    assert!(matches!(error,StepError::Worker(ref msg) if msg.contains("incomplete STEP")));
    options.timeout = Duration::from_nanos(1);
    assert!(matches!(options.load(&file.0), Err(StepError::Timeout)));
}

#[test]
#[ignore = "requires Python with cadquery-ocp"]
fn curved_faces_respect_source_units_and_deflection() {
    let file = Fixture::new();
    let mut options = StepOptions::default();
    generate(Command::new(&options.python).args(["-I","-B","-c",r#"
from OCP.BRepPrimAPI import BRepPrimAPI_MakeSphere, BRepPrimAPI_MakeTorus, BRepPrimAPI_MakeCone
from OCP.STEPControl import STEPControl_Writer,STEPControl_AsIs
from OCP.IFSelect import IFSelect_RetDone
import sys
writer=STEPControl_Writer()
for maker in [BRepPrimAPI_MakeSphere(12.),BRepPrimAPI_MakeTorus(19.,4.),BRepPrimAPI_MakeCone(30.,0.,10.)]:
    assert writer.Transfer(maker.Shape(),STEPControl_AsIs)==IFSelect_RetDone
assert writer.Write(sys.argv[1])==IFSelect_RetDone
"#]),&file.0);
    // Give the same numeric dimensions centimetre units. A 30-unit
    // cone radius should become 300 mm in Ironshot.
    let text = fs::read_to_string(&file.0).unwrap();
    assert!(text.contains(".MILLI."));
    fs::write(&file.0, text.replace(".MILLI.", ".CENTI.")).unwrap();
    options.angular_deflection_rad = 0.7;
    options.linear_deflection_mm = 1.0;
    let coarse = options.load(&file.0).unwrap();
    options.angular_deflection_rad = 0.25;
    options.linear_deflection_mm = 0.2;
    let fine = options.load(&file.0).unwrap();
    let count = |scene: &ironshot::Scene| {
        scene
            .instances
            .iter()
            .map(|p| p.mesh.indices().len())
            .sum::<usize>()
    };
    assert_eq!(fine.parts.len(), 3);
    assert!(count(&fine.scene) > count(&coarse.scene));
    let xmax = fine
        .scene
        .instances
        .iter()
        .flat_map(|p| {
            p.mesh
                .positions()
                .iter()
                .map(|v| p.transform.transform_point3(*v).x)
        })
        .fold(f32::NEG_INFINITY, f32::max);
    assert!(
        (xmax - 300.).abs() < 0.25,
        "wrong STEP unit conversion: {xmax} mm"
    );
}
