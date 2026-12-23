use crate::blend::BlendMode;
use lycoris_formats::fisp::SpriteRecord;
use std::io;

pub const PI: f32 = f32::from_bits(0x4049_0fdb);

/// Row-major, rows 0..2 the basis and row 3 the translation — the same layout
/// `lycoris_engine::particles::Matrix` uses.
pub type Matrix = [[f32; 4]; 4];

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// One particle's quad, in the frame the engine's own matrix puts it in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpriteQuad {
    /// Strip order: `(x0,y0) (x1,y0) (x0,y1) (x1,y1)`.
    pub corners: [[f32; 3]; 4],
    pub uvs: [[f32; 2]; 4],
    /// One colour per strip corner, 0..255, already modulated by the record's
    /// own RGBA and clamped at 255. Ordinary sprites repeat one colour; an IIP
    /// ribbon supplies its historical tail colour on corners 2 and 3.
    pub colours: [[f32; 4]; 4],
}

/// Camera-derived billboard axes: the view matrix's first two basis rows.
///
/// VU1 perturbs clip-space `x` and `y`, so the world-space equivalent of "the
/// sprite plane" is the view basis. A caller that already has the view matrix
/// passes it here rather than deriving axes twice.
pub fn billboard_axes(view: &Matrix) -> ([f32; 3], [f32; 3]) {
    (
        [view[0][0], view[1][0], view[2][0]],
        [view[0][1], view[1][1], view[2][1]],
    )
}

/// Build one quad.
///
/// `position` is the element's stored position already carried into draw space,
/// `rotation` is the element's `(theta, Sx, Sy)` quad, and `record` is the
/// sprite record its frame index selects.
pub fn quad(
    position: [f32; 3],
    rotation: [f32; 3],
    colour: [f32; 4],
    record: &SpriteRecord,
    right: [f32; 3],
    up: [f32; 3],
) -> SpriteQuad {
    let (theta, scale_x, scale_y) = (rotation[0], rotation[1], rotation[2]);
    // The engine's own polynomial pair, in the order the VU applies it.
    let (sin, cos) = (theta.sin(), theta.cos());
    let source = record.corners();
    let uvs = record.uvs();
    let mut corners = [[0.0f32; 3]; 4];
    for (index, corner) in source.iter().enumerate() {
        let cx = corner[0] * scale_x;
        let cy = corner[1] * scale_y;
        // R = [[cos, sin], [-sin, cos]]: the minus is on the lower left.
        let ox = cos * cx + sin * cy;
        let oy = -sin * cx + cos * cy;
        for lane in 0..3 {
            corners[index][lane] = position[lane] + ox * right[lane] + oy * up[lane];
        }
    }
    let mut modulated = [0.0f32; 4];
    for lane in 0..4 {
        modulated[lane] = (colour[lane] * record.rgba[lane]).min(255.0);
    }
    SpriteQuad {
        corners,
        uvs,
        colours: [modulated; 4],
    }
}

