use crate::blend::{BlendMode, GsAlpha};
use lycoris_formats::fis::{AlphaScale, RgbaImage};
use std::{io, sync::Arc};

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn unsupported(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message.into())
}

// ------------------------------------------------------ the primitive plane --

pub const PLANE_WIDTH: u32 = 640;
/// The plane's height. `+0x106` is three quarters of `+0x104`, so the plane is
/// 640x480 and its aspect is 4:3.
pub const PLANE_HEIGHT: u32 = 480;

pub const DISPLAY_BUFFER: [u32; 2] = [640, 448];

pub const AA_SIZE: [u32; 2] = [576, 416];

pub const PRIM_DEPTH_BASE: u32 = 0x00FF_FFFF;

pub mod priority {

    pub const SCRIPT_SPRITE: u16 = 100;

    pub const NAME_PLATE: u16 = 97;

    pub const NAME_TEXT: u16 = 95;

    pub const TALK_BALLOON: u16 = 55;

    pub const DIALOGUE_SHADOW: u16 = 51;

    pub const DIALOGUE_TEXT: u16 = 50;

    pub const TALK_CURSOR: u16 = 50;

    pub const COLOUR_FADE: u16 = 10;

    pub const SCREEN_ADJUST: u16 = 9;

    pub const PAUSE_DIM: u16 = 5;

    pub const OBI_BAND: u16 = 200;
}

pub const OBI_CAMERA_HALF_HEIGHT: f64 = 224.0;

pub const OBI_BAR_REST_Y: f64 = 224.0;

pub const OBI_BAR_HEIGHT: f64 = 40.0;

pub const OBI_BAR_INNER_OFFSET: f64 = 32.0;

pub const OBI_RAMP_FULL: f64 = 8.0;

#[must_use]
pub fn obi_band_rows(ramp: f32) -> f64 {
    let progress = (f64::from(ramp) / OBI_RAMP_FULL).clamp(0.0, 1.0);
    let node = OBI_BAR_REST_Y + OBI_BAR_HEIGHT - OBI_BAR_HEIGHT * progress;
    let inner_edge = node - OBI_BAR_INNER_OFFSET;
    let units = (OBI_CAMERA_HALF_HEIGHT - inner_edge).max(0.0);
    units * crate::obi_mesh::camera::draw_scale()[1]
}

/// The same band as a height in **plane** units, which is what an
/// [`OverlayItem`] rectangle is measured in: the 480-unit plane covers the
/// 416-row target (`Placement::draw_target`).
#[must_use]
pub fn obi_band_plane_height(ramp: f32) -> f64 {
    obi_band_rows(ramp) * f64::from(PLANE_HEIGHT) / f64::from(AA_SIZE[1])
}

#[must_use]
pub fn obi_fallback_bars(ramp: f32, colour: u32, first_sequence: u32) -> Vec<OverlayItem> {
    let height = obi_band_plane_height(ramp);
    if height <= 0.0 {
        return Vec::new();
    }
    let half_height = f64::from(PLANE_HEIGHT) / 2.0;
    let width = f64::from(PLANE_WIDTH);
    let left = -width / 2.0;
    [-half_height, half_height - height]
        .into_iter()
        .enumerate()
        .map(|(index, top)| OverlayItem {
            reach: Reach::Band {
                at_frame_edge: true,
            },
            helper_priority: None,
            kind: OverlayKind::ObiBand,
            priority: priority::OBI_BAND,
            sequence: first_sequence + index as u32,
            space: Space::Plane,
            rect: [left, top, width, height],
            corners: [colour; 4],
            texture: None,
            alpha: fade_alpha(),
            blend: BlendMode::Alpha,
            scale: ColourScale::Direct255,
            note: Some(
                "obi band stand-in: letterbox's bars are the mesh nodes of entity 4014 posed by Run; the package could not be read, so this is a flat rectangle at that placement and the colour is the caller's",
            ),
        })
        .collect()
}

pub const FADE_RECT: PlaneRect = PlaneRect {
    x: -((PLANE_WIDTH as i32) / 2),
    y: -((PLANE_HEIGHT as i32) / 2),
    width: PLANE_WIDTH as i32,
    height: ((PLANE_HEIGHT as i32) + 1) & !1,
};

pub const FADE_ALPHA_REGISTER: u8 = 0x43;

pub const FADE_ALPHA_DATA: u64 = 0x0000_0080_0000_0044;

pub const FADE_PRIM: u16 = 0x24C;

pub const CORNER_ORDER: [&str; 4] = ["top_left", "top_right", "bottom_left", "bottom_right"];

/// A rectangle in primitive-plane units, relative to the plane centre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaneRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Half-open rectangle in output pixels, with row zero at the top. Pixel (i, j) covers [i, i+1) by
/// [j, j+1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PixelRect {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl PixelRect {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !(self.x1 > self.x0 && self.y1 > self.y0)
    }
    /// The half-open row/column span this quad covers on a `width x height`
    /// raster, or `None` when it misses it — `_quad_span`'s own bounds.
    #[must_use]
    pub fn span(&self, width: u32, height: u32) -> Option<[u32; 4]> {
        if self.is_empty() {
            return None;
        }
        let clamp = |value: f64, limit: u32| value.clamp(0.0, f64::from(limit)) as u32;
        let c0 = clamp(self.x0.floor(), width);
        let c1 = clamp(self.x1.ceil(), width);
        let r0 = clamp(self.y0.floor(), height);
        let r1 = clamp(self.y1.ceil(), height);
        (c1 > c0 && r1 > r0).then_some([r0, r1, c0, c1])
    }
}

/// An integer pixel box, as the presentation policy computes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelBox {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// A display aspect as an exact ratio; no float aspect is stored, so the
/// integer box arithmetic below cannot drift.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Aspect {
    pub numerator: u32,
    pub denominator: u32,
}

