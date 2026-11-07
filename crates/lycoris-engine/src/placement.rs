use lycoris_core::{DiskIndex, GameBuild};
use lycoris_formats::catalog::{self, Category};

#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Vector3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vector3 {
    pub const ZERO: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };
    pub fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }
    pub fn as_array(self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }

    pub fn plus(self, other: Self) -> Self {
        Self::new(self.x + other.x, self.y + other.y, self.z + other.z)
    }
    /// Bit patterns, for a digest. Signed zero is *not* normalised:
    /// `runtime-tests-audit.md` records bitwise equality assertions including
    /// `-0.0` rows, so a digest that folded them would hide a real difference.
    pub fn bits(self) -> [u32; 3] {
        [self.x.to_bits(), self.y.to_bits(), self.z.to_bits()]
    }
}

/// The posture the session publishes, in radians.
///
/// The engine keeps a quaternion on the character; this port publishes the
/// Euler triple the script writes and reads, because that is the form every
/// scripted rotate command supplies. Yaw is measured from `+Z` toward `+X` and
/// pitch is `atan2(-dy, ...)`, per the movement fixtures named in the module
/// docs. Roll is carried verbatim and never synthesised.
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Posture {
    pub pitch: f32,
    pub yaw: f32,
    pub roll: f32,
}

impl Posture {
    pub fn from_yaw(yaw: f32) -> Self {
        Self {
            pitch: 0.0,
            yaw,
            roll: 0.0,
        }
    }
    pub fn bits(self) -> [u32; 3] {
        [
            self.pitch.to_bits(),
            self.yaw.to_bits(),
            self.roll.to_bits(),
        ]
    }
}

/// One actor's placement in the world.
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Placement {
    pub position: Vector3,
    pub posture: Posture,
}

impl Placement {
    pub fn matrix(self) -> crate::dynamics::Matrix {
        crate::dynamics::root_matrix(
            [self.posture.pitch, self.posture.yaw, self.posture.roll],
            self.position.as_array(),
        )
    }

    /// The placement a world matrix stands for: its translation column and the
    /// Euler triple [`Placement::matrix`] would rebuild that rotation from.
    ///
    /// This is the port's own decomposition, not an engine routine: the engine
    /// keeps `[obj+0x90]` as a matrix and never converts it back, while this
    /// session publishes position plus an Euler triple. It is exact for every
    /// matrix `Placement::matrix` produces (the round trip is pinned by
    /// `the_placement_matrix_round_trips_through_its_euler_triple`), and a
    /// scaled or sheared input loses that scale, because [`Placement`] has
    /// nowhere to carry it.
    ///
    /// `root_matrix` composes `normalize(qz * (qx * qy))` with `qx` about
    /// `(-1, 0, 0)`, `qy` about `(0, -1, 0)` and `qz` about `(0, 0, 1)`, and
    /// `quaternion_rows` writes the **transposed** Hamilton form. Inverting
    /// that matrix:
    ///
    /// ```text
    /// pitch = atan2(-m[1][2], hypot(m[1][0], m[1][1]))
    /// yaw   = atan2(m[0][2], m[2][2])           cos(pitch) != 0
    /// roll  = atan2(-m[1][0], m[1][1])          cos(pitch) != 0
    /// yaw   = atan2(-m[2][0], m[0][0]), roll = 0   at the pole
    /// ```
    pub fn from_matrix(matrix: &crate::dynamics::Matrix) -> Self {
        let column = |index: usize| -> f32 {
            let lane = [matrix[0][index], matrix[1][index], matrix[2][index]];
            (lane[0] * lane[0] + lane[1] * lane[1] + lane[2] * lane[2]).sqrt()
        };
        // Unit-length columns, so a parent node's scale does not leak into the
        // angles. A zero column keeps its lane and the arm below answers 0.
        let scale = [column(0), column(1), column(2)];
        let at = |row: usize, col: usize| -> f32 {
            let length = scale[col];
            if length > 0.0 && length.is_finite() {
                matrix[row][col] / length
            } else {
                matrix[row][col]
            }
        };
        let cos_pitch = at(1, 0).hypot(at(1, 1));
        let pitch = (-at(1, 2)).atan2(cos_pitch);
        let (yaw, roll) = if cos_pitch > f32::EPSILON {
            (at(0, 2).atan2(at(2, 2)), (-at(1, 0)).atan2(at(1, 1)))
        } else {
            ((-at(2, 0)).atan2(at(0, 0)), 0.0)
        };
        Self {
            position: Vector3::new(matrix[0][3], matrix[1][3], matrix[2][3]),
            posture: Posture { pitch, yaw, roll },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AttachedTransform {
    /// `[obj+0x20]` / `[obj+0x30]`, in the attach node's frame.
    pub local: Placement,
    /// `[obj+0x90]`, the last world placement the fold published.
    pub world: Placement,
    /// Whether the fold has published a world for this record yet.
    pub resolved: bool,

    pub keep_world: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Attachment {
    CharacterBone {
        parent: super::actors::ActorId,
        bone: [u8; 16],

        transform: AttachedTransform,
    },

    BackgroundRoot {
        name: [u8; 16],
        transform: AttachedTransform,
    },
}

pub(crate) fn attach_local(
    existing: Option<Attachment>,
    placement: Placement,
    keep_world: bool,
) -> Placement {
    match existing {
        Some(
            Attachment::CharacterBone { transform, .. }
            | Attachment::BackgroundRoot { transform, .. },
        ) if !keep_world => transform.local,
        _ => placement,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CharacterFile {
    pub entity: u32,
    pub disk: DiskIndex,
    pub group: usize,
    pub category: Category,
    /// `id - bias`, the engine's own group-relative index.
    pub id_in_category: u32,
}

pub fn character_file(entity: u32, build: GameBuild) -> Option<CharacterFile> {
    let band = catalog::bands(build)
        .iter()
        .find(|band| (band.first_id..=band.last_id).contains(&entity))?;
    let id_in_category = entity.checked_sub(band.bias)?;
    Some(CharacterFile {
        entity,
        disk: DiskIndex(band.base.checked_add(id_in_category)?),
        group: band.group,
        category: band.category,
        id_in_category,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PositionSource {
    /// Code `4`: three float words follow and are the absolute position.
    Inline,
    /// Code `3`: a stand-position number.
    Stand,
    /// Codes `0` and `1`: a node of a character.
    CharacterNode,
    /// Code `2`: a node of the map background.
    BackgroundNode,
    /// A code outside the decoder's four arms.
    Unknown(u8),
}

impl PositionSource {
    pub const INLINE_SELECTOR: u8 = 4;

    pub fn from_selector(selector: u8) -> Self {
        match selector {
            4 => Self::Inline,
            3 => Self::Stand,
            0 | 1 => Self::CharacterNode,
            2 => Self::BackgroundNode,
            other => Self::Unknown(other),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Inline => "absolute vector",
            Self::Stand => "stand position",
            Self::CharacterNode => "a character's node",
            Self::BackgroundNode => "a background node",
            Self::Unknown(_) => "outside the decoder's four arms",
        }
    }
}

pub fn inline_vector(words: [u32; 3]) -> Vector3 {
    Vector3::new(
        f32::from_bits(words[0]),
        f32::from_bits(words[1]),
        f32::from_bits(words[2]),
    )
}

#[cfg(test)]
#[path = "../tests/unit/placement/tests.rs"]
mod tests;
