//! Joint hierarchies, independent local transform tracks and four-weight
//! linear blend skinning. All joint indices are zero-based. Mesh vertices
//! and joint matrices share model coordinates before the instance transform.
//!
//! ```
//! use ironshot::{Transform, animation::{Channel, Keyframe, rig::*}};
//! use ironshot::glam::{Quat, Vec3};
//! use std::time::Duration;
//!
//! let pivot = Transform { translation: Vec3::X, ..Transform::IDENTITY };
//! let rig = Skeleton::new([Joint { parent: None, bind: pivot }])?;
//! let rotation = Channel::new([
//!     Keyframe::new(Duration::ZERO, Quat::IDENTITY),
//!     Keyframe::new(Duration::from_secs(1), Quat::from_rotation_z(1.0)),
//! ])?;
//! let track = JointTrack { rotation: Some(rotation), ..Default::default() };
//! let clip = AnimationClip::new(&rig, [(0, track)])?;
//! let pose = clip.sample(Duration::from_millis(500))?;
//! // Attach a rigid part at the pivot, or use Skin::deform for a flexible mesh.
//! let matrix = pose.joint_matrices()[0];
//! assert_eq!(matrix.transform_point3(Vec3::ZERO), Vec3::X);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use super::{Channel, Interpolate};
use crate::{Mesh, MeshError, Transform};
use glam::{Mat3, Mat4, Quat, Vec3};
use std::{sync::Arc, time::Duration};

mod ik;
pub use ik::{IkChain, IkError, IkSolution, IkTarget, JointLimit};

#[derive(Debug, thiserror::Error)]
pub enum RigError {
    #[error("a skeleton must contain at least one joint")]
    Empty,
    #[error("joint {0} must come after its parent")]
    Parent(usize),
    #[error("joint {0} has a non-invertible or invalid transform")]
    Transform(usize),
    #[error("expected one local transform per joint")]
    PoseLength,
    #[error("pose belongs to a different skeleton")]
    SkeletonMismatch,
    #[error("joint {0} is missing from the skeleton or already has a track")]
    Track(usize),
    #[error("expected one set of skin weights per vertex")]
    WeightCount,
    #[error("vertex {0} has invalid joint indices or weights")]
    Weights(usize),
    #[error("the blended transform collapses the tangent frame at vertex {0}")]
    Collapsed(usize),
    #[error(transparent)]
    Mesh(#[from] MeshError),
}

/// Parents precede children. Multiple independent roots are allowed.
#[derive(Debug, Clone, Copy, Default)]
pub struct Joint {
    pub parent: Option<usize>,
    /// Joint-local transform in the rest pose, relative to its parent.
    pub bind: Transform,
}

#[derive(Debug)]
struct Bind {
    joints: Vec<Joint>,
    inverse: Vec<Mat4>,
}

/// Cloning shares the hierarchy and precomputed inverse bind matrices.
#[derive(Clone, Debug)]
pub struct Skeleton(Arc<Bind>);

impl Skeleton {
    pub fn new(joints: impl IntoIterator<Item = Joint>) -> Result<Self, RigError> {
        let joints: Vec<_> = joints.into_iter().collect();
        if joints.is_empty() {
            return Err(RigError::Empty);
        }
        let mut inverse = Vec::with_capacity(joints.len());
        for (index, joint) in joints.iter().enumerate() {
            let global = compose(&inverse, index, joint.parent, joint.bind)?;
            inverse.push(global);
        }
        for (i, matrix) in inverse.iter_mut().enumerate() {
            *matrix = matrix.inverse();
            if !matrix.is_finite() {
                return Err(RigError::Transform(i));
            }
        }
        Ok(Self(Arc::new(Bind { joints, inverse })))
    }

    pub fn joints(&self) -> &[Joint] {
        &self.0.joints
    }

    /// The original joint transforms before applying animation or constraints.
    pub fn bind_pose(&self) -> Result<Pose, RigError> {
        self.evaluate(|_, bind| bind)
    }

