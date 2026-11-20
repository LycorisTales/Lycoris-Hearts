use crate::overlay::{OverlayImage, TextureKey};
use ab_glyph::{Font as _, FontVec, PxScale, point};
use lycoris_formats::font::{TILE_HEIGHT, TILE_WIDTH, TilePage};
use std::{collections::HashMap, io, path::Path, path::PathBuf, sync::LazyLock};

mod atlas_cache;
use atlas_cache::AtlasCache;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

// ------------------------------------------------------------- the measured --

pub const FILL_BOTTOM: f32 = 22.0;
/// The fill's left edge, in cell columns — the **median** over the 95 mapped
/// glyphs, not a law each one obeys. The per-glyph spread about it is 0.74 cell
/// columns, and [`PEN_ORIGIN`] says what that spread is.
pub const FILL_LEFT: f32 = 2.4286;

pub const PEN_ORIGIN: f32 = 1.1422;
/// Cap height of the shipped **fill**, in cell units (18.14 plane units).
pub const FILL_CAP_HEIGHT: f32 = 13.194;
/// Distance from the fill's edge to the silhouette's edge, in cell units: the
/// whole ring, measured on the three unclipped sides (right 2.116, top 2.071,
/// bottom 2.125). Uniform *in the cell*, and therefore anisotropic on screen —
/// 1.46 plane units across and 2.92 down.
pub const OUTLINE_RING: f32 = 2.125;
/// Baseline offset above FILL_BOTTOM - grow, measured in cell rows. The fit aligns flat-bottomed
/// outline glyphs with the source bitmap fill.
pub const BASELINE_RISE: f32 = 0.333;

pub const CELL_LEFT: f32 = 1.0;
/// Rails on the per-glyph scales the [`SHIPPED_FILL`] fit solves.
///
/// A guard against a degenerate face, not a tuning knob: over the family's own
/// cuts the measured glyphs stay within these limits despite the outline
/// font drawing their shapes differently from the source artwork.
pub const FIT_SCALE_MIN: f32 = 0.25;
/// See [`FIT_SCALE_MIN`].
pub const FIT_SCALE_MAX: f32 = 4.0;

pub const OUTLINE_GREY: u8 = 80;

pub const FILL_LOW_GREY: u8 = 91;

pub const FILL_GREY: u8 = 255;
/// GS-stored opaque. Bank 1's fill entries and its index-8 outline both carry
/// it; the alpha ramp below 8 is the outline's antialiasing.
pub const OPAQUE_ALPHA: u8 = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BankPalette {
    /// Index 8 — the ring's own colour at its solid end.
    pub outline: [u8; 4],
    /// Index 9 — the fill ramp's dark end, where the fill's antialiasing starts.
    pub fill_low: [u8; 4],
    /// Index 15 — the fill ramp's bright end.
    pub fill_high: [u8; 4],
}

impl BankPalette {
    /// The index the ring's solid end occupies: bank 1's `(80,80,80,128)`.
    pub const OUTLINE_INDEX: usize = 8;
    /// The fill ramp's two ends.
    pub const FILL_LOW_INDEX: usize = 9;
    pub const FILL_HIGH_INDEX: usize = 15;

    /// `font::DIALOGUE_BANK`'s own three entries, as constants.
    pub const DIALOGUE: Self = Self {
        outline: [OUTLINE_GREY, OUTLINE_GREY, OUTLINE_GREY, OPAQUE_ALPHA],
        fill_low: [FILL_LOW_GREY, FILL_LOW_GREY, FILL_LOW_GREY, OPAQUE_ALPHA],
        fill_high: [FILL_GREY, FILL_GREY, FILL_GREY, OPAQUE_ALPHA],
    };

    /// The requested bank's own three entries. A bank outside the table is
    /// refused, exactly as [`TilePage::image`] refuses it for a shipped tile.
    pub fn from_clut(clut: &lycoris_formats::font::Clut, bank: usize) -> io::Result<Self> {
        let palette = clut
            .bank(bank)
            .ok_or_else(|| invalid(format!("CLUT bank {bank} is outside the 64-word table")))?;
        let entry = |index: usize| {
            palette
                .get(index)
                .copied()
                .ok_or_else(|| invalid(format!("CLUT bank {bank} has no entry {index}")))
        };
        Ok(Self {
            outline: entry(Self::OUTLINE_INDEX)?,
            fill_low: entry(Self::FILL_LOW_INDEX)?,
            fill_high: entry(Self::FILL_HIGH_INDEX)?,
        })
    }
}

impl Default for BankPalette {
    fn default() -> Self {
        Self::DIALOGUE
    }
}

pub const DEFAULT_CELL_SCALE: u32 = 2;
/// Vertical texels per cell unit, as a multiple of the horizontal count.
pub const CELL_ASPECT: u32 = 2;
/// Upper bound on the supersample, so an atlas cannot be asked for an
/// unbounded texture. Powers of two only ([`round_cell_scale`]).
pub const MAX_CELL_SCALE: u32 = 8;
/// Internal texels per cell unit the outline is rasterised and offset at,
/// before the box filter down to the cell. Always at least this, and always a
/// multiple of both axes' cell scales.
pub const RASTER_SCALE: u32 = 8;
/// Cap on the rasterised-cell cache, in cells.
pub const MAX_CACHED_CELLS: usize = 1024;

// ------------------------------------------------- the signed distance field --

/// Half the span of signed distance one [`CellFormat::SignedDistance`] texel
/// can hold, in **cell units**: the red byte is
/// `round((d / SDF_RANGE * 0.5 + 0.5) * 255)`, so 128 is the fill's own edge,
/// 0 is `-SDF_RANGE` and 255 is `+SDF_RANGE`, and the value saturates outside.
///
/// Four cell units is comfortably more than the whole ring
/// ([`OUTLINE_RING`] = 2.125) plus a pixel of antialiasing footprint at any
/// window this port draws, and it puts the quantisation step at
/// `2 * 4 / 255 = 0.031` cell units — 0.022 plane units, a fortieth of a
/// picture pixel at the 1280x720 capture.
pub const SDF_RANGE: f32 = 4.0;

/// Encode a signed distance, in cell units, as an atlas texel's red byte.
///
/// Negative is inside the fill. The value saturates at ±[`SDF_RANGE`], which
/// is the whole point of the range: beyond it nothing the fragment shader
/// paints can be reached, so the far field costs no precision.
#[must_use]
pub fn encode_distance(cell_units: f32) -> u8 {
    if cell_units.is_nan() {
        // Far outside, so a value that cannot be a distance inks nothing.
        return 255;
    }
    let normalised = (cell_units / SDF_RANGE).clamp(-1.0, 1.0);
    (normalised.mul_add(0.5, 0.5) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8
}

/// The inverse of [`encode_distance`], to the byte's own precision.
#[must_use]
pub fn decode_distance(byte: u8) -> f32 {
    (f32::from(byte) / 255.0).mul_add(2.0, -1.0) * SDF_RANGE
}

/// What one atlas cell holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CellFormat {
    #[default]
    Colour,
    /// The signed distance to the **fill's** own edge, in cell units, in the red channel
    /// ([`encode_distance`]); the other three channels are zero.
    ///
    /// Only cells the outline font actually draws are fields — a character it has no glyph for
    /// keeps the shipped tile, in colour, in the same atlas — so the builder returns a
    /// [`CellSource`] per cell and the consumer carries it as `overlay::SdfAtlas::field`.
    ///
    /// The geometry is unchanged: the field is the same exact Euclidean transform of the same
    /// outline at the same [`RASTER_SCALE`] grid; only the thresholds and the box filter move into
    /// the fragment shader, where the ramp is a pixel wide instead of a texel wide. Being in *cell*
    /// units, the field takes the cell's 2:1 on-screen stretch with no constant.
    SignedDistance,
}
/// Cap on a font file this will read.
pub const MAX_FONT_BYTES: u64 = 32 * 1024 * 1024;

/// The family this option looks for when no path was given.
pub const TEKTON_FAMILY: &str = "Tekton Pro";

/// Round a requested supersample to the powers of two the rasteriser can
/// divide the internal grid by.
#[must_use]
pub const fn round_cell_scale(scale: u32) -> u32 {
    match scale {
        0 | 1 => 1,
        2 | 3 => 2,
        4..=7 => 4,
        _ => MAX_CELL_SCALE,
    }
}

// ------------------------------------------------------------------- the cut --

/// One width/weight cut of TEKTON_FAMILY. Each fit scales glyph widths toward the source bitmap
/// bounds and adjusts stroke growth to match the fill weight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TektonCut {
    Bold,
    BoldCond,
    BoldCondObl,
    BoldExt,
    BoldExtObl,
    BoldObl,
    Cond,
    CondObl,
    Ext,
    ExtObl,
    Light,
    LightCond,
    LightCondObl,
    LightExt,
    LightExtObl,
    LightObl,
    Regular,
}

/// A cut's fitted geometry: the file it lives in and the two numbers that put
/// it on the shipped fill.
#[derive(Debug, Clone, Copy)]
pub struct CutFit {
    pub cut: TektonCut,
    /// The `TektonPro-*.otf` stem, lower-cased.
    pub stem: &'static str,
    /// The settings and command-line spelling.
    pub setting: &'static str,
    /// The settings-panel label.
    pub label: &'static str,
    /// Uniform horizontal scale over an aspect-preserving draw in *plane*
    /// space. The cell is already 2:1, so the cell-space horizontal scale is
    /// `2.0 * x_scale` times the vertical one. A cut that *is* the shipped one
    /// needs 1.0.
    pub x_scale: f32,
    /// Cell units the cut's own outline is grown by to become the shipped
    /// fill: the weight difference between the cut and the art.
    pub grow: f32,
    /// Mean soft IoU of the fill mask against the shipped bitmaps, over the
    /// 72 fitted glyphs.
    pub iou: f32,
}