#[must_use]
pub fn quad_from_record(
    position: [f32; 3],
    rotation: [f32; 3],
    colour: [f32; 4],
    source: [[f32; 2]; 4],
    uvs: [[f32; 2]; 4],
    right: [f32; 3],
    up: [f32; 3],
) -> SpriteQuad {
    let (theta, scale_x, scale_y) = (rotation[0], rotation[1], rotation[2]);
    let (sin, cos) = (theta.sin(), theta.cos());
    let mut corners = [[0.0f32; 3]; 4];
    for (index, corner) in source.iter().enumerate() {
        let cx = corner[0] * scale_x;
        let cy = corner[1] * scale_y;
        // R = [[cos, sin], [-sin, cos]]: the minus is on the lower left.
        let ox = cos * cx + sin * cy;
        let oy = -sin * cx + cos * cy;
        for lane in 0..3 {
            corners[index][lane] = position[lane] + ox * right[lane] + oy * up[lane];
        }
    }
    SpriteQuad {
        corners,
        uvs,
        colours: [colour; 4],
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpriteState {
    /// PRE=1 PRIM, as the record's GIFtag carries it.
    pub prim: u16,

    pub alpha: u8,

    pub zmsk: bool,
    /// The sprite quad is drawn from both sides.
    ///
    /// **Also a stated reduction**: the GS has no two-sided register, and
    /// backface culling is a VU1 decision the same unread microprogram makes.
    /// It is set because the strip has no consistent winding once a negative
    /// scale mirrors it, which live savestate values do.
    pub two_sided: bool,
}

/// PRIM bits for particle sprites: TRISTRIP follows the VU corner order. Textured blended sprites
/// use TRISTRIP | TME | ABE (0x054).
pub mod prim {
    pub const TRISTRIP: u16 = 4;
    pub const TME: u16 = 1 << 4;
    pub const ABE: u16 = 1 << 6;
}

/// Convert a blend mode to ALPHA_1. Unknown modes are errors.
pub fn alpha_register(blend: BlendMode) -> u8 {
    match blend {
        BlendMode::Opaque | BlendMode::Alpha => 0x44,
        BlendMode::Add => 0x48,
        BlendMode::Subtract => 0x42,
        BlendMode::DestinationAdd => 0x49,
        BlendMode::Source => 0x88,
    }
}

impl SpriteState {
    pub fn new(blend: BlendMode) -> Self {
        let blended = blend != BlendMode::Opaque;
        Self {
            prim: prim::TRISTRIP | prim::TME | if blended { prim::ABE } else { 0 },
            alpha: alpha_register(blend),
            zmsk: blended,
            two_sided: true,
        }
    }
}

pub const KNOWN_LAYER: u8 = 1;
/// The bucket that layer resolves to.
pub const PARTICLE_BUCKET: u8 = 5;

pub fn bucket(layer: u8) -> io::Result<u8> {
    match layer {
        0 => Ok(1),
        KNOWN_LAYER => Ok(PARTICLE_BUCKET),
        2 => Ok(2),
        3 => Ok(3),
        other => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "particle layer {other} falls through to the engine's default bucket, which this port does not hold"
            ),
        )),
    }
}

/// One engine's whole submission: its quads, its GS state and its bucket.
#[derive(Debug, Clone, PartialEq)]
pub struct SpriteBatch {
    pub bucket: u8,
    pub state: SpriteState,
    pub quads: Vec<SpriteQuad>,
}

/// One live particle, as the engine publishes it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiveParticle {
    pub position: [f32; 3],
    /// `(theta, Sx, Sy)`.
    pub rotation: [f32; 3],
    pub colour: [f32; 4],
    /// The element's sprite-record index.
    pub record: usize,
}

impl SpriteBatch {
    pub fn from_engine(
        layer: u8,
        blend: BlendMode,
        sequence: &[SpriteRecord],
        particles: &[LiveParticle],
        right: [f32; 3],
        up: [f32; 3],
    ) -> io::Result<Self> {
        let bucket = bucket(layer)?;
        let mut quads = Vec::new();
        quads
            .try_reserve_exact(particles.len())
            .map_err(io::Error::other)?;
        for particle in particles {
            let record = sequence.get(particle.record).ok_or_else(|| {
                invalid(format!(
                    "sprite record {} is outside a {}-record sequence",
                    particle.record,
                    sequence.len()
                ))
            })?;
            quads.push(quad(
                particle.position,
                particle.rotation,
                particle.colour,
                record,
                right,
                up,
            ));
        }
        Ok(Self {
            bucket,
            state: SpriteState::new(blend),
            quads,
        })
    }
}

/// The node-billboard construction, with its three engine defects.
///
/// A particle engine parented to a billboarded node inherits this, so it lives
/// beside the sprite code rather than in a general transform module. Each
/// defect is switchable **only** so a test can show it is the defect that moves
/// the result; production always uses [`NodeBillboard::ENGINE`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeBillboard {
    pub to_euler_sign_from_m20: bool,

    pub dead_normalize: bool,

    pub make_matrix_ignores_flags: bool,
}

