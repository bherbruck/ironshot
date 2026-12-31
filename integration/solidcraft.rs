//! Drop this module into the SolidCraft host that owns display meshes.
//! Dependencies: cad-mesh and bloodshot-rs (default-features = false).
use bloodshot::{Mesh, MeshError, cad::CadSpace};

/// Preserve the kernel's triangle order and B-rep face labels. Call once
/// when the host replaces a tessellation, then share the asset via Arc.
pub fn display_mesh(source: &cad_mesh::Mesh, space: CadSpace) -> Result<Mesh, MeshError> {
    space.mesh(
        source.positions.iter().map(|p| [p.x, p.y, p.z]),
        source.normals.iter().map(|n| [n.x, n.y, n.z]),
        source.triangle_indices(),
        &source.tri_face,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use bloodshot::{
        Camera, Frame, Instance, Material, Rasterizer, Scene, cad::UpAxis, glam::DVec3,
    };

    #[test]
    fn render_kernel_display_mesh() -> Result<(), Box<dyn std::error::Error>> {
        let mut source = cad_mesh::Mesh::default();
        source.positions = vec![
            [0., 0., 0.].into(),
            [12., 0., 0.].into(),
            [12., 12., 0.].into(),
            [0., 12., 0.].into(),
        ];
        source.normals = vec![[0., 0., 1.].into(); 4];
        source.triangles = vec![[0, 1, 2], [0, 2, 3]];
        source.tri_face = vec![42, 42];

        let space = CadSpace {
            up: UpAxis::Z,
            origin: DVec3::new(6., 6., 0.),
        };
        let mesh = display_mesh(&source, space)?;
        let mut scene = Scene::default();
        let id = scene.push(Instance::new(mesh, Material::default()));
        scene.validate()?;
        let mut frame = Frame::new(161, 101)?;
        let (lo, hi) = scene.bounds().ok_or("empty scene")?;
        let camera = Camera::fit(lo, hi, frame.aspect());
        Rasterizer::default().render(&scene, &camera, &mut frame);
        let pick = frame.pick(80, 50).ok_or("missed center")?;
        assert_eq!((pick.id, pick.face), (id, 42));
        Ok(())
    }
}