/// Every cut, with its fit. Sorted by [`TektonCut`]'s own order.
pub const TEKTON_CUTS: [CutFit; 17] = [
    CutFit {
        cut: TektonCut::Bold,
        stem: "tektonpro-bold",
        setting: "bold",
        label: "Bold",
        x_scale: 0.9759,
        grow: 0.25,
        iou: 0.6676,
    },
    CutFit {
        cut: TektonCut::BoldCond,
        stem: "tektonpro-boldcond",
        setting: "bold-cond",
        label: "Bold Condensed",
        x_scale: 1.2484,
        grow: 0.20,
        iou: 0.6712,
    },
    CutFit {
        cut: TektonCut::BoldCondObl,
        stem: "tektonpro-boldcondobl",
        setting: "bold-cond-obl",
        label: "Bold Condensed Oblique",
        x_scale: 1.1873,
        grow: 0.25,
        iou: 0.4919,
    },
    CutFit {
        cut: TektonCut::BoldExt,
        stem: "tektonpro-boldext",
        setting: "bold-ext",
        label: "Bold Extended",
        x_scale: 0.7363,
        grow: 0.25,
        iou: 0.6417,
    },
    CutFit {
        cut: TektonCut::BoldExtObl,
        stem: "tektonpro-boldextobl",
        setting: "bold-ext-obl",
        label: "Bold Extended Oblique",
        x_scale: 0.7703,
        grow: 0.25,
        iou: 0.5870,
    },
    CutFit {
        cut: TektonCut::BoldObl,
        stem: "tektonpro-boldobl",
        setting: "bold-obl",
        label: "Bold Oblique",
        x_scale: 0.9802,
        grow: 0.25,
        iou: 0.5436,
    },
    CutFit {
        cut: TektonCut::Cond,
        stem: "tektonpro-cond",
        setting: "cond",
        label: "Condensed",
        x_scale: 1.4802,
        grow: 0.75,
        iou: 0.6548,
    },
    CutFit {
        cut: TektonCut::CondObl,
        stem: "tektonpro-condobl",
        setting: "cond-obl",
        label: "Condensed Oblique",
        x_scale: 1.3919,
        grow: 0.75,
        iou: 0.4631,
    },
    CutFit {
        cut: TektonCut::Ext,
        stem: "tektonpro-ext",
        setting: "ext",
        label: "Extended",
        x_scale: 0.8066,
        grow: 1.00,
        iou: 0.6120,
    },
    CutFit {
        cut: TektonCut::ExtObl,
        stem: "tektonpro-extobl",
        setting: "ext-obl",
        label: "Extended Oblique",
        x_scale: 0.8683,
        grow: 1.00,
        iou: 0.5569,
    },
    CutFit {
        cut: TektonCut::Light,
        stem: "tektonpro-light",
        setting: "light",
        label: "Light",
        x_scale: 1.0926,
        grow: 1.00,
        iou: 0.6086,
    },
    CutFit {
        cut: TektonCut::LightCond,
        stem: "tektonpro-lightcond",
        setting: "light-cond",
        label: "Light Condensed",
        x_scale: 1.5965,
        grow: 1.00,
        iou: 0.6311,
    },
    CutFit {
        cut: TektonCut::LightCondObl,
        stem: "tektonpro-lightcondobl",
        setting: "light-cond-obl",
        label: "Light Condensed Oblique",
        x_scale: 1.5453,
        grow: 1.25,
        iou: 0.4450,
    },
    CutFit {
        cut: TektonCut::LightExt,
        stem: "tektonpro-lightext",
        setting: "light-ext",
        label: "Light Extended",
        x_scale: 0.8621,
        grow: 1.25,
        iou: 0.5931,
    },
    CutFit {
        cut: TektonCut::LightExtObl,
        stem: "tektonpro-lightextobl",
        setting: "light-ext-obl",
        label: "Light Extended Oblique",
        x_scale: 0.9216,
        grow: 1.25,
        iou: 0.5347,
    },
    CutFit {
        cut: TektonCut::LightObl,
        stem: "tektonpro-lightobl",
        setting: "light-obl",
        label: "Light Oblique",
        x_scale: 1.1468,
        grow: 1.25,
        iou: 0.5060,
    },
    CutFit {
        cut: TektonCut::Regular,
        stem: "tektonpro-regular",
        setting: "regular",
        label: "Regular",
        x_scale: 0.9952,
        grow: 0.55,
        iou: 0.6211,
    },
];

/// The cut the fit picked: the highest fill IoU against `0026`.
pub const DEFAULT_CUT: TektonCut = TektonCut::Bold;

impl TektonCut {
    pub const ALL: [Self; 17] = [
        Self::Bold,
        Self::BoldCond,
        Self::BoldCondObl,
        Self::BoldExt,
        Self::BoldExtObl,
        Self::BoldObl,
        Self::Cond,
        Self::CondObl,
        Self::Ext,
        Self::ExtObl,
        Self::Light,
        Self::LightCond,
        Self::LightCondObl,
        Self::LightExt,
        Self::LightExtObl,
        Self::LightObl,
        Self::Regular,
    ];

    /// This cut's row of [`TEKTON_CUTS`], which is in [`Self::ALL`]'s order.
    #[must_use]
    pub fn fit(self) -> &'static CutFit {
        &TEKTON_CUTS[self as usize]
    }

    #[must_use]
    pub fn setting(self) -> &'static str {
        self.fit().setting
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        self.fit().label
    }

    /// The `TektonPro-*.otf` stem, lower-cased.
    #[must_use]
    pub fn stem(self) -> &'static str {
        self.fit().stem
    }

    #[must_use]
    pub fn x_scale(self) -> f32 {
        self.fit().x_scale
    }

    #[must_use]
    pub fn grow(self) -> f32 {
        self.fit().grow
    }

    /// The cut a persisted setting or a `--message-font-cut` names.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        let lower = value.trim().to_ascii_lowercase();
        let bare = lower.strip_prefix("tektonpro-").unwrap_or(&lower);
        Self::ALL
            .into_iter()
            .find(|cut| cut.setting() == bare || cut.stem() == lower)
    }

    /// The cut a file name names, when it is one of the family's own files.
    #[must_use]
    pub fn from_file_name(name: &str) -> Option<Self> {
        let lower = name.to_ascii_lowercase();
        let (stem, extension) = lower.rsplit_once('.')?;
        if !matches!(extension, "otf" | "ttf") {
            return None;
        }
        Self::ALL.into_iter().find(|cut| cut.stem() == stem)
    }
}

// ------------------------------------------------------------ the selection --

/// Which raster the message text is drawn from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MessageFont {
    #[default]
    GameGlyphs,
    /// A cut of Tekton Pro — [`DEFAULT_CUT`] unless the session named another,
    /// found in the system font directories or supplied by
    /// path — rasterised into the same cells at the same advances.
    TektonPro,
}

impl MessageFont {
    pub const ALL: [Self; 2] = [Self::GameGlyphs, Self::TektonPro];

    /// The persisted and command-line spelling.
    #[must_use]
    pub const fn setting(self) -> &'static str {
        match self {
            Self::GameGlyphs => "game-glyphs",
            Self::TektonPro => "tekton-pro",
        }
    }

    /// The settings-panel label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::GameGlyphs => "Game glyphs",
            Self::TektonPro => "Tekton Pro",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "game-glyphs" | "game" | "glyphs" | "0026" => Some(Self::GameGlyphs),
            "tekton-pro" | "tekton" | "otf" => Some(Self::TektonPro),
            _ => None,
        }
    }
}

pub fn switchable(build: lycoris_core::GameBuild) -> Result<(), String> {
    match build {
        lycoris_core::GameBuild::Japan => Err(
            "the Japanese release draws a different glyph set: page 1's tiles are kana, kanji and Japanese punctuation resolved through the font file's own Shift-JIS tables, and its put text has no spacing-table arm, so the shipped tile is the metric"
                .to_owned(),
        ),
        lycoris_core::GameBuild::Unknown => Err(
            "this source's release was not identified from its own bytes, and the glyph set a \
             font would have to replace is a per-release fact"
                .to_owned(),
        ),
        lycoris_core::GameBuild::Usa | lycoris_core::GameBuild::Debug => Ok(()),
    }
}

// ------------------------------------------------------ glyph word -> char --

/// The supported outline-font subset, resolved through the same regenerated
/// character map used for plain text. The measured fill table selects the
/// supported glyph IDs; character identities have no second hand-written map.
/// Unmapped tiles continue to use the source font's own pixels.
pub static GLYPH_CHARS: LazyLock<Vec<(u16, char)>> = LazyLock::new(|| {
    let Ok(table) = lycoris_formats::rmf::english_glyph_table() else {
        return Vec::new();
    };
    SHIPPED_FILL
        .iter()
        .filter_map(|row| {
            let mut chars = table.get(row.word)?.chars();
            let ch = chars.next()?;
            chars.next().is_none().then_some((row.word, ch))
        })
        .collect()
});

/// The shipped fill's own bounding box for one mapped glyph.
///
/// See [`SHIPPED_FILL`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShippedFill {
    /// The glyph word, as [`GLYPH_CHARS`] names it.
    pub word: u16,
    /// The character it draws, so the row reads without a cross-reference.
    pub ch: char,
    /// `[left, right, top, bottom]` in cell units.
    pub fill: [f32; 4],
}