impl Aspect {
    pub const WIDE: Self = Self {
        numerator: 16,
        denominator: 9,
    };
    /// The 4:3 display aspect, and the primitive plane's own aspect.
    pub const NARROW: Self = Self {
        numerator: 4,
        denominator: 3,
    };
    #[must_use]
    pub fn is_valid(self) -> bool {
        self.numerator != 0 && self.denominator != 0
    }
}

/// `round(a / b)` half away from zero, for non-negative integers.
const fn round_div(a: u64, b: u64) -> u64 {
    match (a + b / 2).checked_div(b) {
        Some(value) => value,
        None => 0,
    }
}

/// The largest `aspect` box centred in `canvas`, and the largest 4:3 plane box
/// centred in that.
///
/// The frame box is `lycoris_camera.frame_viewport`: the engine never widens
/// its field — it renders one 576x416 buffer and blits it into a fixed 640x448
/// display window — so a viewer letterboxes by *restricting the drawing
/// rectangle*, and the remainder is a bar rather than more world. The plane box
/// is `lycoris_text.plane_box`: `rasterise` applies no aspect correction, so
/// handing the 2-D plane a 16:9 rectangle stretches every glyph by 4/3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    pub canvas: [u32; 2],
    pub frame: PixelBox,
    pub plane: PixelBox,
}

impl Placement {
    /// Compute both boxes. A zero canvas or a degenerate aspect is refused.
    pub fn new(canvas: [u32; 2], aspect: Aspect) -> io::Result<Self> {
        if canvas[0] == 0 || canvas[1] == 0 {
            return Err(invalid("overlay canvas has a zero dimension"));
        }
        if !aspect.is_valid() {
            return Err(invalid("overlay presentation aspect has a zero term"));
        }
        let (width, height) = (u64::from(canvas[0]), u64::from(canvas[1]));
        let (an, ad) = (u64::from(aspect.numerator), u64::from(aspect.denominator));
        let (mut frame_width, mut frame_height) = (width, round_div(width * ad, an));
        if frame_height > height {
            frame_height = height;
            frame_width = round_div(height * an, ad);
        }
        let frame_width = frame_width.clamp(1, width);
        let frame_height = frame_height.clamp(1, height);
        let frame = PixelBox {
            x: ((width - frame_width) / 2) as i32,
            y: ((height - frame_height) / 2) as i32,
            width: frame_width as i32,
            height: frame_height as i32,
        };
        // plane_box: the largest 4:3 rectangle centred in the frame.
        let plane_width = frame_width.min(round_div(
            frame_height * u64::from(PLANE_WIDTH),
            u64::from(PLANE_HEIGHT),
        ));
        let plane_width = plane_width.max(1);
        let plane_height = frame_height.min(round_div(
            plane_width * u64::from(PLANE_HEIGHT),
            u64::from(PLANE_WIDTH),
        ));
        let plane_height = plane_height.max(1);
        let plane = PixelBox {
            x: frame.x + ((frame_width - plane_width) / 2) as i32,
            y: frame.y + ((frame_height - plane_height) / 2) as i32,
            width: plane_width as i32,
            height: plane_height as i32,
        };
        Ok(Self {
            canvas,
            frame,
            plane,
        })
    }

    /// A `frame`-sized target whose plane is the `plane`-sized box centred
    /// in it (clamped to it): a host menu page under Fit to window, laid out
    /// in the composed frame while its fills and tiled art reach the
    /// target's edges. Equal to [`Self::draw_target`] when the sizes agree.
    pub fn centred_plane(frame: [u32; 2], plane: [u32; 2]) -> io::Result<Self> {
        let mut placement = Self::draw_target(frame)?;
        if plane[0] == 0 || plane[1] == 0 {
            return Err(invalid("overlay plane has a zero dimension"));
        }
        let width = plane[0].min(frame[0]);
        let height = plane[1].min(frame[1]);
        placement.plane = PixelBox {
            x: ((frame[0] - width) / 2) as i32,
            y: ((frame[1] - height) / 2) as i32,
            width: width as i32,
            height: height as i32,
        };
        Ok(placement)
    }

    pub fn draw_target(canvas: [u32; 2]) -> io::Result<Self> {
        if canvas[0] == 0 || canvas[1] == 0 {
            return Err(invalid("overlay canvas has a zero dimension"));
        }
        let box_of = |width: u32, height: u32| -> io::Result<PixelBox> {
            Ok(PixelBox {
                x: 0,
                y: 0,
                width: i32::try_from(width).map_err(|_| invalid("overlay canvas is too wide"))?,
                height: i32::try_from(height).map_err(|_| invalid("overlay canvas is too tall"))?,
            })
        };
        Ok(Self {
            canvas,
            frame: box_of(canvas[0], canvas[1])?,
            plane: box_of(canvas[0], canvas[1])?,
        })
    }

    #[must_use]
    pub fn plane_edge(&self, value: f64, axis: usize) -> f64 {
        let (aa, denominator, out_span, origin) = if axis == 0 {
            (
                f64::from(AA_SIZE[0]),
                f64::from(DISPLAY_BUFFER[0]),
                f64::from(self.plane.width),
                f64::from(self.plane.x),
            )
        } else {
            (
                f64::from(AA_SIZE[1]),
                f64::from(PLANE_HEIGHT),
                f64::from(self.plane.height),
                f64::from(self.plane.y),
            )
        };
        let raw = value * 16.0 * aa / denominator;
        // Round half away from zero, then truncate toward zero — `cvt.w.s`.
        let gs = (if raw >= 0.0 { raw + 0.5 } else { raw - 0.5 }) as i64;
        origin + (aa / 2.0 + gs as f64 / 16.0) * out_span / aa
    }

    /// Whether the plane box is smaller than the frame (Fit to window).
    #[must_use]
    pub fn plane_inset(&self) -> bool {
        self.plane != self.frame
    }

