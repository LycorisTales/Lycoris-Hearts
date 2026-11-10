use crate::{
    animation_driver::{ActorPose, TRACK_NAME_BYTES},
    dynamics::{self, Matrix},
    head_look::NodeOverrides,
};

pub const PI: f32 = f32::from_bits(0x4049_0fdb);

pub const BILLBOARD_X: u32 = 0x10;
pub const BILLBOARD_Y: u32 = 0x20;
pub const BILLBOARD_Z: u32 = 0x40;
pub const BILLBOARD_AXES: u32 = BILLBOARD_X | BILLBOARD_Y | BILLBOARD_Z;

/// Immutable package facts needed to seed one live billboard object.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BillboardSource {
    pub node: u32,
    pub name: [u8; TRACK_NAME_BYTES],
    pub attributes: u32,
    pub authored_rotation: [f32; 4],
    pub compensation_parent: Option<(u32, [u8; TRACK_NAME_BYTES])>,
}

/// One post-`Run` local quaternion, published to every hierarchy consumer.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BillboardRotation {
    pub node: u32,
    pub name: [u8; TRACK_NAME_BYTES],
    pub rotation: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
struct LiveBillboard {
    source: BillboardSource,
    rotation: [f32; 4],
    particle: bool,
    pose_sample: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
struct CompensationParent {
    node: u32,
    name: [u8; TRACK_NAME_BYTES],
    rotation: [f32; 4],
}

/// Per-character billboard locals. Cloning an Actor checkpoints these values.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct NodeBillboardState {
    nodes: Vec<LiveBillboard>,
    compensation: Vec<CompensationParent>,
    last_pose_sample: u64,
}

impl NodeBillboardState {
    pub fn install(
        &mut self,
        sources: impl IntoIterator<Item = BillboardSource>,
        pose_sample: u64,
    ) {
        self.nodes.clear();
        self.compensation.clear();
        self.last_pose_sample = pose_sample;
        for source in sources
            .into_iter()
            .filter(|source| source.attributes & BILLBOARD_AXES != 0)
        {
            if let Some((node, name)) = source.compensation_parent
                && !self.compensation.iter().any(|entry| entry.node == node)
            {
                self.compensation.push(CompensationParent {
                    node,
                    name,
                    rotation: [0.0, 0.0, 0.0, 1.0],
                });
            }
            self.nodes.push(LiveBillboard {
                rotation: source.authored_rotation,
                source,
                particle: false,
                pose_sample,
            });
        }
    }

    pub fn clear(&mut self) {
        self.nodes.clear();
        self.compensation.clear();
        self.last_pose_sample = 0;
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        self.nodes.capacity() * std::mem::size_of::<LiveBillboard>()
            + self.compensation.capacity() * std::mem::size_of::<CompensationParent>()
    }