    /// Compose an externally solved pose from parent-relative transforms.
    pub fn pose(&self, locals: &[Transform]) -> Result<Pose, RigError> {
        if locals.len() != self.joints().len() {
            return Err(RigError::PoseLength);
        }
        self.evaluate(|i, _| locals[i])
    }

    fn evaluate(&self, local: impl Fn(usize, Transform) -> Transform) -> Result<Pose, RigError> {
        let mut global = Vec::with_capacity(self.joints().len());
        let mut palette = Vec::with_capacity(self.joints().len());
        let mut locals = Vec::with_capacity(self.joints().len());
        for (i, joint) in self.joints().iter().enumerate() {
            let value = local(i, joint.bind);
            let model = compose(&global, i, joint.parent, value)?;
            locals.push(value);
            let matrix = model * self.0.inverse[i];
            if !matrix.is_finite() {
                return Err(RigError::Transform(i));
            }
            global.push(model);
            palette.push(matrix);
        }
        Ok(Pose {
            skeleton: self.clone(),
            locals,
            global,
            palette,
        })
    }
}

fn compose(
    globals: &[Mat4],
    index: usize,
    parent: Option<usize>,
    local: Transform,
) -> Result<Mat4, RigError> {
    if !local.is_valid() {
        return Err(RigError::Transform(index));
    }
    let matrix = match parent {
        Some(i) => *globals.get(i).ok_or(RigError::Parent(index))? * local.matrix(),
        None => local.matrix(),
    };
    let determinant = matrix.determinant();
    if !matrix.is_finite() || determinant == 0. || !determinant.is_finite() {
        return Err(RigError::Transform(index));
    }
    Ok(matrix)
}

#[derive(Clone, Debug)]
pub struct Pose {
    skeleton: Skeleton,
    locals: Vec<Transform>,
    global: Vec<Mat4>,
    palette: Vec<Mat4>,
}

impl Pose {
    pub fn skeleton(&self) -> &Skeleton {
        &self.skeleton
    }

    /// Exact parent-relative transforms, including every animated scale.
    pub fn local_transforms(&self) -> &[Transform] {
        &self.locals
    }

    /// Model-space transforms for attaching rigid parts in joint coordinates.
    pub fn joint_matrices(&self) -> &[Mat4] {
        &self.global
    }
    /// Current joint matrices multiplied by their inverse bind matrices.
    pub fn skin_matrices(&self) -> &[Mat4] {
        &self.palette
    }
}

/// Each populated channel replaces the corresponding local bind component.
#[derive(Default, Clone, Debug)]
pub struct JointTrack {
    pub translation: Option<Channel<Vec3>>,
    pub rotation: Option<Channel<Quat>>,
    pub scale: Option<Channel<Vec3>>,
}

impl JointTrack {
    fn sample(&self, bind: Transform, time: Duration) -> Transform {
        Transform {
            translation: self
                .translation
                .as_ref()
                .map_or(bind.translation, |c| c.sample(time)),
            rotation: self
                .rotation
                .as_ref()
                .map_or(bind.rotation, |c| c.sample(time)),
            scale: self.scale.as_ref().map_or(bind.scale, |c| c.sample(time)),
        }
    }
    fn duration(&self) -> Duration {
        fn end<T: Interpolate>(channel: &Option<Channel<T>>) -> Duration {
            channel
                .as_ref()
                .and_then(|c| c.keys().last())
                .map_or(Duration::ZERO, |k| k.time)
        }
        end(&self.translation)
            .max(end(&self.rotation))
            .max(end(&self.scale))
    }
}

/// A deterministic clip. Untracked joints inherit the bind pose.
#[derive(Clone, Debug)]
pub struct AnimationClip {
    skeleton: Skeleton,
    tracks: Vec<Option<JointTrack>>,
    duration: Duration,
}

impl AnimationClip {
    pub fn new(
        skeleton: &Skeleton,
        tracks: impl IntoIterator<Item = (usize, JointTrack)>,
    ) -> Result<Self, RigError> {
        let mut storage = vec![None; skeleton.joints().len()];
        let mut duration = Duration::ZERO;
        for (index, track) in tracks {
            let slot = storage.get_mut(index).ok_or(RigError::Track(index))?;
            if slot.is_some() {
                return Err(RigError::Track(index));
            }
            duration = duration.max(track.duration());
            *slot = Some(track);
        }
        Ok(Self {
            skeleton: skeleton.clone(),
            tracks: storage,
            duration,
        })
    }