    /// Whether an item with this reach draws: a [`Reach::Side`] item only
    /// while the frame is wider (across) or taller (down) than the plane.
    #[must_use]
    pub fn shows(&self, reach: Reach) -> bool {
        match reach {
            Reach::Side(Axis::Across) => self.plane.width < self.frame.width,
            Reach::Side(Axis::Down) => self.plane.height < self.frame.height,
            Reach::Layout | Reach::World | Reach::Fill | Reach::Cover | Reach::Band { .. } => true,
        }
    }

    /// Whether a rectangle in output pixels hides the whole plane box: the
    /// test a [`Reach::Cover`] item is carried out to the frame by.
    #[must_use]
    pub fn covers_plane(&self, rect: PixelRect) -> bool {
        let (x0, y0) = (f64::from(self.plane.x), f64::from(self.plane.y));
        let x1 = x0 + f64::from(self.plane.width);
        let y1 = y0 + f64::from(self.plane.height);
        rect.x0 <= x0 + Self::EDGE_SLACK
            && rect.y0 <= y0 + Self::EDGE_SLACK
            && rect.x1 >= x1 - Self::EDGE_SLACK
            && rect.y1 >= y1 - Self::EDGE_SLACK
    }

    /// How far inside a plane edge, in output pixels, a rectangle's edge may
    /// stop and still count as reaching it.
    const EDGE_SLACK: f64 = 0.5;

    /// A [`Reach::Fill`] rectangle: each edge at or past the plane box's edge
    /// moves out to the frame box's edge. Identity while the plane fills the
    /// frame.
    #[must_use]
    pub fn fill_rect(&self, rect: PixelRect) -> PixelRect {
        if !self.plane_inset() {
            return rect;
        }
        let (px0, py0) = (f64::from(self.plane.x), f64::from(self.plane.y));
        let px1 = px0 + f64::from(self.plane.width);
        let py1 = py0 + f64::from(self.plane.height);
        let (fx0, fy0) = (f64::from(self.frame.x), f64::from(self.frame.y));
        let fx1 = fx0 + f64::from(self.frame.width);
        let fy1 = fy0 + f64::from(self.frame.height);
        const SLACK: f64 = Placement::EDGE_SLACK;
        PixelRect {
            x0: if rect.x0 <= px0 + SLACK {
                rect.x0.min(fx0)
            } else {
                rect.x0
            },
            y0: if rect.y0 <= py0 + SLACK {
                rect.y0.min(fy0)
            } else {
                rect.y0
            },
            x1: if rect.x1 >= px1 - SLACK {
                rect.x1.max(fx1)
            } else {
                rect.x1
            },
            y1: if rect.y1 >= py1 - SLACK {
                rect.y1.max(fy1)
            } else {
                rect.y1
            },
        }
    }

    /// A [`Reach::Band`] rectangle: across as [`Self::fill_rect`]; down, its
    /// own height, moved by as much as the plane edge on its side of the
    /// plane's centre sits inside the frame's when `at_frame_edge`. Identity
    /// while the plane fills the frame.
    #[must_use]
    pub fn band_rect(&self, rect: PixelRect, at_frame_edge: bool) -> PixelRect {
        if !self.plane_inset() {
            return rect;
        }
        let across = self.fill_rect(rect);
        if !at_frame_edge {
            return PixelRect {
                x0: across.x0,
                y0: rect.y0,
                x1: across.x1,
                y1: rect.y1,
            };
        }
        let plane_top = f64::from(self.plane.y);
        let plane_bottom = plane_top + f64::from(self.plane.height);
        let frame_top = f64::from(self.frame.y);
        let frame_bottom = frame_top + f64::from(self.frame.height);
        let shift = if rect.y0 + rect.y1 < plane_top + plane_bottom {
            frame_top - plane_top
        } else {
            frame_bottom - plane_bottom
        };
        PixelRect {
            x0: across.x0,
            y0: rect.y0 + shift,
            x1: across.x1,
            y1: rect.y1 + shift,
        }
    }

    /// A plane rectangle in output pixels.
    #[must_use]
    pub fn plane_rect(&self, rect: PlaneRect) -> PixelRect {
        PixelRect {
            x0: self.plane_edge(f64::from(rect.x), 0),
            y0: self.plane_edge(f64::from(rect.y), 1),
            x1: self.plane_edge(f64::from(rect.x + rect.width), 0),
            y1: self.plane_edge(f64::from(rect.y + rect.height), 1),
        }
    }

    /// The bars the presentation policy leaves outside the frame box: two, or
    /// none when the frame fills the canvas. Left/right when the canvas is
    /// wider than the frame aspect, top/bottom when it is taller.
    #[must_use]
    pub fn bars(&self) -> Vec<PixelRect> {
        let (width, height) = (f64::from(self.canvas[0]), f64::from(self.canvas[1]));
        let (fx, fy) = (f64::from(self.frame.x), f64::from(self.frame.y));
        let (fw, fh) = (f64::from(self.frame.width), f64::from(self.frame.height));
        let mut bars = Vec::new();
        if fx > 0.0 {
            bars.push(PixelRect {
                x0: 0.0,
                y0: 0.0,
                x1: fx,
                y1: height,
            });
            bars.push(PixelRect {
                x0: fx + fw,
                y0: 0.0,
                x1: width,
                y1: height,
            });
        }
        if fy > 0.0 {
            bars.push(PixelRect {
                x0: 0.0,
                y0: 0.0,
                x1: width,
                y1: fy,
            });
            bars.push(PixelRect {
                x0: 0.0,
                y0: fy + fh,
                x1: width,
                y1: height,
            });
        }
        bars.retain(|bar| !bar.is_empty());
        bars
    }
}

// ------------------------------------------------------------------- items --

