//! The touch controls' icons (plan §6): white, softly shaded silhouettes cut
//! from the item icon page of the user's own disc (file 189 Kods member 36),
//! read off the main thread at attach. Nothing read from the disc ships; the
//! one new shape, the Lock-on crosshair, is drawn into an empty tile of the
//! page with the brush texture of a real tile, so it passes through the same
//! path as the disc's icons. A tile that comes out empty is drawn as the PS2
//! button it sends instead.
use std::{io, path::Path, thread::JoinHandle};

/// The page's tiles the layouts use (§6 "Picked icons").
pub(crate) mod tile {
    pub const ATTACK: u8 = 0;
    /// The drawn crosshair, in an empty slot.
    pub const LOCK_ON: u8 = 31;
    pub const DETAIL: u8 = 41;
    pub const GUARD: u8 = 42;
    pub const TALK: u8 = 46;
    pub const ITEMS: u8 = 51;
    pub const MAP: u8 = 56;
    pub const CAMP: u8 = 59;
    pub const ORDERS: u8 = 60;
    pub const LINK: u8 = 89;
    pub const DOWN: u8 = 117;
    pub const UP: u8 = 118;
    pub const OK: u8 = 119;
    pub const BACK: u8 = 120;
    pub const KICK: u8 = 123;
    pub const CLOCK: u8 = 125;
    pub const VOLTY: u8 = 126;
    pub const VOLTY_BLAST: u8 = 127;
}

const USED: [u8; 18] = [
    tile::ATTACK,
    tile::LOCK_ON,
    tile::DETAIL,
    tile::GUARD,
    tile::TALK,
    tile::ITEMS,
    tile::MAP,
    tile::CAMP,
    tile::ORDERS,
    tile::LINK,
    tile::DOWN,
    tile::UP,
    tile::OK,
    tile::BACK,
    tile::KICK,
    tile::CLOCK,
    tile::VOLTY,
    tile::VOLTY_BLAST,
];
/// Page tiles are 32 texels; each icon is built at 4×.
const TILE: usize = 32;
const CELL: usize = 128;
const COLUMNS: usize = 5;
/// The solid blob whose interior alpha is the custom glyph's brush.
const TEXTURE_TILE: u8 = 52;
/// GS alpha levels the page's tiles use (0..128).
const LEVELS: [u8; 15] = [0, 11, 29, 44, 54, 61, 67, 72, 75, 79, 82, 85, 89, 93, 98];

type Built = Vec<(u8, Vec<[u8; 4]>)>;

#[derive(Default)]
pub(crate) struct TouchIcons {
    loading: Option<JoinHandle<io::Result<Built>>>,
    texture: Option<egui::TextureHandle>,
    /// Each tile's cell in the atlas.
    cells: Vec<(u8, usize)>,
}

impl TouchIcons {
    /// Read the icon page of the disc at `path`.
    pub(crate) fn attach(&mut self, path: &Path) {
        self.detach();
        if !crate::touch_overlay::active() {
            return;
        }
        let path = path.to_owned();
        self.loading = Some(std::thread::spawn(move || {
            let source = lycoris_formats::source::open_source(
                &path,
                lycoris_formats::source::DEFAULT_READ_LIMIT,
            )?;
            build(&page_alpha(source.as_ref())?)
        }));
    }

    pub(crate) fn detach(&mut self) {
        self.loading = None;
        self.texture = None;
        self.cells.clear();
    }

    /// Upload the icons once they are read.
    pub(crate) fn sync(&mut self, ctx: &egui::Context) {
        let Some(loading) = self.loading.take_if(|loading| loading.is_finished()) else {
            return;
        };
        let built = match loading.join() {
            Ok(Ok(built)) => built,
            Ok(Err(error)) => {
                eprintln!("touch controls: icon page unavailable: {error}");
                return;
            }
            Err(_) => {
                eprintln!("touch controls: reading the icon page panicked");
                return;
            }
        };
        let rows = built.len().div_ceil(COLUMNS).max(1);
        let mut atlas =
            egui::ColorImage::filled([COLUMNS * CELL, rows * CELL], egui::Color32::TRANSPARENT);
        self.cells.clear();
        for (cell, (tile, pixels)) in built.into_iter().enumerate() {
            let (x0, y0) = ((cell % COLUMNS) * CELL, (cell / COLUMNS) * CELL);
            for (index, [r, g, b, a]) in pixels.into_iter().enumerate() {
                atlas.pixels[(y0 + index / CELL) * atlas.size[0] + x0 + index % CELL] =
                    egui::Color32::from_rgba_unmultiplied(r, g, b, a);
            }
            self.cells.push((tile, cell));
        }
        self.texture = Some(ctx.load_texture("touch icons", atlas, egui::TextureOptions::LINEAR));
    }