    /// Timestamp of the last key in any channel.
    pub fn duration(&self) -> Duration {
        self.duration
    }

    /// Sample any time in isolation, holding shorter channels at their ends.
    pub fn sample(&self, time: Duration) -> Result<Pose, RigError> {
        self.skeleton.evaluate(|i, bind| {
            self.tracks[i]
                .as_ref()
                .map_or(bind, |track| track.sample(bind, time))
        })
    }
}

/// Up to four influences per vertex. Zero-weight indices are ignored.
#[derive(Clone, Copy, Debug)]
pub struct Weights {
    pub joints: [usize; 4],
    pub weights: [f32; 4],
}

impl Weights {
    pub fn rigid(joint: usize) -> Self {
        Self {
            joints: [joint, 0, 0, 0],
            weights: [1., 0., 0., 0.],
        }
    }

    fn normalize(&mut self, count: usize, index: usize) -> Result<(), RigError> {
        let mut sum = 0.0_f64;
        for (joint, weight) in self.joints.into_iter().zip(self.weights) {
            if !weight.is_finite() || weight < 0. || (weight > 0. && joint >= count) {
                return Err(RigError::Weights(index));
            }
            sum += f64::from(weight);
        }
        if sum == 0. {
            return Err(RigError::Weights(index));
        }
        self.weights = self.weights.map(|w| (f64::from(w) / sum) as f32);
        Ok(())
    }

    fn matrix(&self, palette: &[Mat4]) -> Mat4 {
        let mut matrix = Mat4::ZERO;
        for (joint, weight) in self.joints.into_iter().zip(self.weights) {
            if weight != 0. {
                matrix += palette[joint] * weight;
            }
        }
        matrix
    }
}

/// A mesh in bind coordinates and its validated vertex influences.
/// Deforming a skin always reads the immutable rest mesh.
#[derive(Clone, Debug)]
pub struct Skin {
    skeleton: Skeleton,
    mesh: Arc<Mesh>,
    weights: Arc<[Weights]>,
}

impl Skin {
    pub fn new(
        skeleton: &Skeleton,
        mesh: impl Into<Arc<Mesh>>,
        mut weights: Vec<Weights>,
    ) -> Result<Self, RigError> {
        let mesh = mesh.into();
        if weights.len() != mesh.positions().len() {
            return Err(RigError::WeightCount);
        }
        for (i, w) in weights.iter_mut().enumerate() {
            w.normalize(skeleton.joints().len(), i)?;
        }
        Ok(Self {
            skeleton: skeleton.clone(),
            mesh,
            weights: weights.into(),
        })
    }