/// What one overlay item is, for reports and for the ordering rule's tie-break.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum OverlayKind {
    /// A viewer presentation bar. No engine counterpart; see the module header.
    LetterboxBar,

    ObiBand,

    MessageBox,
    /// A composited dialogue-portrait sub-render. See [`portrait_quad`].
    Portrait,
    /// One glyph cell of a font page.
    Glyph,
    /// A generic screen-space quad, textured or not.
    Quad,
    /// Native script sprite strip. Coordinates are f64 bits in the item's space.
    ScriptSprite {
        points: [[u64; 2]; 4],
        tfx: u8,
        tcc: u8,
        filter: u8,
        alpha_fix: Option<u8>,
        /// `u0, v0, u1, v1` as f32 bits when the sprite draws a slice of a
        /// larger one (a feathered copy's fade bands): sampling stays inside
        /// this window instead of the slice's own, so the cuts don't show.
        window: Option<[u32; 4]>,
    },

    FadeQuad,
}

impl OverlayKind {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::LetterboxBar => "letterbox-bar",
            Self::ObiBand => "obi-band",
            Self::MessageBox => "message-box",
            Self::Portrait => "portrait",
            Self::Glyph => "glyph",
            Self::Quad => "quad",
            Self::ScriptSprite { .. } => "script-sprite",
            Self::FadeQuad => "fade-quad",
        }
    }
}

/// Where an item may draw when the canvas is wider or taller than the plane
/// (Fit to window: the plane is the composed 16:9 frame inside the canvas).
/// With the plane filling the frame, as in 4:3 and 16:9, all three are the
/// same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Reach {
    /// Layout UI: placed in the plane box at the console's positions and not
    /// clipped to it, so in a wider frame the parts the console's screen
    /// edge cut off show, and slide-ins come from further out (what the
    /// console's own widescreen patches show).
    #[default]
    Layout,
    /// World-anchored 2-D (damage numbers, status icons): placed by the
    /// engine's retail projection and drawn wherever it lands on the canvas.
    /// Drawn as [`Reach::Layout`]; the name records why it may leave the
    /// plane.
    World,
    /// A full-screen fill (colour fades): every edge that reaches the plane
    /// box's edge is carried to the frame's.
    Fill,
    /// A flat sheet a script draws over the picture (a flash, a tint). While
    /// it hides the whole plane box it is carried to the frame's edges like
    /// [`Reach::Fill`], because on the console it hid the whole picture; one
    /// that leaves any plane edge showing draws as [`Reach::Layout`].
    Cover,
    /// A band along the top or bottom of the plane (the event obi), never
    /// stretched down: across, carried to the frame's ends like
    /// [`Reach::Fill`]; down, at its own height, at the frame's edge on its
    /// side when `at_frame_edge` (a taller frame shows more picture between
    /// the bands) and at the plane's otherwise (events kept framed).
    Band { at_frame_edge: bool },
    /// Fill-in art for the side areas only (the camp back's tiled copies):
    /// drawn unscissored while the frame extends past the plane along the
    /// axis, and not at all otherwise. A copy may overlap the plane to fade
    /// into the art it continues; a picture with no side area on that axis
    /// (4:3, 16:9, Fit in a 16:9 window) never shows it.
    Side(Axis),
}

/// One axis of the canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    Across,
    Down,
}

/// Which space an item's rectangle is expressed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Space {
    /// Primitive-plane units relative to the plane centre; mapped through
    /// [`Placement::plane_rect`].
    Plane,
    /// Output pixels already. Only the presentation bars use this, because they
    /// are canvas furniture and have no place in the engine's plane.
    Screen,
}

/// The scale an item's `Cf` bytes are on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColourScale {
    /// `PRIM.TME` set: MODULATE, `C = min(255, (Ct * Cf) >> 7)`, i.e. 128 = 1.0.
    Modulate128,
    /// `PRIM.TME` clear: the plain 0..255 scale, as `SHADOW_RGB_SCALE` is
    /// against `SHADOW_COLOUR_SCALE`.
    Direct255,
}

/// The texture one item samples, and which part of it.
///
/// `id` is a caller-owned handle; `revision` changes exactly when the pixels
/// do. That pair is the Rust form of the legacy compositor's rule — "arrays are
/// immutable publications: identity changes mean new pixels" — expressed as
/// data instead of as Python object identity, so a cache cannot be fooled by a
/// reallocated buffer landing on a recycled address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextureKey {
    pub id: u64,
    pub revision: u64,
}

/// A texture reference with its UV window, in normalised texture coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextureRef {
    pub key: TextureKey,
    /// `u0, v0, u1, v1`. Nearest sampling makes texel-edge values exact.
    pub uv: [f32; 4],
}

/// Pixels for one overlay texture, published for a frame.
///
/// Alpha stays on the **GS** scale: `AlphaScale::Host8Bit` is refused by
/// [`OverlayImage::new`] because doubling the byte would break the integer
/// `>> 7` rule the whole pass is written in, and the expansion is not
/// reversible (`fis.rs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayImage {
    pub key: TextureKey,
    pub dimensions: [u32; 2],
    /// Immutable pixel storage shared by retained atlases and frame publications.
    pub pixels: Arc<[[u8; 4]]>,
    /// Set when some of this atlas's cells carry a **signed distance field**
    /// in their red channel instead of colour ([`SdfAtlas`]). `None` — every
    /// image but the optional outline-font atlas — is a plain colour texture
    /// and is sampled and modulated exactly as it always was.
    pub sdf: Option<SdfAtlas>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdfAtlas {
    pub palette: crate::font_glyphs::BankPalette,
    /// Cells across, as the atlas was laid out.
    pub columns: u32,
    /// Cell rows.
    pub rows: u32,
    /// One flag per cell, in [`atlas_uv`]'s index order: a distance field, or
    /// the shipped tile's colour.
    pub field: Vec<bool>,
}