    /// The billboards, then the compensated parents: a parent's compensation
    /// is the last write to it, so applied in this order it wins.
    pub fn rotations(&self) -> impl Iterator<Item = BillboardRotation> + '_ {
        self.nodes
            .iter()
            .map(|node| BillboardRotation {
                node: node.source.node,
                name: node.source.name,
                rotation: node.rotation,
            })
            .chain(self.compensation.iter().map(|node| BillboardRotation {
                node: node.node,
                name: node.name,
                rotation: node.rotation,
            }))
    }

    pub fn compensate(&mut self, root_rotation: [f32; 4]) {
        let inverse_root = [
            -root_rotation[0],
            -root_rotation[1],
            -root_rotation[2],
            root_rotation[3],
        ];
        for parent in &mut self.compensation {
            parent.rotation = inverse_root;
        }
    }

    /// Type10's local posture writer belongs to CParticleEmitter::Run, rather
    /// than the ordinary CSsfObject Run. The immutable model class snapshot
    /// identifies these objects before the first generic billboard pass.
    pub fn defer_particle_nodes(&mut self, nodes: impl IntoIterator<Item = u32>) {
        for node in nodes {
            if let Some(live) = self.nodes.iter_mut().find(|live| live.source.node == node) {
                live.particle = true;
            }
        }
    }

    pub fn register_particle_sources(
        &mut self,
        sources: impl IntoIterator<Item = BillboardSource>,
        pose_sample: u64,
    ) {
        for source in sources {
            if let Some(live) = self
                .nodes
                .iter_mut()
                .find(|live| live.source.node == source.node)
            {
                live.particle = true;
                continue;
            }
            if let Some((node, name)) = source.compensation_parent
                && !self.compensation.iter().any(|entry| entry.node == node)
            {
                self.compensation.push(CompensationParent {
                    node,
                    name,
                    rotation: [0.0, 0.0, 0.0, 1.0],
                });
            }
            self.nodes.push(LiveBillboard {
                rotation: source.authored_rotation,
                source,
                particle: true,
                pose_sample,
            });
        }
    }

    #[must_use]
    pub fn owns_particle_node(&self, node: u32) -> bool {
        self.nodes
            .iter()
            .any(|live| live.particle && live.source.node == node)
    }

    pub fn fold_particle_digest(&self, fold: &mut impl FnMut(u32)) {
        if !self.nodes.iter().any(|node| node.particle) {
            return;
        }
        fold(0x5041_3034);
        fold(self.nodes.iter().filter(|node| node.particle).count() as u32);
        for node in self.nodes.iter().filter(|node| node.particle) {
            fold(node.source.node);
            fold(node.source.attributes);
            fold(node.pose_sample as u32);
            fold((node.pose_sample >> 32) as u32);
            for lane in node.rotation {
                fold(lane.to_bits());
            }
        }
    }

    pub fn run_particles(
        &mut self,
        camera: crate::particles::frame::CameraFrame,
        pose: &ActorPose,
        overrides: &mut NodeOverrides,
        mut active: impl FnMut(u32) -> bool,
    ) -> std::io::Result<()> {
        for parent in &self.compensation {
            overrides.set_rotation(parent.node, parent.rotation);
        }
        for node in self.nodes.iter_mut().filter(|node| node.particle) {
            if !active(node.source.node) {
                continue;
            }
            let mut current = node.rotation;
            if pose.sample_serial() != node.pose_sample {
                for track in 0..pose.len() {
                    if pose.raw_name(track) == node.source.name
                        && node.source.name[0] != 0
                        && let Some(rotation) = pose.row(track).and_then(|row| row.rotation)
                    {
                        current = rotation;
                    }
                }
            }
            if let Some((_, rotation)) = overrides
                .rotation
                .iter()
                .find(|entry| entry.0 == node.source.node)
            {
                current = *rotation;
            }
            let flags = ((node.source.attributes & BILLBOARD_AXES) << 3) as u16;
            node.rotation = crate::particles::frame::camera_rotation(current, camera.euler, flags)?;
            overrides.set_rotation(node.source.node, node.rotation);
            node.pose_sample = pose.sample_serial();
        }
        Ok(())
    }

    pub fn run(&mut self, camera_world: &Matrix, pose: &ActorPose, overrides: &mut NodeOverrides) {
        if self.nodes.is_empty() {
            return;
        }
        for parent in &self.compensation {
            overrides.set_rotation(parent.node, parent.rotation);
        }
        let camera = camera_euler(camera_world);
        let pose_wrote = pose.sample_serial() != self.last_pose_sample;
        for node in self.nodes.iter_mut().filter(|node| !node.particle) {
            let mut current = node.rotation;
            if pose_wrote {
                for track in 0..pose.len() {
                    if pose.raw_name(track) == node.source.name
                        && node.source.name[0] != 0
                        && let Some(rotation) = pose.row(track).and_then(|row| row.rotation)
                    {
                        current = rotation;
                    }
                }
            }
            if let Some((_, rotation)) = overrides
                .rotation
                .iter()
                .find(|(index, _)| *index == node.source.node)
            {
                current = *rotation;
            }
            node.rotation = billboard_rotation(current, camera, node.source.attributes);
            overrides.set_rotation(node.source.node, node.rotation);
        }
        // A compensated parent that is itself a billboard (character 1152's
        // BillDummy01 over the orbs' discs, all axes) keeps the compensation:
        // its world rotation is then the identity and its billboard children
        // face the camera in world space, as the console draws them. Its own
        // billboard posture would turn them a second time.
        for parent in &self.compensation {
            overrides.set_rotation(parent.node, parent.rotation);
        }
        self.last_pose_sample = pose.sample_serial();
    }
}

