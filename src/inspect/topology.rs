use super::*;
use ironshot::{
    Mesh, Scene,
    geometry::{InspectionOptions, inspect_mesh},
};

#[derive(Debug, Clone, clap::Args)]
pub(crate) struct Options {
    file: PathBuf,
    /// Restrict the report to a visible part ID. By default inspect the assembly.
    #[arg(long)]
    part: Option<u32>,
    /// Merge vertices within this world-space distance.
    #[arg(long, default_value_t = 0.)]
    weld: f64,
    /// Exit with failure after printing the report for an unprintable mesh.
    #[arg(long)]
    require_printable: bool,
    #[arg(long)]
    clip: Option<usize>,
    #[arg(long, requires = "clip")]
    time: Option<f32>,
}

fn world_mesh(scene: &Scene, id: Option<u32>, limits: &InspectionOptions) -> Result<Mesh> {
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    for part in scene
        .instances
        .iter()
        .filter(|p| p.visible && id.is_none_or(|id| id == p.id))
    {
        let base = u32::try_from(vertices.len())?;
        let n = part.mesh.positions().len();
        ensure!(
            n <= limits.max_vertices - vertices.len()
                && part.mesh.indices().len() <= limits.max_triangles - triangles.len(),
            "assembly exceeds the inspection budget, try --part ID"
        );
        vertices.try_reserve(n)?;
        triangles.try_reserve(part.mesh.indices().len())?;
        vertices.extend(
            part.mesh
                .positions()
                .iter()
                .map(|&p| part.transform.transform_point3(p)),
        );
        let mirrored = part.transform.determinant() < 0.;
        triangles.extend(part.mesh.indices().iter().map(|tri| {
            let mut face = tri.map(|i| base + i);
            if mirrored {
                face.swap(1, 2);
            }
            face
        }));
    }
    ensure!(
        !triangles.is_empty(),
        "no visible triangles match the selection"
    );
    Ok(Mesh::new(vertices, triangles)?)
}

impl Options {
    pub(super) fn run(self) -> Result<()> {
        ensure!(
            self.weld.is_finite() && self.weld >= 0.,
            "weld tolerance must be finite and nonnegative"
        );
        let settings = InspectionOptions {
            weld_tolerance: self.weld,
            ..Default::default()
        };
        let mesh = world_mesh(
            &scene_at(&self.file, self.clip, self.time)?,
            self.part,
            &settings,
        )?;
        let inspection = inspect_mesh(&mesh, settings)?;
        let pass = inspection.is_printable();
        println!(
            "{}",
            json!({"part":self.part,"manifold":inspection.is_manifold(),
            "watertight":inspection.is_watertight(),"printable":pass,"report":inspection})
        );
        ensure!(
            !self.require_printable || pass,
            "mesh failed printability checks"
        );
        Ok(())
    }
}