impl SdfAtlas {
    /// Whether the cell a UV window names carries a field.
    ///
    /// The window is [`atlas_uv`]'s output, whose corners are exact cell
    /// fractions, so the cell index is recovered by rounding rather than
    /// searched for.
    #[must_use]
    pub fn cell_is_field(&self, uv: [f32; 4]) -> bool {
        if self.columns == 0 || self.rows == 0 {
            return false;
        }
        let column = (uv[0] * self.columns as f32).round();
        let row = (uv[1] * self.rows as f32).round();
        if !(column >= 0.0 && row >= 0.0) {
            return false;
        }
        let (column, row) = (column as usize, row as usize);
        if column >= self.columns as usize || row >= self.rows as usize {
            return false;
        }
        self.field
            .get(row * self.columns as usize + column)
            .copied()
            .unwrap_or(false)
    }
}

impl OverlayImage {
    pub fn new(key: TextureKey, image: &RgbaImage) -> io::Result<Self> {
        if image.alpha != AlphaScale::GsStored {
            return Err(unsupported(
                "overlay images keep GS-stored alpha; a host-expanded byte cannot enter the >> 7 rule",
            ));
        }
        let [width, height] = image.dimensions;
        let expected = usize::try_from(u64::from(width) * u64::from(height))
            .map_err(|_| invalid("overlay image dimensions overflow"))?;
        if width == 0 || height == 0 || image.pixels.len() != expected {
            return Err(invalid(format!(
                "overlay image {width}x{height} carries {} pixels, not {expected}",
                image.pixels.len()
            )));
        }
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(expected)
            .map_err(io::Error::other)?;
        pixels.extend_from_slice(&image.pixels);
        Ok(Self {
            key,
            dimensions: image.dimensions,
            pixels: pixels.into(),
            sdf: None,
        })
    }
}

/// One item of the 2-D pass, in the form the GPU pass consumes.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayItem {
    pub kind: OverlayKind,
    /// See [`Reach`].
    pub reach: Reach,

    pub priority: u16,
    /// Native helper submission priority, when distinct from the sprite's
    /// depth. Helpers are submitted before their local primitive Z values
    /// matter; this key is a full word (FenceIn uses 0x000f_effe).
    pub helper_priority: Option<u32>,
    /// Creation index, the stable tie-break within one priority. Two producers
    /// share priority 50 (`dialogue_text` and `talk_cursor`), so a tie-break is
    /// required and must not be a hash order.
    pub sequence: u32,
    pub space: Space,
    /// In [`Space::Plane`] this is a [`PlaneRect`] widened to f64; in
    /// [`Space::Screen`] it is already output pixels.
    pub rect: [f64; 4],

    pub corners: [u32; 4],
    pub texture: Option<TextureRef>,
    /// The GS `ALPHA` register this item programs.
    pub alpha: GsAlpha,
    /// The named equation that register asks for.
    pub blend: BlendMode,
    pub scale: ColourScale,
    /// What is unresolved about this item, if anything. Reported, never hidden.
    pub note: Option<&'static str>,
}

/// The box four corners span.
fn corner_bounds(points: &[[f64; 2]; 4]) -> PixelRect {
    PixelRect {
        x0: points.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min),
        y0: points.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min),
        x1: points
            .iter()
            .map(|p| p[0])
            .fold(f64::NEG_INFINITY, f64::max),
        y1: points
            .iter()
            .map(|p| p[1])
            .fold(f64::NEG_INFINITY, f64::max),
    }
}

impl OverlayItem {
    /// Helper submission first, then local primitive depth and creation order.
    /// Lower priorities land on top because the overlay uses painter order.
    pub fn submission_key(&self) -> (std::cmp::Reverse<u32>, std::cmp::Reverse<u16>, u32) {
        (
            std::cmp::Reverse(self.helper_priority.unwrap_or(u32::from(self.priority))),
            std::cmp::Reverse(self.priority),
            self.sequence,
        )
    }

    pub fn pixel_corners(&self, placement: &Placement) -> [[f64; 2]; 4] {
        if let OverlayKind::ScriptSprite { points, .. } = self.kind {
            let corners = points.map(|p| {
                std::array::from_fn(|axis| match self.space {
                    Space::Plane => placement.plane_edge(f64::from_bits(p[axis]), axis),
                    Space::Screen => f64::from_bits(p[axis]),
                })
            });
            if self.reach != Reach::Cover || !placement.plane_inset() {
                return corners;
            }
            let bounds = corner_bounds(&corners);
            if !placement.covers_plane(bounds) {
                return corners;
            }
            // Each corner sits on two of the sheet's edges and moves with
            // them.
            let filled = placement.fill_rect(bounds);
            return corners.map(|[x, y]| {
                [
                    if x == bounds.x0 { filled.x0 } else { filled.x1 },
                    if y == bounds.y0 { filled.y0 } else { filled.y1 },
                ]
            });
        }
        let r = self.pixels(placement);
        [[r.x0, r.y0], [r.x1, r.y0], [r.x0, r.y1], [r.x1, r.y1]]
    }
    /// The item's rectangle in output pixels.
    #[must_use]
    pub fn pixels(&self, placement: &Placement) -> PixelRect {
        if matches!(self.kind, OverlayKind::ScriptSprite { .. }) {
            return corner_bounds(&self.pixel_corners(placement));
        }
        match self.space {
            Space::Plane => {
                let rect = PixelRect {
                    x0: placement.plane_edge(self.rect[0], 0),
                    y0: placement.plane_edge(self.rect[1], 1),
                    x1: placement.plane_edge(self.rect[0] + self.rect[2], 0),
                    y1: placement.plane_edge(self.rect[1] + self.rect[3], 1),
                };
                match self.reach {
                    Reach::Fill => placement.fill_rect(rect),
                    Reach::Band { at_frame_edge } => placement.band_rect(rect, at_frame_edge),
                    _ => rect,
                }
            }
            Space::Screen => PixelRect {
                x0: self.rect[0],
                y0: self.rect[1],
                x1: self.rect[0] + self.rect[2],
                y1: self.rect[1] + self.rect[3],
            },
        }
    }
    /// True when all four corners agree — every shipped fade (phase row 0), and
    /// the only case in which the corner colours are exact across the quad.
    #[must_use]
    pub fn flat(&self) -> bool {
        self.corners.iter().all(|word| *word == self.corners[0])
    }
    #[must_use]
    pub fn textured(&self) -> bool {
        self.texture.is_some()
    }
    /// A gouraud item whose four corners lie on **one plane**, so the triangle
    /// strip's two triangles carry the same interpolant and the split order
    /// cannot be observed. See [`corners_planar`].
    #[must_use]
    pub fn planar_gouraud(&self) -> bool {
        !self.flat() && corners_planar(self.corners)
    }
    /// Whether [`composite_pixel`] will answer this item rather than refuse it:
    /// flat, or planar gouraud.
    #[must_use]
    pub fn oracle_ready(&self) -> bool {
        !matches!(self.kind, OverlayKind::ScriptSprite { .. })
            && (self.flat() || corners_planar(self.corners))
    }
}