pub const SHIPPED_FILL: [ShippedFill; 95] = [
    ShippedFill {
        word: 0x0012,
        ch: ',',
        fill: [2.4286, 8.4286, 19.2857, 24.0000],
    },
    ShippedFill {
        word: 0x0013,
        ch: '.',
        fill: [3.0000, 8.0000, 18.7143, 22.0000],
    },
    ShippedFill {
        word: 0x0015,
        ch: ':',
        fill: [3.5714, 8.5714, 13.5714, 22.0000],
    },
    ShippedFill {
        word: 0x0016,
        ch: ';',
        fill: [3.1429, 9.1429, 13.5714, 24.0000],
    },
    ShippedFill {
        word: 0x0017,
        ch: '?',
        fill: [2.7143, 18.1429, 7.5714, 22.0000],
    },
    ShippedFill {
        word: 0x0018,
        ch: '!',
        fill: [3.7143, 8.4286, 7.5714, 22.0000],
    },
    ShippedFill {
        word: 0x0019,
        ch: '_',
        fill: [1.2857, 21.2857, 20.0000, 21.4286],
    },
    ShippedFill {
        word: 0x001c,
        ch: '/',
        fill: [2.4286, 14.4286, 8.5714, 22.0000],
    },
    ShippedFill {
        word: 0x001e,
        ch: '~',
        fill: [3.2857, 21.0000, 15.0000, 19.0000],
    },
    ShippedFill {
        word: 0x001f,
        ch: '\u{2026}',
        fill: [4.5714, 27.4286, 14.5714, 17.4286],
    },
    ShippedFill {
        word: 0x0020,
        ch: '\u{2018}',
        fill: [2.4286, 8.2857, 8.0000, 13.0000],
    },
    ShippedFill {
        word: 0x0021,
        ch: '\'',
        fill: [2.4286, 8.4286, 7.5714, 13.0000],
    },
    ShippedFill {
        word: 0x0022,
        ch: '\u{201c}',
        fill: [2.5714, 15.4286, 8.0000, 13.0000],
    },
    ShippedFill {
        word: 0x0023,
        ch: '\u{201d}',
        fill: [2.4286, 15.4286, 7.5714, 13.0000],
    },
    ShippedFill {
        word: 0x0024,
        ch: '(',
        fill: [2.7143, 12.7143, 6.0000, 24.2857],
    },
    ShippedFill {
        word: 0x0025,
        ch: ')',
        fill: [2.5714, 12.4286, 6.0000, 24.2857],
    },
    ShippedFill {
        word: 0x0028,
        ch: '[',
        fill: [3.5714, 14.0000, 6.0000, 24.0000],
    },
    ShippedFill {
        word: 0x0029,
        ch: ']',
        fill: [2.5714, 13.0000, 6.0000, 24.2857],
    },
    ShippedFill {
        word: 0x002a,
        ch: '{',
        fill: [2.4286, 16.1429, 6.0000, 24.0000],
    },
    ShippedFill {
        word: 0x002b,
        ch: '}',
        fill: [2.4286, 16.1429, 6.0000, 24.0000],
    },
    ShippedFill {
        word: 0x0036,
        ch: '+',
        fill: [2.7143, 20.2857, 13.0000, 22.0000],
    },
    ShippedFill {
        word: 0x0037,
        ch: '-',
        fill: [2.4286, 12.4286, 16.0000, 18.4286],
    },
    ShippedFill {
        word: 0x0038,
        ch: '\u{b1}',
        fill: [6.4286, 25.4286, 4.5714, 27.4286],
    },
    ShippedFill {
        word: 0x0039,
        ch: '\u{d7}',
        fill: [8.4286, 23.5714, 8.2857, 23.4286],
    },
    ShippedFill {
        word: 0x003a,
        ch: '\u{f7}',
        fill: [5.4286, 26.5714, 7.5714, 24.4286],
    },
    ShippedFill {
        word: 0x003d,
        ch: '<',
        fill: [3.4286, 18.4286, 13.0000, 22.0000],
    },
    ShippedFill {
        word: 0x003e,
        ch: '>',
        fill: [3.8571, 18.8571, 12.7143, 21.7143],
    },
    ShippedFill {
        word: 0x0041,
        ch: '\u{a5}',
        fill: [4.8571, 27.2857, 5.0000, 27.4286],
    },
    ShippedFill {
        word: 0x0042,
        ch: '$',
        fill: [1.7143, 18.5714, 8.5714, 25.0000],
    },
    ShippedFill {
        word: 0x0043,
        ch: '%',
        fill: [2.0000, 23.5714, 8.2857, 22.0000],
    },
    ShippedFill {
        word: 0x0045,
        ch: '&',
        fill: [2.0000, 23.5714, 8.5714, 22.0000],
    },
    ShippedFill {
        word: 0x0046,
        ch: '*',
        fill: [2.0000, 14.5714, 4.5714, 11.0000],
    },
    ShippedFill {
        word: 0x0047,
        ch: '@',
        fill: [2.0000, 29.4286, 8.5714, 22.0000],
    },
    ShippedFill {
        word: 0x0059,
        ch: '0',
        fill: [2.0000, 24.4286, 8.5714, 22.0000],
    },
    ShippedFill {
        word: 0x005a,
        ch: '1',
        fill: [1.7143, 9.7143, 8.5714, 21.7143],
    },
    ShippedFill {
        word: 0x005b,
        ch: '2',
        fill: [2.0000, 21.0000, 8.5714, 22.2857],
    },
    ShippedFill {
        word: 0x005c,
        ch: '3',
        fill: [1.8571, 22.4286, 9.0000, 22.0000],
    },
    ShippedFill {
        word: 0x005d,
        ch: '4',
        fill: [1.5714, 23.7143, 8.7143, 22.0000],
    },
    ShippedFill {
        word: 0x005e,
        ch: '5',
        fill: [1.7143, 22.1429, 8.5714, 22.0000],
    },
    ShippedFill {
        word: 0x005f,
        ch: '6',
        fill: [1.5714, 24.4286, 8.5714, 22.0000],
    },
    ShippedFill {
        word: 0x0060,
        ch: '7',
        fill: [1.7143, 20.4286, 8.0000, 22.0000],
    },
    ShippedFill {
        word: 0x0061,
        ch: '8',
        fill: [2.0000, 25.4286, 8.5714, 22.0000],
    },
    ShippedFill {
        word: 0x0062,
        ch: '9',
        fill: [2.0000, 23.4286, 8.5714, 22.0000],
    },
    ShippedFill {
        word: 0x0063,
        ch: 'A',
        fill: [2.0000, 24.4286, 8.2857, 21.7143],
    },
    ShippedFill {
        word: 0x0064,
        ch: 'B',
        fill: [3.2857, 23.4286, 8.7143, 22.0000],
    },
    ShippedFill {
        word: 0x0065,
        ch: 'C',
        fill: [2.0000, 21.1429, 8.5714, 21.7143],
    },
    ShippedFill {
        word: 0x0066,
        ch: 'D',
        fill: [3.4286, 23.2857, 8.5714, 22.0000],
    },
    ShippedFill {
        word: 0x0067,
        ch: 'E',
        fill: [2.7143, 21.1429, 9.0000, 22.2857],
    },
    ShippedFill {
        word: 0x0068,
        ch: 'F',
        fill: [3.0000, 19.4286, 8.5714, 22.0000],
    },
    ShippedFill {
        word: 0x0069,
        ch: 'G',
        fill: [2.0000, 27.4286, 8.5714, 22.0000],
    },
    ShippedFill {
        word: 0x006a,
        ch: 'H',
        fill: [3.0000, 23.5714, 8.5714, 21.7143],
    },
    ShippedFill {
        word: 0x006b,
        ch: 'I',
        fill: [3.0000, 7.4286, 8.5714, 21.7143],
    },
    ShippedFill {
        word: 0x006c,
        ch: 'J',
        fill: [2.5714, 19.7143, 9.2857, 23.2857],
    },
    ShippedFill {
        word: 0x006d,
        ch: 'K',
        fill: [3.2857, 21.5714, 8.5714, 21.4286],
    },
    ShippedFill {
        word: 0x006e,
        ch: 'L',
        fill: [3.2857, 17.7143, 8.7143, 22.0000],
    },
    ShippedFill {
        word: 0x006f,
        ch: 'M',
        fill: [3.2857, 28.7143, 8.5714, 21.7143],
    },
    ShippedFill {
        word: 0x0070,
        ch: 'N',
        fill: [3.2857, 23.7143, 8.5714, 21.7143],
    },
    ShippedFill {
        word: 0x0071,
        ch: 'O',
        fill: [2.0000, 24.7143, 8.2857, 22.2857],
    },
    ShippedFill {
        word: 0x0072,
        ch: 'P',
        fill: [2.7143, 21.2857, 8.5714, 21.7143],
    },
    ShippedFill {
        word: 0x0073,
        ch: 'Q',
        fill: [2.0000, 26.1429, 8.5714, 23.0000],
    },
    ShippedFill {
        word: 0x0074,
        ch: 'R',
        fill: [2.4286, 22.2857, 8.7143, 22.0000],
    },
    ShippedFill {
        word: 0x0075,
        ch: 'S',
        fill: [2.4286, 23.5714, 8.7143, 22.0000],
    },
    ShippedFill {
        word: 0x0076,
        ch: 'T',
        fill: [2.5714, 21.5714, 8.5714, 21.4286],
    },
    ShippedFill {
        word: 0x0077,
        ch: 'U',
        fill: [3.5714, 22.1429, 8.7143, 22.0000],
    },
    ShippedFill {
        word: 0x0078,
        ch: 'V',
        fill: [1.7143, 21.1429, 8.7143, 22.0000],
    },
    ShippedFill {
        word: 0x0079,
        ch: 'W',
        fill: [2.5714, 29.4286, 8.5714, 22.0000],
    },
    ShippedFill {
        word: 0x007a,
        ch: 'X',
        fill: [1.5714, 19.1429, 8.5714, 21.7143],
    },
    ShippedFill {
        word: 0x007b,
        ch: 'Y',
        fill: [1.2857, 23.7143, 8.2857, 21.7143],
    },
    ShippedFill {
        word: 0x007c,
        ch: 'Z',
        fill: [1.5714, 21.4286, 8.5714, 22.0000],
    },
    ShippedFill {
        word: 0x007d,
        ch: 'a',
        fill: [2.5714, 20.2857, 13.0000, 22.4286],
    },
    ShippedFill {
        word: 0x007e,
        ch: 'b',
        fill: [3.7143, 20.0000, 8.5714, 22.0000],
    },
    ShippedFill {
        word: 0x007f,
        ch: 'c',
        fill: [2.0000, 17.4286, 13.0000, 22.0000],
    },
    ShippedFill {
        word: 0x0080,
        ch: 'd',
        fill: [2.0000, 21.2857, 8.7143, 22.4286],
    },
    ShippedFill {
        word: 0x0081,
        ch: 'e',
        fill: [2.5714, 18.4286, 12.5714, 22.0000],
    },
    ShippedFill {
        word: 0x0082,
        ch: 'f',
        fill: [1.2857, 16.2857, 8.2857, 21.7143],
    },
    ShippedFill {
        word: 0x0083,
        ch: 'g',
        fill: [1.5714, 18.0000, 13.0000, 26.0000],
    },
    ShippedFill {
        word: 0x0084,
        ch: 'h',
        fill: [3.2857, 18.1429, 8.5714, 21.7143],
    },
    ShippedFill {
        word: 0x0085,
        ch: 'i',
        fill: [3.7143, 9.1429, 8.0000, 22.4286],
    },
    ShippedFill {
        word: 0x0086,
        ch: 'j',
        fill: [1.8571, 13.0000, 11.5714, 28.7143],
    },
    ShippedFill {
        word: 0x0087,
        ch: 'k',
        fill: [2.7143, 16.4286, 8.5714, 22.0000],
    },
    ShippedFill {
        word: 0x0088,
        ch: 'l',
        fill: [3.7143, 8.7143, 8.5714, 22.4286],
    },
    ShippedFill {
        word: 0x0089,
        ch: 'm',
        fill: [3.2857, 29.2857, 12.5714, 22.4286],
    },
    ShippedFill {
        word: 0x008a,
        ch: 'n',
        fill: [3.0000, 19.4286, 12.5714, 22.2857],
    },
    ShippedFill {
        word: 0x008b,
        ch: 'o',
        fill: [2.0000, 19.7143, 12.5714, 22.0000],
    },
    ShippedFill {
        word: 0x008c,
        ch: 'p',
        fill: [3.4286, 20.0000, 12.8571, 27.4286],
    },
    ShippedFill {
        word: 0x008d,
        ch: 'q',
        fill: [2.2857, 22.5714, 13.0000, 27.4286],
    },
    ShippedFill {
        word: 0x008e,
        ch: 'r',
        fill: [3.7143, 16.0000, 13.0000, 22.0000],
    },
    ShippedFill {
        word: 0x008f,
        ch: 's',
        fill: [2.4286, 20.0000, 12.5714, 22.0000],
    },
    ShippedFill {
        word: 0x0090,
        ch: 't',
        fill: [1.7143, 18.7143, 11.0000, 22.7143],
    },
    ShippedFill {
        word: 0x0091,
        ch: 'u',
        fill: [2.8571, 17.5714, 12.8571, 22.0000],
    },
    ShippedFill {
        word: 0x0092,
        ch: 'v',
        fill: [2.2857, 17.2857, 12.5714, 22.0000],
    },
    ShippedFill {
        word: 0x0093,
        ch: 'w',
        fill: [1.8571, 24.2857, 12.5714, 22.0000],
    },
    ShippedFill {
        word: 0x0094,
        ch: 'x',
        fill: [1.2857, 15.7143, 12.7143, 22.0000],
    },
    ShippedFill {
        word: 0x0095,
        ch: 'y',
        fill: [1.8571, 19.7143, 13.5714, 26.2857],
    },
    ShippedFill {
        word: 0x0096,
        ch: 'z',
        fill: [1.5714, 17.1429, 12.5714, 21.7143],
    },
];