    /// Blend bind-to-model matrices, transform normals by the inverse
    /// transpose and reorthogonalize tangents. Rebuild bounds while keeping
    /// triangle order, face labels and UVs intact.
    pub fn deform(&self, pose: &Pose) -> Result<Mesh, RigError> {
        if !Arc::ptr_eq(&self.skeleton.0, &pose.skeleton.0) {
            return Err(RigError::SkeletonMismatch);
        }
        let mesh = &self.mesh;
        let count = self.weights.len();
        let mut positions = Vec::with_capacity(count);
        let mut normals = mesh.normals().map(|_| Vec::with_capacity(count));
        let mut tangents = mesh.tangents().map(|_| Vec::with_capacity(count));
        for (i, w) in self.weights.iter().enumerate() {
            let transform = w.matrix(&pose.palette);
            // Matrix blending can round the homogeneous coordinate away
            // from exactly one, so apply the affine part explicitly.
            let linear = Mat3::from_mat4(transform);
            positions.push(linear * mesh.positions()[i] + transform.w_axis.truncate());
            if normals.is_none() && tangents.is_none() {
                continue;
            }
            let determinant = linear.determinant();
            if !determinant.is_finite() || determinant == 0. {
                return Err(RigError::Collapsed(i));
            }
            let mut normal = None;
            if let (Some(out), Some(input)) = (&mut normals, mesh.normals()) {
                let n = (linear.inverse().transpose() * input[i])
                    .try_normalize()
                    .ok_or(RigError::Collapsed(i))?;
                out.push(n);
                normal = Some(n);
            }
            if let (Some(out), Some(input)) = (&mut tangents, mesh.tangents()) {
                let mut t = linear * input[i].truncate();
                if let Some(n) = normal {
                    t -= n * t.dot(n);
                }
                let t = t.try_normalize().ok_or(RigError::Collapsed(i))?;
                out.push(t.extend(input[i].w * determinant.signum()));
            }
        }
        let faces = (0..mesh.indices().len()).map(|i| mesh.face(i)).collect();
        let mut result = Mesh::new(positions, mesh.indices().to_vec())?.with_faces(faces)?;
        if let Some(n) = normals {
            result = result.with_normals(n)?;
        }
        if let Some(t) = tangents {
            result = result.with_tangents(t)?;
        }
        if let Some(uv) = mesh.uvs() {
            result = result.with_uvs(uv.to_vec())?;
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animation::Keyframe;
    use glam::Vec2;
    use std::f32::consts::FRAC_PI_2;

    fn translated(translation: Vec3) -> Transform {
        Transform {
            translation,
            ..Transform::IDENTITY
        }
    }

    fn hinge() -> Skeleton {
        Skeleton::new([
            Joint::default(),
            Joint {
                parent: Some(0),
                bind: translated(Vec3::X),
            },
        ])
        .unwrap()
    }

    fn triangle() -> Mesh {
        Mesh::new(vec![Vec3::ZERO, Vec3::X * 2., Vec3::Y], vec![[0, 1, 2]])
            .unwrap()
            .with_uvs(vec![Vec2::ZERO, Vec2::X, Vec2::Y])
            .unwrap()
            .with_normals(vec![Vec3::Z; 3])
            .unwrap()
            .with_tangents(vec![Vec3::X.extend(1.); 3])
            .unwrap()
            .with_faces(vec![37])
            .unwrap()
    }

    #[test]
    fn parent_motion_is_composed_before_local_animation() {
        let skeleton = hinge();
        let seconds = Duration::from_secs;
        let root = JointTrack {
            translation: Some(
                Channel::new([
                    Keyframe::new(Duration::ZERO, Vec3::ZERO),
                    Keyframe::new(seconds(2), Vec3::Y * 2.),
                ])
                .unwrap(),
            ),
            ..Default::default()
        };
        let hinge = JointTrack {
            rotation: Some(
                Channel::new([
                    Keyframe::new(Duration::ZERO, Quat::IDENTITY),
                    Keyframe::new(seconds(1), Quat::from_rotation_z(FRAC_PI_2)),
                ])
                .unwrap(),
            ),
            ..Default::default()
        };
        let clip = AnimationClip::new(&skeleton, [(1, hinge), (0, root)]).unwrap();
        assert_eq!(clip.duration(), seconds(2));
        let pose = clip.sample(seconds(2)).unwrap();
        assert!(
            pose.joint_matrices()[1]
                .transform_point3(Vec3::X)
                .abs_diff_eq(Vec3::new(1., 3., 0.), 1e-5)
        );
        assert!(
            pose.skin_matrices()[1]
                .transform_point3(Vec3::X * 2.)
                .abs_diff_eq(Vec3::new(1., 3., 0.), 1e-5)
        );
        for &m in clip.sample(Duration::ZERO).unwrap().skin_matrices() {
            assert!(m.abs_diff_eq(Mat4::IDENTITY, 1e-6));
        }
    }

    #[test]
    fn bind_mesh_is_preserved_and_weights_are_normalized_once() {
        let skeleton = hinge();
        let original = Arc::new(triangle());
        let blend = Weights {
            joints: [0, 1, 999, 0],
            weights: [3., 3., 0., 0.],
        };
        let skin = Skin::new(
            &skeleton,
            original.clone(),
            vec![Weights::rigid(0), blend, Weights::rigid(1)],
        )
        .unwrap();
        let moved = skeleton
            .pose(&[Transform::IDENTITY, translated(Vec3::X + Vec3::Y * 2.)])
            .unwrap();
        let deformed = skin.deform(&moved).unwrap();
        assert_eq!(
            deformed.positions(),
            &[Vec3::ZERO, Vec3::new(2., 1., 0.), Vec3::Y * 3.]
        );
        assert_eq!(deformed.indices(), original.indices());
        assert_eq!(deformed.uvs(), original.uvs());
        assert_eq!(deformed.face(0), 37);
        assert_eq!(deformed.bounds(), (Vec3::ZERO, Vec3::new(2., 3., 0.)));
        assert_eq!(original.positions()[1], Vec3::X * 2.);
        let rest = skeleton
            .pose(&[Transform::IDENTITY, translated(Vec3::X)])
            .unwrap();
        assert_eq!(
            skin.deform(&rest).unwrap().positions(),
            original.positions()
        );
    }

    #[test]
    fn nonuniform_mirror_uses_inverse_transpose_and_flips_tangent_handedness() {
        let skeleton = Skeleton::new([Joint::default()]).unwrap();
        let mesh = triangle()
            .with_normals(vec![Vec3::X + Vec3::Y; 3])
            .unwrap()
            .with_tangents(vec![(Vec3::X - Vec3::Y).extend(1.); 3])
            .unwrap();
        let skin = Skin::new(&skeleton, mesh, vec![Weights::rigid(0); 3]).unwrap();
        let pose = skeleton
            .pose(&[Transform {
                scale: Vec3::new(-2., 1., 1.),
                ..Transform::IDENTITY
            }])
            .unwrap();
        let result = skin.deform(&pose).unwrap();
        let n = result.normals().unwrap()[0];
        let t = result.tangents().unwrap()[0];
        assert!(n.abs_diff_eq(Vec3::new(-0.5, 1., 0.).normalize(), 1e-6));
        assert!(n.dot(t.truncate()).abs() < 1e-6);
        assert_eq!(t.w, -1.);
    }

    #[test]
    fn validates_hierarchy_pose_and_influences() {
        assert!(matches!(Skeleton::new([]), Err(RigError::Empty)));
        assert!(matches!(
            Skeleton::new([Joint {
                parent: Some(0),
                ..Default::default()
            }]),
            Err(RigError::Parent(0))
        ));
        let skeleton = hinge();
        assert!(matches!(skeleton.pose(&[]), Err(RigError::PoseLength)));
        assert!(matches!(
            skeleton.pose(&[
                Transform::IDENTITY,
                Transform {
                    scale: Vec3::ZERO,
                    ..Transform::IDENTITY
                }
            ]),
            Err(RigError::Transform(1))
        ));
        assert!(
            AnimationClip::new(
                &skeleton,
                [(1, JointTrack::default()), (1, JointTrack::default())]
            )
            .is_err()
        );
        for weights in [
            Weights::rigid(2),
            Weights {
                joints: [0; 4],
                weights: [0.; 4],
            },
            Weights {
                joints: [0; 4],
                weights: [f32::NAN; 4],
            },
        ] {
            assert!(matches!(
                Skin::new(&skeleton, triangle(), vec![weights; 3]),
                Err(RigError::Weights(0))
            ));
        }
        let skin = Skin::new(&skeleton, triangle(), vec![Weights::rigid(1); 3]).unwrap();
        let foreign = hinge().pose(&[Transform::IDENTITY; 2]).unwrap();
        assert!(matches!(
            skin.deform(&foreign),
            Err(RigError::SkeletonMismatch)
        ));
    }
}