#[must_use]
pub const fn corners_planar(corners: [u32; 4]) -> bool {
    let tl = corner_channels(corners[0]);
    let tr = corner_channels(corners[1]);
    let bl = corner_channels(corners[2]);
    let br = corner_channels(corners[3]);
    let mut channel = 0;
    while channel < 4 {
        if tl[channel] as i32 + br[channel] as i32 != tr[channel] as i32 + bl[channel] as i32 {
            return false;
        }
        channel += 1;
    }
    true
}

/// The corner word one output pixel of a planar-gouraud item carries.
///
/// The pixel's own centre is expressed as `(s, t)` over the item's rectangle and
/// each channel is the affine function through the corners, truncated toward
/// zero. For a [`corners_planar`] item the bilinear term is exactly zero, so
/// this *is* the plane the two triangles share; what stays undecoded is only the
/// GS DDA's sub-pixel accumulation and its rounding, which is why every capture
/// that draws such an item declares `overlay.gouraud-corner-interpolation`.
#[must_use]
pub fn interpolated_corner(corners: [u32; 4], rect: &PixelRect, pixel: [u32; 2]) -> u32 {
    let axis = |value: f64, low: f64, high: f64| -> f64 {
        if high <= low {
            0.0
        } else {
            ((value - low) / (high - low)).clamp(0.0, 1.0)
        }
    };
    let s = axis(f64::from(pixel[0]) + 0.5, rect.x0, rect.x1);
    let t = axis(f64::from(pixel[1]) + 0.5, rect.y0, rect.y1);
    let tl = corner_channels(corners[0]);
    let tr = corner_channels(corners[1]);
    let bl = corner_channels(corners[2]);
    let br = corner_channels(corners[3]);
    let mut out = [0u8; 4];
    for channel in 0..4 {
        let (a, b, c, d) = (
            f64::from(tl[channel]),
            f64::from(tr[channel]),
            f64::from(bl[channel]),
            f64::from(br[channel]),
        );
        let value = a + (b - a) * s + (c - a) * t + (a - b - c + d) * s * t;
        out[channel] = value.trunc().clamp(0.0, 255.0) as u8;
    }
    corner_word(out)
}

#[must_use]
pub fn fade_alpha() -> GsAlpha {
    GsAlpha::from_raw(FADE_ALPHA_DATA as u32)
}

#[must_use]
pub fn fade_quad(corners: [u32; 4], sequence: u32) -> OverlayItem {
    OverlayItem {
        reach: Reach::Fill,
        helper_priority: None,
        kind: OverlayKind::FadeQuad,
        priority: priority::COLOUR_FADE,
        sequence,
        space: Space::Plane,
        rect: [
            f64::from(FADE_RECT.x),
            f64::from(FADE_RECT.y),
            f64::from(FADE_RECT.width),
            f64::from(FADE_RECT.height),
        ],
        corners,
        texture: None,
        alpha: fade_alpha(),
        blend: BlendMode::Alpha,
        scale: ColourScale::Direct255,
        note: (corners.iter().any(|word| *word != corners[0]))
            .then_some("gouraud fade: the GS fixed-point interpolation DDA is not transcribed"),
    }
}

#[must_use]
pub fn presentation_bars(
    placement: &Placement,
    colour: u32,
    first_sequence: u32,
) -> Vec<OverlayItem> {
    placement
        .bars()
        .into_iter()
        .enumerate()
        .map(|(index, bar)| OverlayItem {
            reach: Reach::World,
            helper_priority: None,
            kind: OverlayKind::LetterboxBar,
            // Above every engine producer: a bar is outside the picture, so it
            // must not be painted over. The number is the viewer's, and is
            // deliberately below `SCRIPT_SPRITE` so it cannot be mistaken for
            // one of the engine's own slots.
            priority: 1,
            sequence: first_sequence + index as u32,
            space: Space::Screen,
            rect: [bar.x0, bar.y0, bar.x1 - bar.x0, bar.y1 - bar.y0],
            corners: [colour; 4],
            texture: None,
            alpha: fade_alpha(),
            blend: BlendMode::Alpha,
            scale: ColourScale::Direct255,
            note: Some(
                "presentation policy: the console's letterbox is letterbox's geometry, not a 2-D quad",
            ),
        })
        .collect()
}

#[must_use]
pub fn message_box(
    rect: PlaneRect,
    corners: [u32; 4],
    texture: Option<TextureRef>,
    sequence: u32,
) -> OverlayItem {
    plane_item(
        OverlayKind::MessageBox,
        priority::TALK_BALLOON,
        sequence,
        rect,
        corners,
        texture,
        None,
    )
}

#[must_use]
pub fn portrait_quad(
    rect: PlaneRect,
    corners: [u32; 4],
    texture: TextureRef,
    sequence: u32,
) -> OverlayItem {
    plane_item(
        OverlayKind::Portrait,
        priority::SCRIPT_SPRITE,
        sequence,
        rect,
        corners,
        Some(texture),
        Some(
            "portrait placement and blend are the caller's: bustup disp draws a character through a camera, and its 2-D submission is not decoded",
        ),
    )
}