/// The shipped fill's box for one glyph word, when the table names it.
#[must_use]
pub fn shipped_fill(word: u16) -> Option<&'static ShippedFill> {
    SHIPPED_FILL.iter().find(|row| row.word == word)
}

/// The shipped fill's box for one character, when the table names it.
#[must_use]
pub fn shipped_fill_for(ch: char) -> Option<&'static ShippedFill> {
    SHIPPED_FILL.iter().find(|row| row.ch == ch)
}

/// The character a glyph word draws, when this table names one.
#[must_use]
pub fn glyph_char(word: u16) -> Option<char> {
    GLYPH_CHARS
        .iter()
        .find(|&&(id, _)| id == word)
        .map(|&(_, ch)| ch)
}

/// The character the tile at `(page, half, index)` draws.
///
/// Only page 1 half 0 — source 0, font page 1, the dialogue's own page —
/// is mapped. Half 1 is the kanji half and pages 0/2 are pictures.
#[must_use]
pub fn slot_char(page: u8, half: u8, index: usize) -> Option<char> {
    if page != lycoris_formats::font::DIALOGUE_FONT_PAGE || half != 0 {
        return None;
    }
    let word = u16::try_from(index.checked_add(0x10)?).ok()?;
    glyph_char(word)
}

// -------------------------------------------------------- finding the file --

/// Where a system-installed font of this family might be, on this platform.
#[must_use]
pub fn system_font_directories() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(windir) = std::env::var("WINDIR") {
        out.push(Path::new(&windir).join("Fonts"));
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        out.push(
            Path::new(&local)
                .join("Microsoft")
                .join("Windows")
                .join("Fonts"),
        );
    }
    for fallback in [
        "/usr/share/fonts",
        "/usr/local/share/fonts",
        "/Library/Fonts",
        "/System/Library/Fonts",
    ] {
        let path = PathBuf::from(fallback);
        if path.is_dir() {
            out.push(path);
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        for tail in [".fonts", ".local/share/fonts", "Library/Fonts"] {
            let path = Path::new(&home).join(tail);
            if path.is_dir() {
                out.push(path);
            }
        }
    }
    out
}

/// Standard font directories searched on the current operating system, then
/// the app's own [`app_font_directories`]. Explicit font files can be loaded
/// directly with [`GlyphFont::load`].
#[must_use]
pub fn font_directories() -> Vec<PathBuf> {
    let mut out = system_font_directories();
    out.extend(app_font_directories());
    out
}

/// iOS: an app cannot read fonts other apps install, so the family is read
/// from font files the player copies into the app with the Files app, in
/// its `Fonts` folder (or loose in its top folder, beside the games).
/// Elsewhere, none.
#[must_use]
pub fn app_font_directories() -> Vec<PathBuf> {
    if !cfg!(target_os = "ios") {
        return Vec::new();
    }
    let Some(home) = std::env::var_os("HOME").filter(|home| !home.is_empty()) else {
        return Vec::new();
    };
    let documents = Path::new(&home).join("Documents");
    [documents.join("Fonts"), documents]
        .into_iter()
        .filter(|path| path.is_dir())
        .collect()
}

/// Whether a file name is one of the family's own file names.
#[must_use]
pub fn is_tekton_file(name: &str) -> bool {
    TektonCut::from_file_name(name).is_some()
}

/// Where each cut of the family can be read from, in search order.
///
/// Font files are read from the installed location and are not redistributed.
#[must_use]
pub fn available_cuts() -> Vec<(TektonCut, PathBuf)> {
    let mut out: Vec<(TektonCut, PathBuf)> = Vec::new();
    for directory in font_directories() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let Some(cut) = TektonCut::from_file_name(name) else {
                continue;
            };
            if !out.iter().any(|(seen, _)| *seen == cut) {
                out.push((cut, entry.path()));
            }
        }
    }
    out.sort_by_key(|(cut, _)| *cut);
    out
}

/// The file one cut can be read from, or `None`.
#[must_use]
pub fn find_cut(cut: TektonCut) -> Option<PathBuf> {
    available_cuts()
        .into_iter()
        .find(|(found, _)| *found == cut)
        .map(|(_, path)| path)
}

/// The cut to use when the session asked for the outline raster: the one it
/// named if it is present, else [`DEFAULT_CUT`], else whatever is.
#[must_use]
pub fn resolve_cut(wanted: Option<TektonCut>) -> Option<(TektonCut, PathBuf)> {
    let found = available_cuts();
    if let Some(cut) = wanted
        && let Some(row) = found.iter().find(|(candidate, _)| *candidate == cut)
    {
        return Some(row.clone());
    }
    if let Some(row) = found
        .iter()
        .find(|(candidate, _)| *candidate == DEFAULT_CUT)
    {
        return Some(row.clone());
    }
    found.into_iter().next()
}

// ------------------------------------------------------------- the raster --

/// One rasterised cell: `32*scale[0]` across by `32*scale[1]` down, RGBA on the
/// GS alpha scale.
#[derive(Debug, Clone)]
struct Cell {
    pixels: Vec<[u8; 4]>,
}

/// A signed distance field in internal texels, negative inside the shape.
struct Field {
    values: Vec<f32>,
}

/// Where one glyph's contour is drawn, in cell units.
///
/// `horizontal` is the factor on the *whole* horizontal size (the cut's own
/// [`CutFit::x_scale`] is already folded in), `vertical` the factor on the
/// contour cap; `ink_left` and `ink_bottom` are where the contour's own ink box
/// lands.
#[derive(Debug, Clone, Copy)]
struct Placement {
    horizontal: f32,
    vertical: f32,
    ink_left: f32,
    ink_bottom: f32,
}

/// An outline font, scaled and positioned to the shipped cells.
pub struct GlyphFont {
    font: FontVec,
    path: PathBuf,
    cut: Option<TektonCut>,
    source_identity: [u8; 32],
    /// `PxScale::y` that makes the font's own cap height exactly one cell unit.
    cap_scale: f32,
    /// The cut's fitted horizontal scale (see [`CutFit::x_scale`]).
    x_scale: f32,
    /// Cell units the outline is grown by to become the fill
    /// ([`CutFit::grow`]).
    grow: f32,

    cache: HashMap<(char, u32, u32, BankPalette, CellFormat), Option<Cell>>,
    atlases: Option<AtlasCache>,
    /// Glyphs whose silhouette overflowed the 32-unit cell and were squeezed
    /// further to fit, with the worst factor applied.
    clamped: usize,
    worst_clamp: f32,
}

impl std::fmt::Debug for GlyphFont {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GlyphFont")
            .field("path", &self.path)
            .field("cut", &self.cut)
            .field("x_scale", &self.x_scale)
            .field("grow", &self.grow)
            .field("cached", &self.cache.len())
            .finish()
    }
}

impl GlyphFont {
    /// Read a font file and put it on the shipped fill's geometry.
    ///
    /// `cut` names the family member, whose fitted horizontal scale and growth
    /// are used. `None` is a face the user named that is not one of the
    /// family's own files: it is drawn at scale 1.0 with no growth, which is
    /// the honest thing to do for a face this note never measured.
    pub fn load(path: &Path, cut: Option<TektonCut>) -> io::Result<Self> {
        let size = std::fs::metadata(path)?.len();
        if size > MAX_FONT_BYTES {
            return Err(invalid(format!(
                "{} is {size} bytes, above the {MAX_FONT_BYTES} byte cap",
                path.display()
            )));
        }
        let bytes = std::fs::read(path)?;
        Self::from_bytes(bytes, path, cut)
    }