impl NodeBillboard {
    /// What the engine does. This is the only configuration a picture may use.
    pub const ENGINE: Self = Self {
        to_euler_sign_from_m20: true,
        dead_normalize: true,
        make_matrix_ignores_flags: true,
    };
    /// The defect-free construction, for differential tests only.
    pub const CORRECTED: Self = Self {
        to_euler_sign_from_m20: false,
        dead_normalize: false,
        make_matrix_ignores_flags: false,
    };

    pub fn to_euler(self, matrix: &Matrix) -> [f32; 3] {
        if self.dead_normalize {
            let _discarded = normalized_row(matrix[0]);
        }
        let sign_source = if self.to_euler_sign_from_m20 {
            matrix[2][0]
        } else {
            matrix[0][2]
        };
        let pitch = matrix[0][2].clamp(-1.0, 1.0).asin();
        let pitch = if sign_source < 0.0 { -pitch } else { pitch };
        [
            matrix[1][2].atan2(matrix[2][2]),
            pitch,
            matrix[0][1].atan2(matrix[0][0]),
        ]
    }

    pub fn apply(self, camera: [f32; 3], enabled: [bool; 3]) -> [f32; 3] {
        let mut euler = [0.0f32; 3];
        if enabled[0] {
            euler[0] = -camera[0];
        }
        if enabled[1] {
            euler[1] = camera[1];
        }
        if enabled[2] {
            euler[2] = -camera[2];
        }

        euler[1] += PI;
        euler
    }

    /// Whether the parent's rotation is applied on top of the billboard.
    /// `true` is the engine.
    pub fn parent_rotates_billboard(self) -> bool {
        self.make_matrix_ignores_flags
    }
}

fn normalized_row(row: [f32; 4]) -> [f32; 4] {
    let length = (row[0] * row[0] + row[1] * row[1] + row[2] * row[2] + row[3] * row[3]).sqrt();
    if length == 0.0 {
        return row;
    }
    [
        row[0] / length,
        row[1] / length,
        row[2] / length,
        row[3] / length,
    ]
}

/// A 2-D sprite's rectangle on the primitive plane, plus the mirror flags the
/// negative-scale swap implies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaneSprite {
    /// The rectangle, always with non-negative extent.
    pub rect: crate::overlay::PlaneRect,
    /// `[x, y]`: the axis was swapped because its scale is negative.
    pub mirrored: [bool; 2],
}

#[must_use]
pub fn scaled_extent(value: u16, scale: f32) -> i32 {
    if scale.abs() == 1.0 {
        return i32::from(value);
    }
    (f32::from(value) * scale.abs()) as i32
}

#[must_use]
pub fn plane_sprite(
    position: [i16; 2],
    origin: [u16; 2],
    size: [u16; 2],
    scale: [f32; 2],
) -> PlaneSprite {
    let mut low = [0i32; 2];
    let mut high = [0i32; 2];
    let mut mirrored = [false; 2];
    for axis in 0..2 {
        let extent = scaled_extent(size[axis], scale[axis]);
        let anchor = scaled_extent(origin[axis], scale[axis]);
        let a = i32::from(position[axis]) - anchor;
        let b = i32::from(position[axis]) + extent - anchor;
        mirrored[axis] = scale[axis] < 0.0;
        low[axis] = a.min(b);
        high[axis] = a.max(b);
    }
    PlaneSprite {
        rect: crate::overlay::PlaneRect {
            x: low[0],
            y: low[1],
            width: high[0] - low[0],
            height: high[1] - low[1],
        },
        mirrored,
    }
}

#[must_use]
pub fn sprite_uv_fixed(source_uv: [u16; 2], size: [u16; 2]) -> [[u32; 2]; 2] {
    let u0 = u32::from(source_uv[0]) << 4;
    let v0 = u32::from(source_uv[1]) << 4;
    let u1 = (u32::from(source_uv[0]) + u32::from(size[0])) << 4;
    let v1 = (u32::from(source_uv[1]) + u32::from(size[1])) << 4;
    [[u0, v0], [u1, v1]]
}