/// One glyph cell, at `priority::DIALOGUE_TEXT`.
#[must_use]
pub fn glyph_quad(rect: PlaneRect, colour: u32, texture: TextureRef, sequence: u32) -> OverlayItem {
    glyph_quad_at(rect, colour, texture, priority::DIALOGUE_TEXT, sequence)
}

#[must_use]
pub fn glyph_quad_at(
    rect: PlaneRect,
    colour: u32,
    texture: TextureRef,
    priority: u16,
    sequence: u32,
) -> OverlayItem {
    plane_item(
        OverlayKind::Glyph,
        priority,
        sequence,
        rect,
        [colour; 4],
        Some(texture),
        None,
    )
}

/// A generic screen-space quad at an explicit priority.
#[must_use]
pub fn plane_quad(
    rect: PlaneRect,
    corners: [u32; 4],
    texture: Option<TextureRef>,
    priority: u16,
    sequence: u32,
) -> OverlayItem {
    plane_item(
        OverlayKind::Quad,
        priority,
        sequence,
        rect,
        corners,
        texture,
        None,
    )
}

fn plane_item(
    kind: OverlayKind,
    priority: u16,
    sequence: u32,
    rect: PlaneRect,
    corners: [u32; 4],
    texture: Option<TextureRef>,
    note: Option<&'static str>,
) -> OverlayItem {
    let gouraud = corners.iter().any(|word| *word != corners[0]);
    OverlayItem {
        reach: Reach::Layout,
        helper_priority: None,
        kind,
        priority,
        sequence,
        space: Space::Plane,
        rect: [
            f64::from(rect.x),
            f64::from(rect.y),
            f64::from(rect.width),
            f64::from(rect.height),
        ],
        corners,
        scale: if texture.is_some() {
            ColourScale::Modulate128
        } else {
            ColourScale::Direct255
        },
        texture,
        alpha: fade_alpha(),
        blend: BlendMode::Alpha,
        note: note.or(gouraud
            .then_some("gouraud corners: the GS fixed-point interpolation DDA is not transcribed")),
    }
}

pub fn submission_order(items: &mut [OverlayItem]) {
    items.sort_by_key(OverlayItem::submission_key);
}

/// UVs for tile `index` of a `columns x rows` atlas of equal cells.
///
/// The values land on texel edges, which nearest sampling reproduces exactly.
pub fn atlas_uv(index: u32, columns: u32, rows: u32) -> io::Result<[f32; 4]> {
    if columns == 0 || rows == 0 {
        return Err(invalid("glyph atlas has a zero dimension"));
    }
    let cells = columns
        .checked_mul(rows)
        .ok_or_else(|| invalid("glyph atlas cell count overflows"))?;
    if index >= cells {
        return Err(invalid(format!(
            "glyph {index} is outside a {columns}x{rows} atlas"
        )));
    }
    let (column, row) = (index % columns, index / columns);
    Ok([
        column as f32 / columns as f32,
        row as f32 / rows as f32,
        (column + 1) as f32 / columns as f32,
        (row + 1) as f32 / rows as f32,
    ])
}

pub fn font_page_atlas(
    page: &lycoris_formats::font::TilePage,
    clut: &lycoris_formats::font::Clut,
    bank: usize,
    first: usize,
    count: usize,
    columns: u32,
    key: TextureKey,
) -> io::Result<OverlayImage> {
    use lycoris_formats::font::{TILE_HEIGHT, TILE_WIDTH};
    if columns == 0 || count == 0 {
        return Err(invalid("font atlas needs at least one column and one tile"));
    }
    let rows = u32::try_from(count.div_ceil(columns as usize))
        .map_err(|_| invalid("font atlas row count overflows"))?;
    let width = columns
        .checked_mul(TILE_WIDTH as u32)
        .ok_or_else(|| invalid("font atlas width overflows"))?;
    let height = rows
        .checked_mul(TILE_HEIGHT as u32)
        .ok_or_else(|| invalid("font atlas height overflows"))?;
    let texels = usize::try_from(u64::from(width) * u64::from(height))
        .map_err(|_| invalid("font atlas size overflows"))?;
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(texels).map_err(io::Error::other)?;
    pixels.resize(texels, [0u8; 4]);
    for cell in 0..count {
        let tile = page.image(first + cell, clut, bank, AlphaScale::GsStored)?;
        let column = (cell % columns as usize) * TILE_WIDTH;
        let row = (cell / columns as usize) * TILE_HEIGHT;
        for y in 0..TILE_HEIGHT {
            for x in 0..TILE_WIDTH {
                let source = tile
                    .pixels
                    .get(y * TILE_WIDTH + x)
                    .copied()
                    .ok_or_else(|| invalid("font tile is shorter than 32x32"))?;
                let at = (row + y) * width as usize + column + x;
                *pixels
                    .get_mut(at)
                    .ok_or_else(|| invalid("font atlas cell outside the image"))? = source;
            }
        }
    }
    Ok(OverlayImage {
        key,
        dimensions: [width, height],
        pixels: pixels.into(),
        sdf: None,
    })
}

// ------------------------------------------------ integer colour arithmetic --

/// Unpack a packed `RGBAQ` word: `R | G<<8 | B<<16 | A<<24`.
#[must_use]
pub const fn corner_channels(word: u32) -> [u8; 4] {
    [
        (word & 0xff) as u8,
        ((word >> 8) & 0xff) as u8,
        ((word >> 16) & 0xff) as u8,
        ((word >> 24) & 0xff) as u8,
    ]
}

/// Pack four channel bytes back into an `RGBAQ` word.
#[must_use]
pub const fn corner_word(channels: [u8; 4]) -> u32 {
    (channels[0] as u32)
        | ((channels[1] as u32) << 8)
        | ((channels[2] as u32) << 16)
        | ((channels[3] as u32) << 24)
}