    /// Calibrate an already-read font file.
    pub fn from_bytes(bytes: Vec<u8>, path: &Path, cut: Option<TektonCut>) -> io::Result<Self> {
        let mut source_digest = lycoris_core::digest::Digest::new();
        source_digest.update(&bytes);
        let source_identity = source_digest.finish();
        let font = FontVec::try_from_vec(bytes).map_err(|error| {
            invalid(format!("{} is not a usable font: {error}", path.display()))
        })?;
        // The cap height is measured off the file's own 'H' rather than taken
        // from OS/2, so a face with no capital-height field still calibrates.
        let probe = 1000.0f32;
        let id = font.glyph_id('H');
        let outlined = font
            .outline_glyph(id.with_scale_and_position(PxScale::from(probe), point(0.0, 0.0)))
            .ok_or_else(|| {
                invalid(format!(
                    "{} has no outline for 'H'; a message font is calibrated from its cap height",
                    path.display()
                ))
            })?;
        let cap = outlined.px_bounds().height();
        if !(cap.is_finite() && cap > 1.0) {
            return Err(invalid(format!(
                "{}'s 'H' has no measurable cap height",
                path.display()
            )));
        }
        let (x_scale, grow) = cut.map_or((1.0, 0.0), |cut| (cut.x_scale(), cut.grow()));
        Ok(Self {
            font,
            path: path.to_path_buf(),
            cut,
            source_identity,
            cap_scale: probe / cap,
            x_scale,
            grow,
            cache: HashMap::new(),
            atlases: Some(AtlasCache::default()),
            clamped: 0,
            worst_clamp: 1.0,
        })
    }

    /// Pixel identity for shared atlas publication. A file path is not an
    /// identity: different bytes or fit rules must invalidate retained texels.
    #[must_use]
    pub fn pixel_identity(&self) -> [u8; 32] {
        let mut digest = lycoris_core::digest::Digest::new();
        digest.update(b"lycoris-outline-font-pixels-v1\0");
        digest.update(&self.source_identity);
        digest.update(&self.cap_scale.to_bits().to_le_bytes());
        digest.update(&self.x_scale.to_bits().to_le_bytes());
        digest.update(&self.grow.to_bits().to_le_bytes());
        digest.update(&self.cut.map_or(0, |cut| cut as u32 + 1).to_le_bytes());
        digest.finish()
    }