/// The same window in whole texels: `(u, v)`..`(u + w, v + h)`.
#[must_use]
pub fn sprite_uv_texels(source_uv: [u16; 2], size: [u16; 2]) -> [[u32; 2]; 2] {
    let fixed = sprite_uv_fixed(source_uv, size);
    [
        [fixed[0][0] >> 4, fixed[0][1] >> 4],
        [fixed[1][0] >> 4, fixed[1][1] >> 4],
    ]
}

pub fn page_uv(source_uv: [u16; 2], size: [u16; 2], dimensions: [u32; 2]) -> io::Result<[f32; 4]> {
    let [[u0, v0], [u1, v1]] = sprite_uv_texels(source_uv, size);
    if dimensions[0] == 0 || dimensions[1] == 0 {
        return Err(invalid("texture page has a zero dimension".to_owned()));
    }

    Ok([
        u0 as f32 / dimensions[0] as f32,
        v0 as f32 / dimensions[1] as f32,
        u1 as f32 / dimensions[0] as f32,
        v1 as f32 / dimensions[1] as f32,
    ])
}

pub const SPRITE_ALPHA_FIX: u8 = 0x80;

#[must_use]
pub fn sprite_alpha(byte_pair: Option<[u8; 2]>) -> crate::blend::GsAlpha {
    match byte_pair {
        Some([selectors, _fix]) => crate::blend::GsAlpha::from_raw(u32::from(selectors)),
        None => crate::overlay::fade_alpha(),
    }
}

/// The FIX byte the same pair carries.
#[must_use]
pub fn sprite_alpha_fix(byte_pair: Option<[u8; 2]>) -> u8 {
    match byte_pair {
        Some([_, fix]) => fix,
        None => SPRITE_ALPHA_FIX,
    }
}

fn mirror_texture(
    texture: Option<crate::overlay::TextureRef>,
    mirrored: [bool; 2],
) -> Option<crate::overlay::TextureRef> {
    texture.map(|mut texture| {
        if mirrored[0] {
            texture.uv.swap(0, 2);
        }
        if mirrored[1] {
            texture.uv.swap(1, 3);
        }
        texture
    })
}

fn mirror_corners(mut corners: [u32; 4], mirrored: [bool; 2]) -> [u32; 4] {
    if mirrored[0] {
        corners.swap(0, 1);
        corners.swap(2, 3);
    }
    if mirrored[1] {
        corners.swap(0, 2);
        corners.swap(1, 3);
    }
    corners
}

