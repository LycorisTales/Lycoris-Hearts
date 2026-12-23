//! Tail (sword-trail) effects and character mosaics.
//! The paired-point ring belongs to the effect, independently of the actor's
//! motion controller. Draw vertices are kept: an invalid ring segment does
//! not replace the vertices last written.
use crate::{actors::ActorId, animation_colour::ColourObjectId};
use std::{io, sync::Arc};

mod textures;
pub use textures::{
    NamedTexture, TextureDatabaseLayout, TextureHandler, TextureOwner, TextureRegistry,
};

/// The mosaic's CLAMP MINU/MINV by level; any level above 2 takes 2.
/// REGION_REPEAT reads `coordinate & mask`.
pub const MOSAIC_TEXEL_MASKS: [u16; 3] = [0x1FD, 0x1F8, 0x3F0];

/// A character mosaic filter: a 16-segment fan (shape 0) or a rectangle
/// (shape 1), anchored on a character node.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CharacterMosaic {
    pub owner: ActorId,
    /// The id the command's settings and delete arms search.
    pub id: u16,
    /// The anchor node's name (all zero for the character's root object).
    pub node: [u8; 16],
    /// 0 for the fan, 1 for the rectangle.
    pub shape: u8,
    /// The mosaic level; the default is 2.
    pub level: u8,
    /// The pull from the node toward the camera eye (default 50).
    pub distance: f32,
    /// Half extents; zero until the script sets them.
    pub half: [f32; 2],
    /// Alpha is `128 * intensity`, blended unless 1 (default 1.0).
    pub intensity: f32,
    /// Starts at 2 with the filter hidden; each Run counts it down and shows
    /// the filter at zero, so the second Run is the first drawn.
    pub warmup: u8,
    /// The shared object-manager registration key, for paint ordering.
    pub registration: u64,
    /// Run's last placement (node + eye direction * distance).
    pub position: Option<[f32; 3]>,
    /// The anchor is [`TailAnchor::LONE_ROOT`]: the character's root object
    /// outside the model, whose world translation is its own.
    pub lone_root: bool,
}

impl CharacterMosaic {
    #[must_use]
    pub fn new(owner: ActorId, id: u16, node: [u8; 16], shape: u8, registration: u64) -> Self {
        Self {
            owner,
            id,
            node,
            shape,
            level: 2,
            distance: 50.0,
            half: [0.0; 2],
            intensity: 1.0,
            warmup: 2,
            registration,
            position: None,
            lone_root: false,
        }
    }

    pub fn set_level(&mut self, level: u8) {
        self.level = level.min(2);
    }

    #[must_use]
    pub fn draw(&self) -> Option<MosaicDraw> {
        (self.warmup == 0).then_some(())?;
        Some(MosaicDraw {
            owner: self.owner,
            id: self.id,
            registration: self.registration,
            position: self.position?,
            shape: self.shape,
            half: self.half,
            mask: MOSAIC_TEXEL_MASKS[usize::from(self.level.min(2))],
            intensity: self.intensity,
        })
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.owner.index));
        fold(self.owner.generation);
        fold(u32::from(self.id));
        for chunk in self.node.chunks_exact(4) {
            fold(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
        fold(u32::from(self.shape) | (u32::from(self.level) << 8) | (u32::from(self.warmup) << 16));
        fold(self.distance.to_bits());
        fold(self.half[0].to_bits());
        fold(self.half[1].to_bits());
        fold(self.intensity.to_bits());
        fold(self.registration as u32);
        fold((self.registration >> 32) as u32);
        match self.position {
            Some(position) => position.iter().for_each(|value| fold(value.to_bits())),
            None => fold(u32::MAX),
        }
    }
}

/// One drawable character mosaic, as render preparation emits it.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MosaicDraw {
    pub owner: ActorId,
    pub id: u16,
    pub registration: u64,
    pub position: [f32; 3],
    pub shape: u8,
    pub half: [f32; 2],
    pub mask: u16,
    pub intensity: f32,
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TailLimits {
    pub effects: usize,
    pub points_per_effect: usize,
    pub total_points: usize,
}
impl Default for TailLimits {
    fn default() -> Self {
        Self {
            effects: 1_024,
            points_per_effect: i16::MAX as usize,
            total_points: 262_144,
        }
    }
}