    /// Compose each requested atlas without retaining its pixels. Glyph cells
    /// still cache normally, providing the original assembly path for memory
    /// and performance comparisons against atlas reuse in the same process.
    #[must_use]
    pub fn without_atlas_cache(mut self) -> Self {
        self.atlases = None;
        self
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[must_use]
    pub fn cut(&self) -> Option<TektonCut> {
        self.cut
    }

    /// A one-line description for the report and the settings panel.
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "{}: fill cap height {FILL_CAP_HEIGHT:.2} cell units, horizontal scale {:.4}, \
             outline grown {:+.2} cell units, ring {OUTLINE_RING:.3} cell units, each glyph \
             scaled and placed on the shipped art's own fill box, {} cell(s) cached, {} \
             glyph(s) squeezed to fit the cell (worst {:.3})",
            self.path.display(),
            self.x_scale,
            self.grow,
            self.cache.len(),
            self.clamped,
            self.worst_clamp
        )
    }

    /// How many glyphs of the mapped table this font can actually outline.
    #[must_use]
    pub fn mapped_glyphs(&self) -> usize {
        GLYPH_CHARS
            .iter()
            .filter(|&&(_, ch)| self.font.glyph_id(ch).0 != 0)
            .count()
    }

    /// Prepare the bounded mapped repertoire while its font assets load.
    /// Uses the same cells as an atlas request, including absent-outline
    /// entries, so the first animated window does not rasterise new glyphs.
    pub fn prepare_mapped_cells(
        &mut self,
        scale: [u32; 2],
        palette: BankPalette,
        format: CellFormat,
    ) -> io::Result<usize> {
        if scale.iter().any(|&axis| axis == 0 || axis > MAX_CELL_SCALE) {
            return Err(invalid("prepared cell scale is outside the atlas limit"));
        }
        let mut chars: Vec<_> = GLYPH_CHARS.iter().map(|&(_, ch)| ch).collect();
        chars.sort_unstable();
        chars.dedup();
        if chars.len() > MAX_CACHED_CELLS {
            return Err(invalid("mapped repertoire exceeds the glyph-cell cache"));
        }
        let cached_palette = match format {
            CellFormat::Colour => palette,
            CellFormat::SignedDistance => BankPalette::DIALOGUE,
        };
        let missing = chars
            .iter()
            .filter(|&&ch| {
                !self
                    .cache
                    .contains_key(&(ch, scale[0], scale[1], cached_palette, format))
            })
            .count();
        if self.cache.len() + missing > MAX_CACHED_CELLS {
            self.cache.clear();
        }
        for ch in &chars {
            self.cell(*ch, scale, palette, format)?;
        }
        Ok(chars.len())
    }

    /// Rasterise one character into a `32*scale[0]` by `32*scale[1]` cell.
    ///
    /// `None` is a character this font has no outline for — a space, or a mark
    /// it does not carry — and the caller keeps the shipped tile for it.
    fn cell(
        &mut self,
        ch: char,
        scale: [u32; 2],
        palette: BankPalette,
        format: CellFormat,
    ) -> io::Result<Option<&Cell>> {
        // A field's texels do not contain colour: its palette travels with
        // the atlas and is reconstructed by the shader. Colour cells retain
        // the complete palette rather than a lossy palette tag.
        let cached_palette = match format {
            CellFormat::Colour => palette,
            CellFormat::SignedDistance => BankPalette::DIALOGUE,
        };
        let key = (ch, scale[0], scale[1], cached_palette, format);
        if !self.cache.contains_key(&key) {
            if self.cache.len() >= MAX_CACHED_CELLS {
                self.cache.clear();
            }
            let built = self.build_cell(ch, scale, palette, format)?;
            self.cache.insert(key, built);
        }
        Ok(self.cache.get(&key).and_then(Option::as_ref))
    }

    /// The internal grid's texels per cell unit: at least [`RASTER_SCALE`] and
    /// a multiple of both axes' cell scales, so the box filter down to the cell
    /// is an exact integer decimation.
    fn raster_scale(scale: [u32; 2]) -> u32 {
        let mut grid = RASTER_SCALE.max(scale[0]).max(scale[1]);
        while !grid.is_multiple_of(scale[0]) || !grid.is_multiple_of(scale[1]) {
            grid = grid.saturating_add(1);
        }
        grid
    }

    fn build_cell(
        &mut self,
        ch: char,
        scale: [u32; 2],
        palette: BankPalette,
        format: CellFormat,
    ) -> io::Result<Option<Cell>> {
        let Some((field, side, grid)) = self.glyph_field(ch, scale)? else {
            return Ok(None);
        };
        Ok(Some(match format {
            CellFormat::Colour => self.paint(&field, side, grid, scale, palette),
            CellFormat::SignedDistance => self.store_field(&field, side, grid, scale),
        }))
    }

    /// Draw one character at the measured cell geometry and take the exact
    /// Euclidean distance transform of it: the single rasterisation both cell
    /// formats are built from, with its internal grid and side length.
    fn glyph_field(
        &mut self,
        ch: char,
        scale: [u32; 2],
    ) -> io::Result<Option<(Field, usize, u32)>> {
        let id = self.font.glyph_id(ch);
        if id.0 == 0 {
            return Ok(None);
        }
        let grid = Self::raster_scale(scale);
        let side = usize::try_from(grid)
            .ok()
            .and_then(|grid| grid.checked_mul(TILE_WIDTH))
            .ok_or_else(|| invalid("raster grid overflows"))?;
        let g = grid as f32;
        // The cut's own outline is the shipped fill grown by `grow`, so it is
        // drawn at the fill's cap height less twice that growth, and its ink
        // box is placed inside the fill's own by the same amount.
        let contour_cap = (FILL_CAP_HEIGHT - 2.0 * self.grow).max(1.0);
        // The cut's contour box in **cell units** at the global calibration,
        // with the pen at x = 0 and the baseline at y = 0. Everything below is
        // solved from this and from the shipped art, in cell units, and only
        // multiplied by `g` at the end.
        let base = PxScale {
            x: self.cap_scale * contour_cap * 2.0 * self.x_scale,
            y: self.cap_scale * contour_cap,
        };
        let Some(contour) = Self::contour_box(&self.font, id, base) else {
            return Ok(None);
        };
        let mut plan = self.placement(ch, contour);
        // Two passes: the first checks the silhouette against the 32-unit cell
        // and squeezes a glyph that would overrun it, the second draws. With
        // the shipped art's own box the first pass never fires — the art fits
        // its own cell — so this only guards the fallback rule and a face the
        // table does not cover.
        for pass in 0..2 {
            let width =
                (contour[1] - contour[0]) * plan.horizontal / self.x_scale.max(f32::EPSILON);
            let outer = self.grow + OUTLINE_RING;
            let right = plan.ink_left + width + outer;
            if pass == 0 && right > TILE_WIDTH as f32 && width > 0.0 {
                let room = (TILE_WIDTH as f32 - outer - plan.ink_left).max(0.5);
                let tighter = plan.horizontal * (room / width);
                self.clamped += 1;
                self.worst_clamp = self
                    .worst_clamp
                    .min(tighter / self.x_scale.max(f32::EPSILON));
                plan.horizontal = tighter;
                continue;
            }
            let px = PxScale {
                x: self.cap_scale * contour_cap * g * 2.0 * plan.horizontal,
                y: self.cap_scale * contour_cap * g * plan.vertical,
            };
            // The contour's own ink box, at this glyph's own scales, is put on
            // `ink_left` and `ink_bottom`; the outline already carries its own
            // bearing, so this is one translation of the pen.
            let scaled_left = contour[0] * plan.horizontal / self.x_scale.max(f32::EPSILON);
            let scaled_bottom = contour[3] * plan.vertical;
            let dx = (plan.ink_left - scaled_left) * g;
            let dy = (plan.ink_bottom - scaled_bottom) * g;
            let Some(outlined) = self
                .font
                .outline_glyph(id.with_scale_and_position(px, point(dx, dy)))
            else {
                return Ok(None);
            };
            return Ok(Some((self.field_of(&outlined, side), side, grid)));
        }
        Ok(None)
    }

    /// Where one glyph's contour goes, in cell units.
    ///
    /// The default is the **per-glyph fit**: [`SHIPPED_FILL`] carries the
    /// shipped art's own fill box for this glyph, and the scales and offsets
    /// that put the cut's contour on it are solved here, from that box and the
    /// cut's own contour. When the table does not name the glyph, or its box
    /// is degenerate, the fallback is the one-rule placement: the global
    /// horizontal scale, one baseline and [`PEN_ORIGIN`] plus the cut's own
    /// bearing.
    fn placement(&self, ch: char, contour: [f32; 4]) -> Placement {
        let fallback = || Placement {
            horizontal: self.x_scale,
            vertical: 1.0,
            // `PEN_ORIGIN` plus the cut's own bearing, floored at zero.
            ink_left: PEN_ORIGIN + self.grow + contour[0].max(0.0),
            ink_bottom: FILL_BOTTOM - self.grow - BASELINE_RISE + contour[3],
        };
        let Some(row) = shipped_fill_for(ch) else {
            return fallback();
        };
        let (width, height) = (contour[1] - contour[0], contour[3] - contour[2]);
        let want_width = row.fill[1] - row.fill[0] - 2.0 * self.grow;
        let want_height = row.fill[3] - row.fill[2] - 2.0 * self.grow;
        if !(width > 0.0 && height > 0.0 && want_width > 0.0 && want_height > 0.0) {
            return fallback();
        }
        // The rail is a guard against a degenerate face, not a tuning knob: no
        // glyph of the family's own cuts comes near it (the widest ask is `\`
        // at 1.87 and the narrowest `1` at 0.57).
        let rail = |value: f32| value.clamp(FIT_SCALE_MIN, FIT_SCALE_MAX);
        Placement {
            horizontal: self.x_scale * rail(want_width / width),
            vertical: rail(want_height / height),
            ink_left: row.fill[0] + self.grow,
            ink_bottom: row.fill[3] - self.grow,
        }
    }

    /// The cut's contour box in **cell units** at `px`, with the pen at x = 0
    /// and the baseline at y = 0: `[left, right, top, bottom]`, y down.
    ///
    /// Taken from the outline's own unscaled bounds, so it is exact:
    /// `OutlinedGlyph::px_bounds` floors and ceils to whole texels, which would
    /// put a staircase into both the scale and the offset.
    fn contour_box(font: &FontVec, id: ab_glyph::GlyphId, px: PxScale) -> Option<[f32; 4]> {
        let height = font.height_unscaled();
        if !(height.is_finite() && height > 0.0) {
            return None;
        }
        let outline = font.outline(id)?;
        let (horizontal, vertical) = (px.x / height, px.y / height);
        // ab_glyph's own `px_bounds` maps unscaled y through `-vertical`, which
        // flips the font's y-up box into the cell's y-down one.
        let (one, two) = (
            outline.bounds.min.y * -vertical,
            outline.bounds.max.y * -vertical,
        );
        let out = [
            outline.bounds.min.x * horizontal,
            outline.bounds.max.x * horizontal,
            one.min(two),
            one.max(two),
        ];
        out.iter().all(|value| value.is_finite()).then_some(out)
    }

    /// The cut's own left side bearing for one character, in **cell columns**
    /// at the global scale and floored at zero exactly as the fallback rule
    /// floors it.
    ///
    /// Under the fallback rule a glyph's fill begins at [`PEN_ORIGIN`] plus
    /// this. `None` is a character this font has no outline for.
    #[must_use]
    pub fn bearing(&self, ch: char) -> Option<f32> {
        self.contour(ch).map(|box_| box_[0].max(0.0))
    }

    /// The cut's contour box for one character, in cell units at the global
    /// calibration, with the pen at x = 0 and the baseline at y = 0.
    #[must_use]
    pub fn contour(&self, ch: char) -> Option<[f32; 4]> {
        let id = self.font.glyph_id(ch);
        if id.0 == 0 {
            return None;
        }
        let contour_cap = (FILL_CAP_HEIGHT - 2.0 * self.grow).max(1.0);
        Self::contour_box(
            &self.font,
            id,
            PxScale {
                x: self.cap_scale * contour_cap * 2.0 * self.x_scale,
                y: self.cap_scale * contour_cap,
            },
        )
    }

    /// The exact Euclidean signed distance, in internal texels, to the drawn
    /// outline's own 50% level. Shared by both cell formats, so the colour
    /// raster and the field are the same transform of the same rasterisation.
    fn field_of(&self, outlined: &ab_glyph::OutlinedGlyph, side: usize) -> Field {
        let bounds = outlined.px_bounds();
        let mut coverage = vec![0.0f32; side * side];
        let (ox, oy) = (bounds.min.x, bounds.min.y);
        outlined.draw(|x, y, value| {
            let px = ox + x as f32;
            let py = oy + y as f32;
            if px < 0.0 || py < 0.0 {
                return;
            }
            let (px, py) = (px as usize, py as usize);
            if px >= side || py >= side {
                return;
            }
            if let Some(slot) = coverage.get_mut(py * side + px) {
                *slot = slot.max(value);
            }
        });
        Field::from_coverage(&coverage, side, side)
    }

    fn store_field(&self, field: &Field, side: usize, grid: u32, scale: [u32; 2]) -> Cell {
        let g = grid as f32;
        let width = TILE_WIDTH * scale[0] as usize;
        let height = TILE_HEIGHT * scale[1] as usize;
        let (step_x, step_y) = (g / scale[0] as f32, g / scale[1] as f32);
        let mut pixels = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                // The texel's centre, in internal texels, then in the internal
                // grid's own sample space (sample i is at i + 0.5).
                let ix = (x as f32 + 0.5) * step_x - 0.5;
                let iy = (y as f32 + 0.5) * step_y - 0.5;
                let outline = field.sample(ix, iy, side, side);
                pixels.push([encode_distance(outline / g - self.grow), 0, 0, 0]);
            }
        }
        Cell { pixels }
    }

    fn paint(
        &self,
        field: &Field,
        side: usize,
        grid: u32,
        scale: [u32; 2],
        palette: BankPalette,
    ) -> Cell {
        let g = grid as f32;
        let fill = field.threshold(self.grow * g);
        let silhouette = field.threshold((self.grow + OUTLINE_RING) * g);
        // The box filter down to the cell is what antialiases the two regions,
        // so the cell's own texel density is the only place the edge softens —
        // "sharp at the picture's scale, shaped like the original".
        let step = [grid / scale[0], grid / scale[1]];
        let width = TILE_WIDTH * scale[0] as usize;
        let height = TILE_HEIGHT * scale[1] as usize;
        let cut_at = CELL_LEFT * scale[0] as f32;
        let mut pixels = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                if (x as f32) < cut_at {
                    pixels.push([0u8; 4]);
                    continue;
                }
                let f = box_average(&fill, side, x, y, step);
                let s = box_average(&silhouette, side, x, y, step);

                let channel = |low: u8, high: u8| {
                    let low = f32::from(low);
                    low + f * (f32::from(high) - low)
                };
                let (rgb, alpha_scale) = if f <= 0.0 {
                    (
                        [palette.outline[0], palette.outline[1], palette.outline[2]],
                        f32::from(palette.outline[3]),
                    )
                } else {
                    (
                        [
                            channel(palette.fill_low[0], palette.fill_high[0]).round() as u8,
                            channel(palette.fill_low[1], palette.fill_high[1]).round() as u8,
                            channel(palette.fill_low[2], palette.fill_high[2]).round() as u8,
                        ],
                        channel(palette.fill_low[3], palette.fill_high[3]),
                    )
                };
                let alpha = (s * alpha_scale).round() as u8;
                let [r, g, b] = if alpha == 0 { [0, 0, 0] } else { rgb };
                pixels.push([r, g, b, alpha]);
            }
        }
        Cell { pixels }
    }
}

/// The mean of the `step[0] x step[1]` internal texels one cell texel covers.
fn box_average(mask: &[bool], side: usize, x: usize, y: usize, step: [u32; 2]) -> f32 {
    let (sx, sy) = (step[0] as usize, step[1] as usize);
    let mut total = 0u32;
    for dy in 0..sy {
        let row = (y * sy + dy) * side;
        for dx in 0..sx {
            if mask.get(row + x * sx + dx).copied().unwrap_or(false) {
                total += 1;
            }
        }
    }
    let count = (sx * sy) as f32;
    if count > 0.0 {
        total as f32 / count
    } else {
        0.0
    }
}

impl Field {
    /// The signed distance, in internal texels, to the 50% level of an
    /// antialiased coverage map. Negative inside.
    fn from_coverage(coverage: &[f32], width: usize, height: usize) -> Self {
        let inked: Vec<bool> = coverage.iter().map(|&value| value >= 0.5).collect();
        let outside = euclidean_distance(&inked, width, height, false);
        let inside = euclidean_distance(&inked, width, height, true);
        let values = outside
            .into_iter()
            .zip(inside)
            .map(|(out, into)| out - into)
            .collect();
        Self { values }
    }

    /// Bilinear sample at a fractional index, clamped at the borders.
    ///
    /// Sample `(i, j)` is the field at index `(i, j)`; the caller converts a
    /// cell texel centre into this space.
    fn sample(&self, x: f32, y: f32, width: usize, height: usize) -> f32 {
        if width == 0 || height == 0 {
            return 0.0;
        }
        let clamp = |value: f32, high: usize| value.clamp(0.0, (high - 1) as f32);
        let (x, y) = (clamp(x, width), clamp(y, height));
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as usize, y0 as usize);
        let x1 = (x0 + 1).min(width - 1);
        let y1 = (y0 + 1).min(height - 1);
        let at = |x: usize, y: usize| self.values.get(y * width + x).copied().unwrap_or(0.0);
        let top = at(x0, y0) + (at(x1, y0) - at(x0, y0)) * fx;
        let bottom = at(x0, y1) + (at(x1, y1) - at(x0, y1)) * fx;
        top + (bottom - top) * fy
    }

    /// The shape offset outward by `radius` internal texels; a negative radius
    /// erodes it.
    fn threshold(&self, radius: f32) -> Vec<bool> {
        self.values
            .iter()
            .map(|&distance| distance <= radius)
            .collect()
    }
}

