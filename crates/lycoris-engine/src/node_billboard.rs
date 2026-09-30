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
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BillboardSource {
    pub node: u32,
    pub name: [u8; TRACK_NAME_BYTES],
    pub attributes: u32,
    pub authored_rotation: [f32; 4],
    pub compensation_parent: Option<(u32, [u8; TRACK_NAME_BYTES])>,
}

/// One post-`Run` local quaternion, published to every hierarchy consumer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BillboardRotation {
    pub node: u32,
    pub name: [u8; TRACK_NAME_BYTES],
    pub rotation: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct LiveBillboard {
    source: BillboardSource,
    rotation: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct CompensationParent {
    node: u32,
    name: [u8; TRACK_NAME_BYTES],
    rotation: [f32; 4],
}

/// Per-character billboard locals. Cloning an Actor checkpoints these values.
#[derive(Debug, Clone, Default, PartialEq)]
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

    pub fn rotations(&self) -> impl Iterator<Item = BillboardRotation> + '_ {
        self.compensation
            .iter()
            .map(|node| BillboardRotation {
                node: node.node,
                name: node.name,
                rotation: node.rotation,
            })
            .chain(self.nodes.iter().map(|node| BillboardRotation {
                node: node.source.node,
                name: node.source.name,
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

    pub fn run(&mut self, camera_world: &Matrix, pose: &ActorPose, overrides: &mut NodeOverrides) {
        if self.nodes.is_empty() {
            return;
        }
        for parent in &self.compensation {
            overrides.set_rotation(parent.node, parent.rotation);
        }
        let camera = camera_euler(camera_world);
        let pose_wrote = pose.sample_serial() != self.last_pose_sample;
        for node in &mut self.nodes {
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
pub fn matrix_to_euler(matrix: &Matrix) -> [f32; 3] {
    let x = -matrix[1][2].clamp(-1.0, 1.0).asin();
    let cosine_x = x.cos();
    if cosine_x == 0.0 {
        return [x, 0.0, 0.0];
    }
    let mut z = fast_acos(matrix[1][1] / cosine_x);
    if -cosine_x * matrix[1][0] < 0.0 {
        z = -z;
    }
    let mut y = fast_acos(matrix[2][2] / cosine_x);

    if matches!(
        (cosine_x * matrix[2][0]).partial_cmp(&0.0),
        Some(std::cmp::Ordering::Greater) | None
    ) {
        y = -y;
    }
    [x, y, z]
}

fn fast_acos(value: f32) -> f32 {
    if value >= 1.0 {
        0.0
    } else if value <= -1.0 {
        PI
    } else {
        value.acos()
    }
}

#[cfg(test)]
#[path = "../tests/unit/node_billboard/tests.rs"]
mod tests;