/// Immutable FIS selected by the global texture database. An absent
/// lookup is an untextured tail, rather than a placeholder texture.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TailTexture {
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub bytes: Arc<[u8]>,
    pub content_digest: String,
    pub fis_offset: usize,
    pub csa: u16,
    pub width: u32,
    pub height: u32,
    /// `bytes` are `width * height` GS-scale RGBA texels (alpha 0x80 opaque)
    /// rather than a FIS package.
    #[serde(default)]
    pub raw_rgba: bool,
    /// Coordinates outside the texture clamp to its edge instead of wrapping.
    #[serde(default)]
    pub clamp: bool,
}
impl TailTexture {
    pub fn retained_bytes(&self) -> usize {
        self.bytes.len() + self.content_digest.capacity()
    }
}

/// Bound SearchName result. Detaching the model releases its effect group;
/// names alone never rebind an old tail to a replacement model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TailAnchor {
    pub object: ColourObjectId,
    pub node: u32,
    pub name: [u8; 16],
}

impl TailAnchor {
    /// The character's root object when no category-3/type-0 node took it
    /// into the model: only that node type adopts it, so otherwise it stays a
    /// lone, unnamed object outside every hierarchy. Its identity can equal no
    /// model object's.
    pub const LONE_ROOT: Self = Self {
        object: ColourObjectId {
            tree_offset: usize::MAX,
            node: usize::MAX,
        },
        node: u32::MAX,
        name: [0; 16],
    };