/// Euclidean distance from every cell to the nearest set (or, with `invert`,
/// clear) cell, by Felzenszwalb and Huttenlocher's exact two-pass transform.
fn euclidean_distance(mask: &[bool], width: usize, height: usize, invert: bool) -> Vec<f32> {
    const FAR: f32 = 1.0e12;
    let mut field: Vec<f32> = mask
        .iter()
        .map(|&set| if set != invert { 0.0 } else { FAR })
        .collect();
    let mut column = vec![0.0f32; height.max(width)];
    let mut scratch = Scratch::new(height.max(width));
    for y in 0..height {
        let row = y * width;
        for (x, slot) in column.iter_mut().enumerate().take(width) {
            *slot = field.get(row + x).copied().unwrap_or(FAR);
        }
        scratch.transform(&mut column[..width]);
        for (x, value) in column.iter().enumerate().take(width) {
            if let Some(slot) = field.get_mut(row + x) {
                *slot = *value;
            }
        }
    }
    for x in 0..width {
        for (y, slot) in column.iter_mut().enumerate().take(height) {
            *slot = field.get(y * width + x).copied().unwrap_or(FAR);
        }
        scratch.transform(&mut column[..height]);
        for (y, value) in column.iter().enumerate().take(height) {
            if let Some(slot) = field.get_mut(y * width + x) {
                *slot = *value;
            }
        }
    }
    field.iter().map(|value| value.max(0.0).sqrt()).collect()
}

/// The parabola stack the 1-D transform walks, reused across rows.
struct Scratch {
    parabola: Vec<usize>,
    boundary: Vec<f32>,
    source: Vec<f32>,
}

impl Scratch {
    fn new(length: usize) -> Self {
        Self {
            parabola: vec![0; length + 1],
            boundary: vec![0.0; length + 2],
            source: vec![0.0; length + 1],
        }
    }

    /// The squared-distance lower envelope of `values`, in place.
    fn transform(&mut self, values: &mut [f32]) {
        let n = values.len();
        if n == 0 {
            return;
        }
        self.source.clear();
        self.source.extend_from_slice(values);
        let f = &self.source;
        let mut k = 0usize;
        if let Some(slot) = self.parabola.get_mut(0) {
            *slot = 0;
        }
        if let Some(slot) = self.boundary.get_mut(0) {
            *slot = f32::NEG_INFINITY;
        }
        if let Some(slot) = self.boundary.get_mut(1) {
            *slot = f32::INFINITY;
        }
        for q in 1..n {
            let mut s;
            loop {
                let p = self.parabola.get(k).copied().unwrap_or(0);
                let fq = f.get(q).copied().unwrap_or(0.0);
                let fp = f.get(p).copied().unwrap_or(0.0);
                let (q2, p2) = ((q * q) as f32, (p * p) as f32);
                s = ((fq + q2) - (fp + p2)) / (2.0 * q as f32 - 2.0 * p as f32);
                if k > 0 && s <= self.boundary.get(k).copied().unwrap_or(f32::NEG_INFINITY) {
                    k -= 1;
                } else {
                    break;
                }
            }
            k += 1;
            if let Some(slot) = self.parabola.get_mut(k) {
                *slot = q;
            }
            if let Some(slot) = self.boundary.get_mut(k) {
                *slot = s;
            }
            if let Some(slot) = self.boundary.get_mut(k + 1) {
                *slot = f32::INFINITY;
            }
        }
        k = 0;
        for q in 0..n {
            while self.boundary.get(k + 1).copied().unwrap_or(f32::INFINITY) < q as f32 {
                k += 1;
            }
            let p = self.parabola.get(k).copied().unwrap_or(0);
            let d = q as f32 - p as f32;
            if let Some(slot) = values.get_mut(q) {
                *slot = d * d + f.get(p).copied().unwrap_or(0.0);
            }
        }
    }
}

// ------------------------------------------------------------- the atlases --

/// The pixels one atlas cell contributes and where they came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellSource {
    /// Rasterised from the outline font.
    Outline,
    /// The shipped tile, point-sampled up to the cell scale.
    ShippedTile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AtlasRequest {
    pub bank: usize,
    pub first: usize,
    pub count: usize,
    pub columns: u32,
    pub key: TextureKey,

    pub cell_scale: [u32; 2],
    /// What an **outline-font** cell holds. A shipped-tile cell is always
    /// colour, whichever this is, and `Colour` with no font is the shipped
    /// atlas byte for byte.
    pub format: CellFormat,
}

/// Build one page's atlas with outline-font cells wherever the table names a
/// character this font can draw, and the shipped tile everywhere else.
///
/// The layout is [`crate::overlay::font_page_atlas`]'s exactly — row-major
/// cells, `columns` wide, no padding — only at `cell_scale` texels per cell
/// unit in each axis, so [`crate::overlay::atlas_uv`] addresses the same
/// window (it is a function of the cell *index*, not of its texel size) and no
/// quad, UV or advance changes.
pub fn font_page_atlas_scaled(
    tiles: &TilePage,
    clut: &lycoris_formats::font::Clut,
    request: &AtlasRequest,
    glyphs: Option<&mut GlyphFont>,
) -> io::Result<(OverlayImage, Vec<CellSource>)> {
    let Some(font) = glyphs else {
        return assemble_font_page_atlas(tiles, clut, request, None);
    };
    if let Some(atlas) = font
        .atlases
        .as_mut()
        .and_then(|cache| cache.get(tiles, clut, request))
    {
        return Ok(atlas);
    }
    let (image, sources) = assemble_font_page_atlas(tiles, clut, request, Some(font))?;
    if let Some(cache) = &mut font.atlases {
        cache.insert(tiles, clut, request, &image, &sources);
    }
    Ok((image, sources))
}

fn assemble_font_page_atlas(
    tiles: &TilePage,
    clut: &lycoris_formats::font::Clut,
    request: &AtlasRequest,
    glyphs: Option<&mut GlyphFont>,
) -> io::Result<(OverlayImage, Vec<CellSource>)> {
    let &AtlasRequest {
        bank,
        first,
        count,
        columns,
        key,
        cell_scale,
        format,
    } = request;
    if columns == 0 || count == 0 {
        return Err(invalid("font atlas needs at least one column and one tile"));
    }
    let [scale_x, scale_y] = cell_scale;
    if scale_x == 0 || scale_y == 0 || scale_x > MAX_CELL_SCALE || scale_y > MAX_CELL_SCALE {
        return Err(invalid(format!(
            "cell scale {scale_x}x{scale_y} is outside 1..={MAX_CELL_SCALE}"
        )));
    }
    let side_w = TILE_WIDTH * scale_x as usize;
    let side_h = TILE_HEIGHT * scale_y as usize;
    let rows = u32::try_from(count.div_ceil(columns as usize))
        .map_err(|_| invalid("font atlas row count overflows"))?;
    let width = columns
        .checked_mul(u32::try_from(side_w).map_err(|_| invalid("cell width overflows"))?)
        .ok_or_else(|| invalid("font atlas width overflows"))?;
    let height = rows
        .checked_mul(u32::try_from(side_h).map_err(|_| invalid("cell height overflows"))?)
        .ok_or_else(|| invalid("font atlas height overflows"))?;
    let texels = usize::try_from(u64::from(width) * u64::from(height))
        .map_err(|_| invalid("font atlas size overflows"))?;
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(texels).map_err(io::Error::other)?;
    pixels.resize(texels, [0u8; 4]);
    let mut sources = Vec::new();
    sources.try_reserve(count).map_err(io::Error::other)?;
    let mut glyphs = glyphs;
    // The raster reproduces the *requested* bank's palette, exactly as the
    // shipped-tile arm below samples the requested bank's entries.
    let palette = BankPalette::from_clut(clut, bank)?;

    for cell in 0..count {
        let index = first + cell;
        let column = (cell % columns as usize) * side_w;
        let row = (cell / columns as usize) * side_h;
        let mut drawn = false;
        if let Some(font) = glyphs.as_deref_mut()
            && let Some(ch) = slot_char(tiles.page, tiles.half, index)
            && let Some(built) = font.cell(ch, cell_scale, palette, format)?
        {
            for y in 0..side_h {
                for x in 0..side_w {
                    let source = built
                        .pixels
                        .get(y * side_w + x)
                        .copied()
                        .ok_or_else(|| invalid("rasterised cell is short"))?;
                    let at = (row + y) * width as usize + column + x;
                    *pixels
                        .get_mut(at)
                        .ok_or_else(|| invalid("font atlas cell outside the image"))? = source;
                }
            }
            sources.push(CellSource::Outline);
            drawn = true;
        }
        if !drawn {
            // The shipped tile, point-sampled: at `cell_scale` 1 this is
            // byte-for-byte `overlay::font_page_atlas`'s own cell.
            let tile = tiles.image(
                index,
                clut,
                bank,
                lycoris_formats::fis::AlphaScale::GsStored,
            )?;
            for y in 0..side_h {
                for x in 0..side_w {
                    let source = tile
                        .pixels
                        .get((y / scale_y as usize) * TILE_WIDTH + x / scale_x as usize)
                        .copied()
                        .ok_or_else(|| invalid("font tile is shorter than 32x32"))?;
                    let at = (row + y) * width as usize + column + x;
                    *pixels
                        .get_mut(at)
                        .ok_or_else(|| invalid("font atlas cell outside the image"))? = source;
                }
            }
            sources.push(CellSource::ShippedTile);
        }
    }

    let sdf = match format {
        CellFormat::Colour => None,
        CellFormat::SignedDistance => Some(crate::overlay::SdfAtlas {
            palette,
            columns,
            rows,
            field: sources
                .iter()
                .map(|&source| source == CellSource::Outline)
                .collect(),
        }),
    };
    Ok((
        OverlayImage {
            key,
            dimensions: [width, height],
            pixels: pixels.into(),
            sdf,
        },
        sources,
    ))
}