#[must_use]
pub fn camera_euler(camera_world: &Matrix) -> [f32; 3] {
    let mut matrix = *camera_world;
    for column in 0..3 {
        let length = (matrix[0][column] * matrix[0][column]
            + matrix[1][column] * matrix[1][column]
            + matrix[2][column] * matrix[2][column])
            .sqrt();
        if length != 0.0 {
            for row in matrix.iter_mut().take(3) {
                row[column] /= length;
            }
        }
    }
    matrix_to_euler(&matrix)
}

#[must_use]
pub fn billboard_rotation(current: [f32; 4], camera: [f32; 3], attributes: u32) -> [f32; 4] {
    if attributes & BILLBOARD_AXES == 0 {
        return current;
    }

    let matrix = dynamics::quaternion_rows(current, [0.0; 3]);
    let mut euler = matrix_to_euler(&matrix);
    if attributes & BILLBOARD_X != 0 {
        euler[0] = -camera[0];
    }
    if attributes & BILLBOARD_Y != 0 {
        euler[1] = camera[1];
    }
    if attributes & BILLBOARD_Z != 0 {
        euler[2] = -camera[2];
    }

    euler[1] += PI;
    dynamics::root_quaternion(euler)
}

#[must_use]
/// CVector::GetEuler 1EAC50 after its VU0 microprogram (vcallms 0x106):
/// asinf 121660 of [1][2], neg.s, precious_cosf
/// 1E8F70, `c.eq.s 0`, then fast_acosf 1E9B60 of each div.s quotient and the
/// mul.s sign tests (`c.lt.s` for z, `c.le.s` for y).
pub fn matrix_to_euler(matrix: &Matrix) -> [f32; 3] {
    use crate::fall_control::ee;
    use crate::particles::frame::fast_acos;
    // 1EAC64..1EAC90: the rows go through VU0 micro 0x106 (each column
    // normalised) and every read below is of that copy (sp+0x30).
    let normalized = crate::vu0::micro_normalize_columns(matrix);
    let matrix = &normalized;
    // 1EAC94..1EAC9C: asinf 121660 (__ieee754_asinf 11ED18) of the unclamped
    // [1][2], then neg.s. |x| > 1 gives (x-x)/(x-x), the +Fmax register word
    // 0x7FFFFFFF, negated to 0xFFFFFFFF; the port holds it as -f32::MAX
    // (`libm_trig::held`). What VU0 precious_cosf 1E8F70 returns for that
    // word is not modelled: `precious_sincos` refuses it and the port takes
    // cosine 0, the `c.eq.s` arm that leaves y and z at 0.
    let x = crate::libm_trig::held(ee::neg(crate::libm_trig::asinf(matrix[1][2])));
    let cosine_x = crate::head_look::precious_sincos(x).map_or(0.0, |[cosine, _]| cosine);
    if ee::eq(0.0, cosine_x) {
        return [x, 0.0, 0.0];
    }
    let mut z = fast_acos(ee::div(matrix[1][1], cosine_x));
    if ee::lt(ee::mul(ee::neg(cosine_x), matrix[1][0]), 0.0) {
        z = ee::neg(z);
    }
    let mut y = fast_acos(ee::div(matrix[2][2], cosine_x));
    if !ee::le(ee::mul(cosine_x, matrix[2][0]), 0.0) {
        y = ee::neg(y);
    }
    [x, y, z]
}

#[cfg(test)]
#[path = "../tests/unit/node_billboard/tests.rs"]
mod tests;