#[must_use]
pub const fn gs_blend(a: i32, b: i32, c: i32, d: i32) -> u8 {
    let value = (((a - b) * c) >> 7) + d;
    if value < 0 {
        0
    } else if value > 255 {
        255
    } else {
        value as u8
    }
}

/// MODULATE (`TFX = 0`): `min(255, (Ct * Cf) >> 7)` on one lane.
#[must_use]
pub const fn modulate(texel: u8, cf: u8) -> u8 {
    let product = ((texel as i32) * (cf as i32)) >> 7;
    if product > 255 { 255 } else { product as u8 }
}

/// The source bytes one item's fragment produces, before blending.
///
/// `texel` is `None` for an untextured item, whose `Cf` is on the plain 0..255
/// scale; a textured item modulates on the 128 = 1.0 scale.
#[must_use]
pub fn source_bytes(corner: u32, texel: Option<[u8; 4]>, scale: ColourScale) -> [u8; 4] {
    let cf = corner_channels(corner);
    match (texel, scale) {
        (Some(texel), ColourScale::Modulate128) => [
            modulate(texel[0], cf[0]),
            modulate(texel[1], cf[1]),
            modulate(texel[2], cf[2]),
            modulate(texel[3], cf[3]),
        ],
        (Some(texel), ColourScale::Direct255) => [texel[0], texel[1], texel[2], texel[3]],
        (None, _) => cf,
    }
}

#[must_use]
pub fn composite(source: [u8; 4], destination: [u8; 3], blend: BlendMode) -> [u8; 3] {
    let alpha = i32::from(source[3]);
    let mut output = [0u8; 3];
    let mut channel = 0;
    while channel < 3 {
        let cs = i32::from(source[channel]);
        let cd = i32::from(destination[channel]);
        output[channel] = match blend {
            BlendMode::Opaque => cs.clamp(0, 255) as u8,
            BlendMode::Alpha => gs_blend(cs, cd, alpha, cd),
            BlendMode::Add => gs_blend(cs, 0, alpha, cd),
            BlendMode::Subtract => gs_blend(0, cs, alpha, cd),
        };
        channel += 1;
    }
    output
}

/// The texel a textured item samples for one output pixel.
///
/// Nearest-neighbour over the item's UV window, which is `_texel_index`'s own
/// `int((k + 0.5 - e0) * cells / (e1 - e0))` clamped to the cell. Returns the
/// texel's `(x, y)` in the whole atlas, or `None` when the pixel centre is
/// outside the item's rectangle or the window is degenerate.
#[must_use]
pub fn nearest_texel(
    item: &OverlayItem,
    placement: &Placement,
    pixel: [u32; 2],
    dimensions: [u32; 2],
) -> Option<[u32; 2]> {
    let reference = item.texture.as_ref()?;
    let rect = item.pixels(placement);
    let (x, y) = (f64::from(pixel[0]) + 0.5, f64::from(pixel[1]) + 0.5);
    if x < rect.x0 || x >= rect.x1 || y < rect.y0 || y >= rect.y1 {
        return None;
    }
    let axis = |value: f64, low: f64, high: f64, uv0: f32, uv1: f32, extent: u32| -> Option<u32> {
        let base = (f64::from(uv0) * f64::from(extent)).floor();
        let end = (f64::from(uv1) * f64::from(extent)).floor();
        let cells = end - base;
        if cells < 1.0 || high <= low {
            return None;
        }
        let index = ((value - low) * cells / (high - low)).floor();
        let clamped = index.clamp(0.0, cells - 1.0);
        Some((base + clamped) as u32)
    };
    let u = axis(
        x,
        rect.x0,
        rect.x1,
        reference.uv[0],
        reference.uv[2],
        dimensions[0],
    )?;
    let v = axis(
        y,
        rect.y0,
        rect.y1,
        reference.uv[1],
        reference.uv[3],
        dimensions[1],
    )?;
    Some([u, v])
}

/// Composite a whole ordered item list over one destination pixel.
///
/// Only items whose pixel rectangle covers the pixel contribute. A flat item
/// uses its one corner colour — every shipped fade and every bar. A **planar
/// gouraud** item ([`corners_planar`]) uses [`interpolated_corner`], the affine
/// function its two triangles share. Any other gouraud item is refused rather
/// than approximated, because there the strip's split decides the colour and the
/// GS's own edge rule is not transcribed.
///
/// `texel` is asked for the sampled byte of each textured item that covers the
/// pixel; it receives the item so it can run [`nearest_texel`] itself, which
/// keeps the sampling rule in one place instead of two.
pub fn composite_pixel(
    items: &[OverlayItem],
    placement: &Placement,
    pixel: [u32; 2],
    destination: [u8; 3],
    texel: impl Fn(&OverlayItem, &TextureRef) -> Option<[u8; 4]>,
) -> io::Result<[u8; 3]> {
    let mut colour = destination;
    for item in items {
        if !item.oracle_ready() {
            return Err(unsupported(format!(
                "{} item {} has gouraud corners that do not lie on one plane; which triangle of the strip a pixel falls in decides its colour and the GS edge rule is not transcribed, so no CPU oracle answers it",
                item.kind.name(),
                item.sequence
            )));
        }
        let rect = item.pixels(placement);
        let (x, y) = (f64::from(pixel[0]) + 0.5, f64::from(pixel[1]) + 0.5);
        if x < rect.x0 || x >= rect.x1 || y < rect.y0 || y >= rect.y1 {
            continue;
        }
        let sampled = match &item.texture {
            Some(reference) => Some(
                texel(item, reference)
                    .ok_or_else(|| invalid("overlay texel supplier returned no pixel"))?,
            ),
            None => None,
        };
        let corner = if item.flat() {
            item.corners[0]
        } else {
            interpolated_corner(item.corners, &rect, pixel)
        };
        let source = source_bytes(corner, sampled, item.scale);
        colour = composite(source, colour, item.blend);
    }
    Ok(colour)
}

#[cfg(test)]
#[path = "../tests/unit/overlay/tests.rs"]
mod tests;