pub fn paf_item(
    primitive: &lycoris_formats::paf::Primitive,
    seed: u32,
    texture: Option<crate::overlay::TextureRef>,
    priority: u16,
    sequence: u32,
) -> io::Result<Option<crate::overlay::OverlayItem>> {
    if primitive.hidden(seed) {
        return Ok(None);
    }
    let (Some(position), Some(size)) = (primitive.position, primitive.size) else {
        return Ok(None);
    };
    if size[0] == 0 || size[1] == 0 {
        return Ok(None);
    }
    let origin = primitive.origin.unwrap_or([0, 0]);
    let scale = primitive.scale.unwrap_or([1.0, 1.0]);
    let placed = plane_sprite(position, origin, size, scale);
    let angle = primitive.angle.unwrap_or(0.0);
    let rotated = angle != 0.0;
    // A GS-scaled sprite with TEX1 MMAG linear is filtered by the GS itself;
    // carry it as a script sprite so the overlay honours that bit.
    // TEX1 is emitted only after the sprite's texture parameter (slot 12) is
    // set; without it the sprite inherits the GS filter, linear for the camp
    // watermark (PAF 5/514, x8, no slot 12). [inferred default]
    let filtered = primitive.bit_pair.map_or(true, |p| p[0] & 1 != 0) && scale != [1.0, 1.0];
    let script = rotated || filtered;
    let native_corners = primitive.colours.unwrap_or([0x8080_8080; 4]);
    let corners = if script {
        native_corners
    } else {
        mirror_corners(native_corners, placed.mirrored)
    };
    let alpha = sprite_alpha(primitive.byte_pair);
    if alpha.c == 2 {
        return Err(invalid(format!(
            "PAF sprite ALPHA selects FIX {:#04X} for C, which the overlay item cannot carry",
            sprite_alpha_fix(primitive.byte_pair)
        )));
    }
    let blend = if primitive.blended(seed) {
        BlendMode::classify_sprite(alpha)?
    } else {
        BlendMode::Opaque
    };
    let texture = primitive.textured(seed).then_some(texture).flatten();
    let texture = if script {
        texture
    } else {
        mirror_texture(texture, placed.mirrored)
    };
    let mut item = crate::overlay::plane_quad(placed.rect, corners, texture, priority, sequence);
    if script {
        let [cos, sin] = if rotated {
            lycoris_engine::head_look::precious_sincos(angle)?
        } else {
            [1.0, 0.0]
        };
        let extent = [
            scaled_extent(size[0], scale[0]) as f32,
            scaled_extent(size[1], scale[1]) as f32,
        ];
        let origin = [
            scaled_extent(origin[0], scale[0]) as f32,
            scaled_extent(origin[1], scale[1]) as f32,
        ];
        let points = std::array::from_fn(|index| {
            let edge = std::array::from_fn::<_, 2, _>(|axis| {
                let high = ((index >> axis) & 1 != 0) ^ placed.mirrored[axis];
                (if high { extent[axis] } else { 0.0 }) - origin[axis]
            });
            let [x, y] = edge;
            [
                f64::from(f32::from(position[0]) + (x * cos + y * sin).trunc()).to_bits(),
                f64::from(f32::from(position[1]) + (y * cos - x * sin).trunc()).to_bits(),
            ]
        });
        let page = primitive.page();
        item.kind = crate::overlay::OverlayKind::ScriptSprite {
            points,
            tfx: page.map_or(0, |p| p.tfx),
            tcc: page.map_or(1, |p| p.tcc),
            filter: primitive.bit_pair.map_or(u8::from(filtered), |p| p[0] & 3),
            alpha_fix: None,
            window: None,
        };
    }
    item.alpha = alpha;
    item.blend = blend;
    Ok(Some(item))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpriteG {
    /// The sprite's position (x, y).
    pub position: [i16; 2],
    /// The sprite's origin (x, y).
    pub origin: [u16; 2],
    /// The sprite's size (width, height).
    pub size: [u16; 2],
    /// The sprite's scale (x, y).
    pub scale: [f32; 2],

    pub corners: [u32; 4],

    pub attribute: u32,

    pub byte_pair: Option<[u8; 2]>,
}

impl SpriteG {
    pub fn item(
        &self,
        texture: Option<crate::overlay::TextureRef>,
        priority: u16,
        sequence: u32,
    ) -> io::Result<Option<crate::overlay::OverlayItem>> {
        use lycoris_formats::paf::{ATTRIBUTE_BLEND, ATTRIBUTE_HIDDEN, ATTRIBUTE_TEXTURE};
        if self.attribute & ATTRIBUTE_HIDDEN != 0 || self.size[0] == 0 || self.size[1] == 0 {
            return Ok(None);
        }
        let placed = plane_sprite(self.position, self.origin, self.size, self.scale);
        let alpha = sprite_alpha(self.byte_pair);
        if alpha.c == 2 {
            return Err(invalid(format!(
                "sprite ALPHA selects FIX {:#04X} for C, which the overlay item cannot carry",
                sprite_alpha_fix(self.byte_pair)
            )));
        }
        let blend = if self.attribute & ATTRIBUTE_BLEND != 0 {
            BlendMode::classify_sprite(alpha)?
        } else {
            BlendMode::Opaque
        };
        let texture = if self.attribute & ATTRIBUTE_TEXTURE != 0 {
            texture
        } else {
            None
        };
        let texture = mirror_texture(texture, placed.mirrored);
        let corners = mirror_corners(self.corners, placed.mirrored);
        let mut item =
            crate::overlay::plane_quad(placed.rect, corners, texture, priority, sequence);
        item.alpha = alpha;
        item.blend = blend;
        Ok(Some(item))
    }
}