    #[must_use]
    pub fn is_lone_root(&self) -> bool {
        *self == Self::LONE_ROOT
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TailParameters {
    pub width: u8,
    pub subdivisions: u8,
    pub colour: [u32; 2],
    pub transparent_mode: u8,
}
impl TailParameters {
    fn dimensions(self, limits: TailLimits) -> io::Result<(usize, usize)> {
        // Head and wrap arithmetic sign-extend a short. The strip size is
        // computed as width*length before a zero length is replaced; that zero
        // layout has no safe finite strip loop, and is not authored here.
        let width = usize::from(self.width);
        let subdivisions = usize::from(self.subdivisions);
        let segments = width * subdivisions;
        let points = (width + 1) * subdivisions;
        if subdivisions == 0 || segments < 2 || points < 4 {
            return Err(invalid(
                "tail dimensions do not describe a native bounded strip",
            ));
        }
        if points > limits.points_per_effect || points > i16::MAX as usize {
            return Err(invalid(
                "tail point ring exceeds its native short/budget bound",
            ));
        }
        if self.transparent_mode > 10 {
            return Err(invalid(
                "tail transparency mode is outside the native alpha table",
            ));
        }
        Ok((segments, points))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TailSettings {
    /// Command word bits 26..27.
    pub delete_when_invisible: Option<bool>,
    /// The object's fog switch, command word bits 28..29.
    pub fog: Option<bool>,
    /// The object's forced-transparent flag (0x1000), command word bits
    /// 30..31. This is not no-draw.
    pub forced_transparent: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TailFrame {
    pub root: [f32; 3],
    pub points: [[f32; 3]; 2],
    /// Anchor A's hierarchy visibility if its flag 0x20 is set, otherwise zero.
    pub visibility: f32,
    pub halted: bool,
    /// The character has an SSF model handler, independent of its collision.
    pub model_present: bool,
    pub owner_no_render: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TailVertex {
    pub position: [f32; 3],
    pub uv: [f32; 2],
    /// 0..255 colour words; GS colour neutrality is 128.
    pub rgba: [u8; 4],
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TailDraw {
    pub owner: ActorId,
    pub serial: u64,
    pub id: u16,
    pub vertices: Vec<TailVertex>,
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub texture: Option<Arc<TailTexture>>,
    pub transparent_mode: u8,
    pub fog: bool,
    pub forced_transparent: bool,
    pub alpha: f32,
    pub sphere: [f32; 4],
    /// The depth test always passes: the strip shows through scenery.
    #[serde(default)]
    pub depth_always: bool,
    /// Writes depth even in a transparent mode.
    #[serde(default)]
    pub depth_write: bool,
    /// Keeps the frame's alpha byte: only colour is written.
    #[serde(default)]
    pub alpha_masked: bool,
    /// Per vertex, the world point whose place on screen the vertex samples
    /// the frame on display at. Empty unless the strip's texture is that frame.
    #[serde(default)]
    pub samples: Vec<[f32; 3]>,
    /// The samples read the frame being drawn, as it stands before the
    /// screen-texture objects, instead of the frame on display.
    #[serde(default)]
    pub drawing_frame: bool,
}
impl TailDraw {
    pub fn retained_bytes(&self) -> usize {
        self.vertices.capacity() * std::mem::size_of::<TailVertex>()
            + self.samples.capacity() * std::mem::size_of::<[f32; 3]>()
            + self
                .texture
                .as_ref()
                .map_or(0, |texture| texture.retained_bytes())
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.owner.index));
        fold(self.owner.generation);
        fold(self.serial as u32);
        fold((self.serial >> 32) as u32);
        fold(u32::from(self.id));
        fold(u32::from(self.transparent_mode));
        fold(u32::from(self.fog));
        fold(u32::from(self.forced_transparent));
        fold(self.alpha.to_bits());
        for value in self.sphere {
            fold(value.to_bits());
        }
        if self.depth_always || self.depth_write || self.alpha_masked {
            fold(
                u32::from(self.depth_always)
                    | u32::from(self.depth_write) << 1
                    | u32::from(self.alpha_masked) << 2,
            );
        }
        fold_texture(self.texture.as_deref(), fold);
        fold(self.vertices.len() as u32);
        for vertex in &self.vertices {
            fold_vertex(*vertex, fold);
        }
        if !self.samples.is_empty() {
            fold(self.samples.len() as u32);
            for value in self.samples.iter().flatten() {
                fold(value.to_bits());
            }
            if self.drawing_frame {
                fold(1);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct TailHistory {
    centre: [f32; 3],
    points: Vec<[[f32; 3]; 2]>,
    valid: Vec<bool>,
    head: usize,
    live_count: u16,
    subdivisions: usize,
}
impl TailHistory {
    fn initialize(&mut self, root: [f32; 3], points: [[f32; 3]; 2]) {
        self.centre = root;
        self.points.fill(points.map(|point| subtract(point, root)));
        self.valid.fill(false);
        // Initialization deliberately preserves `head` and `live_count`.
    }
    fn set_centre(&mut self, root: [f32; 3]) {
        let delta = subtract(self.centre, root);
        if delta == [0.0; 3] {
            return;
        }
        self.centre = root; // Stored before translating every pair.
        for pair in &mut self.points {
            for point in pair {
                *point = add(*point, delta);
            }
        }
    }
    fn add(&mut self, points: [[f32; 3]; 2], active: bool) {
        // The outgoing-valid test is head-4, not subdivisions or width.
        let outgoing = (self.head + self.points.len() - 4) % self.points.len();
        let first_live = !self.valid[outgoing] && active && self.live_count == 0;
        match (self.valid[outgoing], active) {
            (true, false) => self.live_count = self.live_count.wrapping_sub(1),
            (false, true) => self.live_count = self.live_count.wrapping_add(1),
            _ => {}
        }
        for _ in 0..self.subdivisions {
            self.head = (self.head + self.points.len() - 1) % self.points.len();
            self.valid[self.head] = active && !first_live;
        }
        self.points[self.head] = points.map(|point| subtract(point, self.centre));
        if self.live_count == 0 {
            return;
        }
        // Four .01-spaced keys are built independently for both edges, then
        // the first two intervals are filled. Each key's incoming/outgoing
        // tangent uses its neighbouring two-key span.
        for edge in 0..2 {
            let keys = std::array::from_fn(|key| {
                self.points[(self.head + key * self.subdivisions) % self.points.len()][edge]
            });
            let tangents = native_tangents(keys);
            let step = f32::from_bits(0x3c23_d70a) / self.subdivisions as f32;
            let mut time = 0.0f32;
            let mut index = self.head;
            for _ in 0..2 {
                index = (index + 1) % self.points.len();
                time += step;
                for _ in 1..self.subdivisions {
                    self.points[index][edge] = sample_hermite(keys, tangents, time);
                    index = (index + 1) % self.points.len();
                    time += step;
                }
            }
        }
    }
}

/// Four Hermite keys fitted with the vector Hermite controller's no-pivot
/// tangent inverse. Its small-pivot floor matters for .01-spaced keys, so a
/// generic Catmull-Rom interpolation is not equivalent.
fn native_tangents(points: [[f32; 3]; 4]) -> [[f32; 3]; 4] {
    let times = [
        0.0,
        f32::from_bits(0x3c23_d70a),
        f32::from_bits(0x3c23_d70a) + f32::from_bits(0x3c23_d70a),
        (f32::from_bits(0x3c23_d70a) + f32::from_bits(0x3c23_d70a)) + f32::from_bits(0x3c23_d70a),
    ];
    std::array::from_fn(|key| {
        let indices = if key == 0 {
            [0, 1, 2]
        } else if key == 3 {
            [1, 2, 3]
        } else {
            [key - 1, key, key + 1]
        };
        let mut inverse = indices.map(|i| [times[i] * times[i], times[i], 1.0]);
        let epsilon = f32::from_bits(0x3727_c5ac);
        for pivot in 0..3 {
            let divisor = if inverse[pivot][pivot] >= 0.0 {
                inverse[pivot][pivot].max(epsilon)
            } else {
                inverse[pivot][pivot].min(-epsilon)
            };
            for value in &mut inverse[pivot] {
                *value /= divisor;
            }
            inverse[pivot][pivot] = 1.0 / divisor;
            for row in 0..3 {
                if row == pivot {
                    continue;
                }
                let value = inverse[row][pivot];
                let pivot_values = inverse[pivot];
                for (column, entry) in inverse[row].iter_mut().enumerate() {
                    *entry = if column == pivot {
                        -value / divisor
                    } else {
                        *entry - value * pivot_values[column]
                    };
                }
            }
        }
        let span = times[indices[2]] - times[indices[0]];
        let span = if key == 0 {
            times[1] - times[0]
        } else if key == 3 {
            times[3] - times[2]
        } else {
            span
        };
        std::array::from_fn(|lane| {
            let values = indices.map(|i| points[i][lane]);
            let quadratic =
                (inverse[0][0] * values[0] + inverse[0][1] * values[1]) + inverse[0][2] * values[2];
            let linear =
                (inverse[1][0] * values[0] + inverse[1][1] * values[1]) + inverse[1][2] * values[2];
            span * (linear + (2.0 * quadratic) * times[key])
        })
    })
}
fn sample_hermite(points: [[f32; 3]; 4], tangents: [[f32; 3]; 4], time: f32) -> [f32; 3] {
    let step = f32::from_bits(0x3c23_d70a);
    let times = [0.0, step, step + step, (step + step) + step];
    let key = if time < times[1] {
        0
    } else if time < times[2] {
        1
    } else {
        2
    };
    use crate::fall_control::ee;
    let s = ee::div(
        ee::sub(time, times[key]),
        ee::sub(times[key + 1], times[key]),
    );
    let c = crate::camera_runtime::hermite_coefficients(s);
    std::array::from_fn(|lane| {
        crate::camera_runtime::hermite_lane(
            c,
            [
                points[key][lane],
                points[key + 1][lane],
                tangents[key][lane],
                tangents[key + 1][lane],
            ],
            true,
        )
    })
}
fn subtract(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}
fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + b[i])
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TailEffect {
    pub owner: ActorId,
    pub serial: u64,
    pub id: u16,
    pub anchors: [TailAnchor; 2],
    pub parameters: TailParameters,
    #[serde_as(as = "Option<crate::snapshot::Shared>")]
    pub texture: Option<Arc<TailTexture>>,
    pub delete_when_invisible: bool,
    pub fog: bool,
    pub forced_transparent: bool,
    history: TailHistory,
    root: [f32; 3],
    alpha: f32,
    no_points: bool,
    no_draw: bool,
    vertices: Vec<TailVertex>,
}
impl TailEffect {
    #[expect(
        clippy::too_many_arguments,
        reason = "Keeps native tail creation operands and the source admission limits together."
    )]
    fn new(
        owner: ActorId,
        serial: u64,
        id: u16,
        anchors: [TailAnchor; 2],
        parameters: TailParameters,
        texture: Option<Arc<TailTexture>>,
        frame: TailFrame,
        limits: TailLimits,
    ) -> io::Result<Self> {
        let (segments, points) = parameters.dimensions(limits)?;
        if let Some(texture) = texture.as_ref()
            && (texture.width == 0 || texture.height == 0)
        {
            return Err(invalid("tail texture has zero dimensions"));
        }
        let mut history = TailHistory {
            centre: frame.root,
            points: vec![[[0.0; 3]; 2]; points],
            valid: vec![false; points],
            head: 0,
            live_count: 0,
            subdivisions: usize::from(parameters.subdivisions),
        };
        history.initialize(frame.root, frame.points);
        history.add(frame.points, true); // Creation seeds one pair.
        let mut vertices = Vec::with_capacity((segments - 1) * 4);
        let mut current_uv = texture.as_ref().map_or([0.0; 2], |texture| {
            [
                (0x800 / texture.width) as f32 / 4096.0,
                (0x800 / texture.height) as f32 / 4096.0,
            ]
        });
        for remaining in (1..segments).rev() {
            let next_uv = texture.as_ref().map_or([0.0; 2], |texture| {
                let x = texture.width - (remaining as u32 * texture.width / segments as u32);
                [
                    ((x * 4096 + 0x800) / texture.width) as f32 / 4096.0,
                    ((texture.height * 4096 + 0x800) / texture.height) as f32 / 4096.0,
                ]
            });
            let alpha = [
                ((remaining + 1) * 160 / segments) as u8,
                (remaining * 160 / segments) as u8,
            ];
            for (edge, old) in [(0, true), (1, true), (0, false), (1, false)] {
                let colour = parameters.colour[edge].to_le_bytes();
                let u = if old { current_uv[0] } else { next_uv[0] };
                let v = if edge == 0 { current_uv[1] } else { next_uv[1] };
                vertices.push(TailVertex {
                    position: [0.0, 0.0, 1.0],
                    uv: [u, v],
                    rgba: [colour[0], colour[1], colour[2], alpha[usize::from(!old)]],
                });
            }
            current_uv[0] = next_uv[0];
        }
        Ok(Self {
            owner,
            serial,
            id,
            anchors,
            parameters,
            texture,
            delete_when_invisible: false,
            fog: true,
            forced_transparent: true,
            history,
            root: frame.root,
            alpha: 1.0,
            no_points: true,
            no_draw: false,
            vertices,
        })
    }
    pub fn point_count(&self) -> usize {
        self.history.points.len()
    }
    pub fn live_count(&self) -> u16 {
        self.history.live_count
    }
    pub fn head(&self) -> usize {
        self.history.head
    }
    pub fn clear(&mut self, frame: TailFrame) {
        self.root = frame.root;
        self.history.initialize(frame.root, frame.points);
        self.add_points(frame.points, true, frame.root);
    }
    fn add_points(&mut self, points: [[f32; 3]; 2], active: bool, root: [f32; 3]) {
        self.root = root;
        self.no_points = self.history.live_count == 0;
        if !self.no_points {
            self.history.set_centre(root);
        }
        self.history.add(points, active);
    }
    /// Returns true exactly when the effect asks to be deleted.
    pub fn run(&mut self, frame: TailFrame, paused: bool) -> bool {
        if paused {
            return false;
        }
        if !frame.halted {
            let active = frame.visibility > 0.0;
            if active || self.history.live_count != 0 {
                self.add_points(frame.points, active, frame.root);
                self.alpha = frame.visibility;
            }
            if self.delete_when_invisible && frame.visibility < f32::from_bits(0x3a83_126f) {
                return true;
            }
        }
        self.no_draw = !frame.model_present || frame.owner_no_render;
        false
    }
    pub fn set_settings(&mut self, settings: TailSettings) {
        if let Some(value) = settings.delete_when_invisible {
            self.delete_when_invisible = value;
        }
        if let Some(value) = settings.fog {
            self.fog = value;
        }
        if let Some(value) = settings.forced_transparent {
            self.forced_transparent = value;
        }
    }
    pub fn draw(&mut self) -> Option<TailDraw> {
        if self.no_points || self.no_draw || self.history.live_count == 0 {
            return None;
        }
        for (segment, vertices) in self.vertices.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let current = (self.history.head + segment) % self.history.points.len();
            let next = (current + 1) % self.history.points.len();
            if self.history.valid[current] && self.history.valid[next] {
                let positions = [
                    self.history.points[current][0],
                    self.history.points[current][1],
                    self.history.points[next][0],
                    self.history.points[next][1],
                ];
                for (vertex, point) in vertices.iter_mut().zip(positions) {
                    vertex.position = point;
                }
            }
        }
        let mut vertices = self.vertices.clone();
        for vertex in &mut vertices {
            vertex.position = add(vertex.position, self.root);
        }
        Some(TailDraw {
            owner: self.owner,
            serial: self.serial,
            id: self.id,
            vertices,
            texture: self.texture.clone(),
            transparent_mode: self.parameters.transparent_mode,
            fog: self.fog,
            forced_transparent: self.forced_transparent,
            alpha: self.alpha,
            sphere: [
                self.root[0],
                self.root[1],
                self.root[2],
                f32::from(self.parameters.width) * 100.0,
            ],
            depth_always: false,
            depth_write: false,
            alpha_masked: false,
            samples: Vec::new(),
            drawing_frame: false,
        })
    }
    fn retained_bytes(&self) -> usize {
        self.history.points.capacity() * std::mem::size_of::<[[f32; 3]; 2]>()
            + self.history.valid.capacity()
            + self.vertices.capacity() * std::mem::size_of::<TailVertex>()
            + self
                .texture
                .as_ref()
                .map_or(0, |texture| texture.retained_bytes())
    }
    fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.owner.index));
        fold(self.owner.generation);
        fold(self.serial as u32);
        fold((self.serial >> 32) as u32);
        fold(u32::from(self.id));
        for anchor in self.anchors {
            fold(anchor.object.tree_offset as u32);
            fold(anchor.object.node as u32);
            fold(anchor.node);
            for bytes in anchor.name.as_chunks::<4>().0 {
                fold(u32::from_le_bytes(*bytes));
            }
        }
        fold(u32::from(self.parameters.width));
        fold(u32::from(self.parameters.subdivisions));
        for colour in self.parameters.colour {
            fold(colour);
        }
        fold(u32::from(self.parameters.transparent_mode));
        fold_texture(self.texture.as_deref(), fold);
        for value in [
            self.delete_when_invisible,
            self.fog,
            self.forced_transparent,
            self.no_points,
            self.no_draw,
        ] {
            fold(u32::from(value));
        }
        for point in [self.root, self.history.centre] {
            for value in point {
                fold(value.to_bits());
            }
        }
        fold(self.alpha.to_bits());
        fold(self.history.head as u32);
        fold(u32::from(self.history.live_count));
        fold(self.history.points.len() as u32);
        for (pair, valid) in self.history.points.iter().zip(&self.history.valid) {
            for point in pair {
                for value in point {
                    fold(value.to_bits());
                }
            }
            fold(u32::from(*valid));
        }
        for vertex in &self.vertices {
            fold_vertex(*vertex, fold);
        }
    }
}
fn fold_texture(texture: Option<&TailTexture>, fold: &mut impl FnMut(u32)) {
    fold(u32::from(texture.is_some()));
    if let Some(texture) = texture {
        fold(texture.fis_offset as u32);
        fold(u32::from(texture.csa));
        fold(texture.width);
        fold(texture.height);
        fold(texture.content_digest.len() as u32);
        for byte in texture.content_digest.bytes() {
            fold(u32::from(byte));
        }
    }
}
fn fold_vertex(vertex: TailVertex, fold: &mut impl FnMut(u32)) {
    for value in vertex.position {
        fold(value.to_bits());
    }
    for value in vertex.uv {
        fold(value.to_bits());
    }
    fold(u32::from_le_bytes(vertex.rgba));
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TailStore {
    effects: Vec<TailEffect>,
    next_serial: u64,
}
impl TailStore {
    pub fn effects(&self) -> &[TailEffect] {
        &self.effects
    }
    pub fn effects_mut(&mut self) -> &mut [TailEffect] {
        &mut self.effects
    }
    pub(crate) fn next_creation_serial(&self) -> u64 {
        self.next_serial
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "Keeps native tail creation operands and the source admission limits together."
    )]
    pub fn create(
        &mut self,
        owner: ActorId,
        id: u16,
        anchors: [TailAnchor; 2],
        parameters: TailParameters,
        texture: Option<Arc<TailTexture>>,
        frame: TailFrame,
        limits: TailLimits,
    ) -> io::Result<bool> {
        // Both anchors on the same node object create no tail.
        if anchors[0].object == anchors[1].object {
            return Ok(false);
        }
        let (_, points) = parameters.dimensions(limits)?;
        if self.effects.len() >= limits.effects
            || self
                .effects
                .iter()
                .map(TailEffect::point_count)
                .sum::<usize>()
                + points
                > limits.total_points
        {
            return Err(invalid(
                "native tail effect allocation exceeds its host budget",
            ));
        }
        let serial = self.next_serial;
        let effect = TailEffect::new(
            owner, serial, id, anchors, parameters, texture, frame, limits,
        )?;
        let next_serial = self
            .next_serial
            .checked_add(1)
            .ok_or_else(|| invalid("tail creation serial overflow"))?;
        self.effects.try_reserve(1).map_err(io::Error::other)?;
        self.effects.push(effect);
        self.next_serial = next_serial;
        Ok(true)
    }
    /// Search first result repeatedly: all same-kind/same-id objects are
    /// deleted, preserving the creation order of surviving group members.
    pub fn delete(&mut self, owner: ActorId, id: u16) {
        self.effects
            .retain(|effect| effect.owner != owner || effect.id != id);
    }
    pub fn release(&mut self, owner: ActorId) {
        self.effects.retain(|effect| effect.owner != owner);
    }
    pub fn set_settings(&mut self, owner: ActorId, id: u16, settings: TailSettings) {
        for effect in self
            .effects
            .iter_mut()
            .filter(|effect| effect.owner == owner && effect.id == id)
        {
            effect.set_settings(settings);
        }
    }
    pub fn remove_serial(&mut self, serial: u64) {
        self.effects.retain(|effect| effect.serial != serial);
    }
    pub fn retained_bytes(&self) -> usize {
        self.effects.capacity() * std::mem::size_of::<TailEffect>()
            + self
                .effects
                .iter()
                .map(TailEffect::retained_bytes)
                .sum::<usize>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.next_serial as u32);
        fold((self.next_serial >> 32) as u32);
        fold(self.effects.len() as u32);
        for effect in &self.effects {
            effect.fold_digest(fold);
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/tail_effects.rs"]
mod tests;