// ------------------------------------------- fields from the shipped tiles --

/// Internal texels per tile texel when a shipped tile is turned into a field.
const TILE_FIELD_GRID: usize = 8;

/// One shipped tile as a [`CellFormat::SignedDistance`] cell: the signed
/// distance to the tile's own fill edge, in cell units, at `scale` texels per
/// cell unit.
///
/// A glyph tile is a ramp, not a picture: index 0 is outside, 1 to 8 fade
/// into the solid ring and 9 to 15 are the fill from its edge to its body
/// ([`BankPalette`]). So `(index - 8) / 7` is how much of a texel the fill
/// covers. That coverage is interpolated smoothly onto a grid
/// [`TILE_FIELD_GRID`] times finer, cut at one half, and measured with the
/// same exact transform the outline font's cells use. The ring is drawn by
/// the shader at [`OUTLINE_RING`] from that edge, as it is for an outline
/// cell. `None` is a tile with no fill, which stays a tile.
#[must_use]
pub fn tile_field_cell(indices: &[u8], scale: [u32; 2]) -> Option<Vec<[u8; 4]>> {
    if indices.len() != TILE_WIDTH * TILE_HEIGHT
        || !indices.iter().any(|&index| index > 8)
        || scale.contains(&0)
    {
        return None;
    }
    let coverage = |x: isize, y: isize| -> f32 {
        let x = x.clamp(0, TILE_WIDTH as isize - 1) as usize;
        let y = y.clamp(0, TILE_HEIGHT as isize - 1) as usize;
        let index = indices.get(y * TILE_WIDTH + x).copied().unwrap_or(0);
        f32::from(index.saturating_sub(8)) / 7.0
    };
    // Catmull-Rom weights for the four samples around a fraction.
    let weights = |t: f32| {
        [
            ((-t + 2.0) * t - 1.0) * t * 0.5,
            ((3.0 * t - 5.0) * t * t + 2.0) * 0.5,
            ((-3.0 * t + 4.0) * t + 1.0) * t * 0.5,
            (t - 1.0) * t * t * 0.5,
        ]
    };
    let grid = TILE_FIELD_GRID;
    let (width, height) = (TILE_WIDTH * grid, TILE_HEIGHT * grid);
    let mut fine = Vec::with_capacity(width * height);
    for y in 0..height {
        let v = (y as f32 + 0.5) / grid as f32 - 0.5;
        let (y0, wy) = (v.floor(), weights(v - v.floor()));
        for x in 0..width {
            let u = (x as f32 + 0.5) / grid as f32 - 0.5;
            let (x0, wx) = (u.floor(), weights(u - u.floor()));
            let mut value = 0.0;
            for (j, wy) in wy.iter().enumerate() {
                for (i, wx) in wx.iter().enumerate() {
                    value += wy
                        * wx
                        * coverage(x0 as isize + i as isize - 1, y0 as isize + j as isize - 1);
                }
            }
            fine.push(value);
        }
    }
    let field = Field::from_coverage(&fine, width, height);
    let (out_w, out_h) = (
        TILE_WIDTH * scale[0] as usize,
        TILE_HEIGHT * scale[1] as usize,
    );
    let (step_x, step_y) = (grid as f32 / scale[0] as f32, grid as f32 / scale[1] as f32);
    let mut pixels = Vec::with_capacity(out_w * out_h);
    for y in 0..out_h {
        for x in 0..out_w {
            let ix = (x as f32 + 0.5) * step_x - 0.5;
            let iy = (y as f32 + 0.5) * step_y - 0.5;
            let distance = field.sample(ix, iy, width, height) / grid as f32;
            pixels.push([encode_distance(distance), 0, 0, 0]);
        }
    }
    Some(pixels)
}

/// Texels per cell unit of a field made from a shipped tile: the outline
/// font's own default.
pub const TILE_FIELD_SCALE: [u32; 2] = [DEFAULT_CELL_SCALE, DEFAULT_CELL_SCALE * CELL_ASPECT];

/// Cap on the tile fields kept in memory, in cells.
const MAX_TILE_FIELDS: usize = 16 * 1024;

type TileFields = HashMap<(Vec<u8>, [u32; 2]), Option<std::sync::Arc<[[u8; 4]]>>>;

/// Every tile field made or loaded so far, by the tile's own 512 bytes and
/// the scale. A tile is measured once, here or in the bake, never per frame.
static TILE_FIELDS: LazyLock<std::sync::Mutex<TileFields>> =
    LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

/// The four-bit indices of a tile's bytes, low half first.
fn tile_indices(tile: &[u8]) -> Vec<u8> {
    tile.iter()
        .flat_map(|&byte| [byte & 0x0F, byte >> 4])
        .collect()
}

/// [`tile_field_cell`] of a tile's 512 bytes, kept after its first use.
#[must_use]
pub fn tile_field(tile: &[u8], scale: [u32; 2]) -> Option<std::sync::Arc<[[u8; 4]]>> {
    let key = (tile.to_vec(), scale);
    if let Ok(held) = TILE_FIELDS.lock()
        && let Some(found) = held.get(&key)
    {
        return found.clone();
    }
    let built = tile_field_cell(&tile_indices(tile), scale).map(std::sync::Arc::from);
    if let Ok(mut held) = TILE_FIELDS.lock() {
        if held.len() >= MAX_TILE_FIELDS {
            held.clear();
        }
        held.insert(key, built.clone());
    }
    built
}

/// Hand over a field measured earlier (the bake's) for a tile's 512 bytes:
/// one distance byte per texel, as [`tile_field_cell`] writes its red lane.
pub fn seed_tile_field(tile: &[u8], scale: [u32; 2], distances: &[u8]) {
    let cell: std::sync::Arc<[[u8; 4]]> = distances.iter().map(|&byte| [byte, 0, 0, 0]).collect();
    if let Ok(mut held) = TILE_FIELDS.lock()
        && held.len() < MAX_TILE_FIELDS
    {
        held.insert((tile.to_vec(), scale), Some(cell));
    }
}

/// One shipped tile painted from its distance field at `scale` texels per
/// cell unit, in `palette`'s colours with alpha on the stored scale: the
/// fill inside its edge and the ring out to [`OUTLINE_RING`], each edge
/// softened over one texel. For a drawer with no field shader of its own.
/// `None` is a tile with no fill.
#[must_use]
pub fn tile_colour_cell(
    tile: &[u8],
    scale: [u32; 2],
    palette: BankPalette,
) -> Option<Vec<[u8; 4]>> {
    let field = tile_field(tile, scale)?;
    let width = TILE_WIDTH * scale[0] as usize;
    // One texel of the coarser axis, in cell units.
    let footprint = 1.0 / scale[0].min(scale[1]).max(1) as f32;
    let cut_at = CELL_LEFT * scale[0] as f32;
    let lane =
        |low: u8, high: u8, fill: f32| f32::from(low) + (f32::from(high) - f32::from(low)) * fill;
    Some(
        field
            .iter()
            .enumerate()
            .map(|(at, texel)| {
                if ((at % width) as f32) < cut_at {
                    return [0; 4];
                }
                let distance = decode_distance(texel[0]);
                let fill = (0.5 - distance / footprint).clamp(0.0, 1.0);
                let silhouette = (0.5 - (distance - OUTLINE_RING) / footprint).clamp(0.0, 1.0);
                let (rgb, alpha) = if fill <= 0.0 {
                    (
                        [palette.outline[0], palette.outline[1], palette.outline[2]],
                        f32::from(palette.outline[3]),
                    )
                } else {
                    (
                        [0, 1, 2].map(|at| {
                            lane(palette.fill_low[at], palette.fill_high[at], fill).round() as u8
                        }),
                        lane(palette.fill_low[3], palette.fill_high[3], fill),
                    )
                };
                let alpha = (silhouette * alpha).round() as u8;
                if alpha == 0 {
                    [0; 4]
                } else {
                    [rgb[0], rgb[1], rgb[2], alpha]
                }
            })
            .collect(),
    )
}

/// A run of shipped tiles as a field atlas: every tile with a fill becomes a
/// [`tile_field_cell`], and every other tile is point-sampled up to the cell
/// scale in colour, as the outline font's atlas keeps it. The layout is
/// [`crate::overlay::font_page_atlas`]'s, `cell_scale` times finer.
pub fn tile_field_atlas(
    tiles: &TilePage,
    clut: &lycoris_formats::font::Clut,
    request: &AtlasRequest,
) -> io::Result<OverlayImage> {
    let (image, sources) = assemble_font_page_atlas(tiles, clut, request, None)?;
    let [scale_x, scale_y] = request.cell_scale;
    let (side_w, side_h) = (
        TILE_WIDTH * scale_x as usize,
        TILE_HEIGHT * scale_y as usize,
    );
    let width = image.dimensions[0] as usize;
    let mut pixels = image.pixels.to_vec();
    let mut field = vec![false; sources.len()];
    for (cell, is_field) in field.iter_mut().enumerate() {
        let Some(built) = tiles
            .tile(request.first + cell)
            .and_then(|tile| tile_field(tile, request.cell_scale))
        else {
            continue;
        };
        let column = (cell % request.columns as usize) * side_w;
        let row = (cell / request.columns as usize) * side_h;
        for y in 0..side_h {
            let at = (row + y) * width + column;
            if let (Some(target), Some(source)) = (
                pixels.get_mut(at..at + side_w),
                built.get(y * side_w..(y + 1) * side_w),
            ) {
                target.copy_from_slice(source);
            }
        }
        *is_field = true;
    }
    let rows = u32::try_from(sources.len().div_ceil(request.columns.max(1) as usize))
        .map_err(|_| invalid("font atlas row count overflows"))?;
    Ok(OverlayImage {
        key: image.key,
        dimensions: image.dimensions,
        pixels: pixels.into(),
        sdf: Some(crate::overlay::SdfAtlas {
            palette: BankPalette::from_clut(clut, request.bank)?,
            columns: request.columns,
            rows,
            field,
        }),
    })
}

#[cfg(test)]
#[path = "../tests/unit/font_glyphs/tests.rs"]
mod tests;