    /// The texture and uv rectangle of `tile`, if it was read and not empty.
    pub(crate) fn get(&self, tile: u8) -> Option<(egui::TextureId, egui::Rect)> {
        let texture = self.texture.as_ref()?;
        let &(_, cell) = self.cells.iter().find(|(id, _)| *id == tile)?;
        let [width, height] = texture.size().map(|side| side as f32);
        let min = egui::pos2(
            ((cell % COLUMNS) * CELL) as f32 / width,
            ((cell / COLUMNS) * CELL) as f32 / height,
        );
        Some((
            texture.id(),
            egui::Rect::from_min_size(min, egui::vec2(CELL as f32 / width, CELL as f32 / height)),
        ))
    }
}

/// The page's GS alpha (0..128) under palette 0, 512×256.
fn page_alpha(source: &dyn lycoris_formats::source::AssetSource) -> io::Result<Page> {
    use crate::live_message::{MAX_PAGE_BYTES, MAX_PAGE_TEXELS};
    use lycoris_engine::message::item_window as law;
    let page = lycoris_session_assets::item_window::read_icon_page(source)?;
    let binding = lycoris_formats::paf::PageBinding {
        psm: page.image(MAX_PAGE_BYTES)?.psm as u8,
        tcc: law::ICON_TCC,
        tfx: law::ICON_TFX,
        four_bit: true,
        clut_block: 0,
        csa: 0,
        nibble: None,
    };
    let rgba = page.rgba(&binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
    let [width, height] = rgba.dimensions.map(|side| side as usize);
    if width < 16 * TILE || height < 8 * TILE {
        return Err(io::Error::other(format!(
            "icon page is {width}x{height}, not 512x256"
        )));
    }
    Ok(Page {
        width,
        alpha: rgba.pixels.iter().map(|pixel| pixel[3]).collect(),
    })
}

/// A page of GS alpha values.
struct Page {
    width: usize,
    alpha: Vec<u8>,
}

impl Page {
    fn tile(&self, tile: u8) -> [u8; TILE * TILE] {
        let (u0, v0) = (usize::from(tile % 16) * TILE, usize::from(tile / 16) * TILE);
        std::array::from_fn(|index| {
            self.alpha[(v0 + index / TILE) * self.width + u0 + index % TILE]
        })
    }
}

fn build(page: &Page) -> io::Result<Built> {
    let brush = brush(&page.tile(TEXTURE_TILE));
    Ok(USED
        .iter()
        .filter_map(|&tile| {
            let alpha = if tile == tile::LOCK_ON {
                crosshair(&brush)
            } else {
                page.tile(tile)
            };
            silhouette(&alpha).map(|pixels| (tile, pixels))
        })
        .collect())
}

/// The brush texture: the solid tile's interior, stretched over the tile.
fn brush(solid: &[u8; TILE * TILE]) -> [u8; TILE * TILE] {
    let inside = |index: usize| solid[index] >= 67;
    let (mut x0, mut y0, mut x1, mut y1) = (TILE, TILE, 0, 0);
    for index in (0..TILE * TILE).filter(|&index| inside(index)) {
        let (x, y) = (index % TILE, index / TILE);
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
    }
    if x0 >= x1 || y0 >= y1 {
        return [85; TILE * TILE];
    }
    std::array::from_fn(|index| {
        let x = x0 + (index % TILE) * (x1 - x0) / TILE;
        let y = y0 + (index / TILE) * (y1 - y0) / TILE;
        let value = solid[y * TILE + x];
        if value >= 67 { value } else { 85 }
    })
}

/// The Lock-on crosshair (`tools/glyphs.py` "lock_on"): a ring, four ticks
/// and a centre dot on the 32-texel grid, given the brush and quantised to
/// the page's alpha levels.
fn crosshair(brush: &[u8; TILE * TILE]) -> [u8; TILE * TILE] {
    const TICKS: [[f32; 4]; 4] = [
        [14.2, 1.0, 17.8, 10.0],
        [14.2, 22.0, 17.8, 31.0],
        [1.0, 14.2, 10.0, 17.8],
        [22.0, 14.2, 31.0, 17.8],
    ];
    let inside = |x: f32, y: f32| {
        let distance = (x - 16.0).hypot(y - 16.0);
        (7.0..=11.0).contains(&distance)
            || distance <= 2.5
            || TICKS
                .iter()
                .any(|[x0, y0, x1, y1]| (*x0..=*x1).contains(&x) && (*y0..=*y1).contains(&y))
    };
    std::array::from_fn(|index| {
        let (x, y) = ((index % TILE) as f32, (index / TILE) as f32);
        let mut covered = 0;
        for sample in 0..64 {
            let (sx, sy) = ((sample % 8) as f32, (sample / 8) as f32);
            covered += u32::from(inside(x + (sx + 0.5) / 8.0, y + (sy + 0.5) / 8.0));
        }
        let coverage = covered as f32 / 64.0;
        if coverage <= 0.02 {
            return 0;
        }
        let value = if coverage < 0.98 {
            coverage * f32::from(brush[index])
        } else {
            f32::from(brush[index])
        };
        *LEVELS
            .iter()
            .min_by(|a, b| {
                (f32::from(**a) - value)
                    .abs()
                    .total_cmp(&(f32::from(**b) - value).abs())
            })
            .unwrap_or(&0)
    })
}

/// Three box passes of `radius` (a Gaussian, near enough).
fn blur(values: &mut [f32], radius: usize) {
    let mut scratch = vec![0.0; values.len()];
    for _ in 0..3 {
        for horizontal in [true, false] {
            for line in 0..CELL {
                for at in 0..CELL {
                    let mut sum = 0.0;
                    for offset in at.saturating_sub(radius)..=(at + radius).min(CELL - 1) {
                        let index = if horizontal {
                            line * CELL + offset
                        } else {
                            offset * CELL + line
                        };
                        sum += values[index];
                    }
                    let index = if horizontal {
                        line * CELL + at
                    } else {
                        at * CELL + line
                    };
                    scratch[index] = sum / (2 * radius + 1) as f32;
                }
            }
            values.copy_from_slice(&scratch);
        }
    }
}

/// One tile as a 128×128 icon, straight RGBA: white, shaded pale grey where
/// the brush is light, with a soft shadow below (§6 "How it is drawn").
/// `None` when the tile holds no shape.
fn silhouette(alpha: &[u8; TILE * TILE]) -> Option<Vec<[u8; 4]>> {
    if !alpha.iter().any(|&value| value >= 40) {
        return None;
    }
    let source: Vec<f32> = (0..CELL * CELL)
        .map(|index| f32::from(alpha[(index / CELL / 4) * TILE + (index % CELL) / 4]))
        .collect();
    let mut shape: Vec<f32> = source
        .iter()
        .map(|&value| if value >= 40.0 { 1.0 } else { value / 40.0 })
        .collect();
    blur(&mut shape, 1);
    let mut tone = source;
    blur(&mut tone, 5);
    let mut shadow = shape.clone();
    blur(&mut shadow, 3);
    let drop = CELL / 45;
    Some(
        (0..CELL * CELL)
            .map(|index| {
                let a = shape[index].clamp(0.0, 1.0);
                let t = ((tone[index] - 62.0) / 30.0).clamp(0.0, 1.0);
                let light = [205.0, 212.0, 222.0].map(|grey: f32| grey + (255.0 - grey) * t);
                let s = index
                    .checked_sub(drop * CELL)
                    .map_or(0.0, |above| shadow[above].clamp(0.0, 1.0) * 0.38);
                let out = a + s * (1.0 - a);
                if out <= 0.0 {
                    return [0; 4];
                }
                let dark = [16.0, 20.0, 36.0];
                let rgb: [f32; 3] =
                    std::array::from_fn(|c| (light[c] * a + dark[c] * s * (1.0 - a)) / out);
                [
                    rgb[0].round() as u8,
                    rgb[1].round() as u8,
                    rgb[2].round() as u8,
                    (out * 255.0).round() as u8,
                ]
            })
            .collect(),
    )
}

#[cfg(test)]
#[path = "../tests/unit/touch_icons.rs"]
mod tests;
