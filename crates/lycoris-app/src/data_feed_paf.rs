//! The Data Feed's generic drawing: any member of the interface's PAF
//! archives, with the 2-D texture pages the game binds for that archive, and
//! the options a page needs to settle, cut or pose it (`paf/...` requests).

use std::io;

use lycoris_formats::{paf, source::AssetSource};
use lycoris_render::{
    overlay::{OverlayImage, OverlayItem, TextureKey},
    paf_draw,
};
use lycoris_session_assets::item_window::read_texture_page;

use crate::live_message::{MAX_PAGE_BYTES, MAX_PAGE_TEXELS};

/// Where one 2-D texture slot's page comes from.
#[derive(Clone, Copy)]
enum PageSource {
    /// A member of a 2-D texture index's file.
    Member(u32, usize),
    /// Disc file 190 whole, the windows' and plates' page.
    Plates,
}

/// An archive the feed draws, with its slots as the game fills them, the
/// slot any other page word falls back to, and whether its windows are camp
/// windows (their authored hidden test takes the camp's seed).
struct ArchiveTable {
    id: u32,
    slots: &'static [(u16, PageSource)],
    fallback: Option<u16>,
    camp: bool,
}

const ARCHIVES: [ArchiveTable; 3] = [
    // The camp menu and the camp map.
    ArchiveTable {
        id: 5,
        slots: &[
            (1, PageSource::Member(1, 1)),
            (10, PageSource::Member(0, 31)),
            (11, PageSource::Member(0, 35)),
            (12, PageSource::Member(0, 36)),
            (13, PageSource::Member(0, 0x2B)),
            (14, PageSource::Member(0, 0x2C)),
            (15, PageSource::Member(0, 0x2D)),
            (26, PageSource::Member(0, 56)),
            (27, PageSource::Member(0, 57)),
            (28, PageSource::Member(0, 58)),
            (29, PageSource::Member(0, 50)),
            (30, PageSource::Member(0, 51)),
            (31, PageSource::Member(0, 52)),
            (32, PageSource::Member(0, 53)),
            (33, PageSource::Member(0, 54)),
            (34, PageSource::Member(0, 55)),
        ],
        fallback: None,
        camp: true,
    },
    // Message windows.
    ArchiveTable {
        id: 6,
        slots: &[(1, PageSource::Plates)],
        fallback: Some(1),
        camp: false,
    },
    // Camp cards and windows.
    ArchiveTable {
        id: 8,
        slots: &[
            (1, PageSource::Plates),
            (14, PageSource::Member(0, 31)),
            (15, PageSource::Member(0, 36)),
            (20, PageSource::Member(0, 40)),
            (22, PageSource::Member(0, 41)),
            (35, PageSource::Member(0, 31)),
        ],
        fallback: Some(1),
        camp: false,
    },
];

/// One `paf/ARCHIVE/MEMBER/OPTION.../.png` request. Options, each its own path
/// segment: `frame-N` (the member's clock), `end` (its last frame),
/// `at-ANIM-N` (animation member ANIM replayed onto it at frame N),
/// `play-A,B` (animations played in turn until each rests), `hide-I,J`,
/// `only-I,J`, `show-I,J` (objects left out, kept alone, or shown although
/// authored hidden), `join` (two turned panels joined as the camp joins its
/// back), `common` (cut to the rows every piece covers), `area-X0,Y0,X1,Y1`
/// (cut to that plane area, so frames of one animation line up), `opaque`
/// (drawn over black, not transparent).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct PafRequest {
    pub archive: u32,
    pub member: u16,
    pub frame: Option<u16>,
    pub end: bool,
    pub at: Option<(u16, u16)>,
    pub play: Vec<u16>,
    pub hide: Vec<u16>,
    pub only: Vec<u16>,
    pub show: Vec<u16>,
    pub join: bool,
    pub common: bool,
    pub area: Option<[i16; 4]>,
    pub opaque: bool,
}

impl PafRequest {
    /// The request after `paf/`, without `.png`.
    #[must_use]
    pub fn parse(rest: &str) -> Option<Self> {
        let mut parts = rest.split('/');
        let mut request = Self {
            archive: parts.next()?.parse().ok()?,
            member: parts.next()?.parse().ok()?,
            ..Self::default()
        };
        let list =
            |text: &str| -> Option<Vec<u16>> { text.split(',').map(|n| n.parse().ok()).collect() };
        let area = |text: &str| -> Option<[i16; 4]> {
            let values: Vec<i16> = text
                .split(',')
                .map(|n| n.parse().ok())
                .collect::<Option<_>>()?;
            let area: [i16; 4] = values.try_into().ok()?;
            (area[0] < area[2] && area[1] < area[3]).then_some(area)
        };
        for part in parts {
            let (name, value) = part.split_once('-').unwrap_or((part, ""));
            match name {
                "frame" => request.frame = Some(value.parse().ok()?),
                "end" => request.end = true,
                "at" => {
                    let (anim, frame) = value.split_once('-')?;
                    request.at = Some((anim.parse().ok()?, frame.parse().ok()?));
                }
                "play" => request.play = list(value)?,
                "hide" => request.hide = list(value)?,
                "only" => request.only = list(value)?,
                "show" => request.show = list(value)?,
                "join" => request.join = true,
                "common" => request.common = true,
                "area" => request.area = Some(area(value)?),
                "opaque" => request.opaque = true,
                _ => return None,
            }
        }
        ARCHIVES
            .iter()
            .any(|table| table.id == request.archive)
            .then_some(request)
    }
}

struct Archive {
    table: &'static ArchiveTable,
    archive: paf::PafArchive,
    pages: Vec<(u16, paf::TexturePageImage)>,
}

/// The archives the feed draws, read once.
pub struct PafLibrary {
    archives: Vec<Archive>,
}

/// A drawing ready to rasterise: its pieces, the area to cut, and whether it
/// is drawn over black.
pub struct PafDrawing {
    pub items: Vec<OverlayItem>,
    pub images: Vec<OverlayImage>,
    pub region: Option<[f64; 4]>,
    pub opaque: bool,
}

impl PafLibrary {
    pub fn load(source: &dyn AssetSource) -> io::Result<Self> {
        let mut plates = None;
        let mut archives = Vec::new();
        for table in &ARCHIVES {
            let Some(archive) = paf::read_archive(source, table.id, MAX_PAGE_BYTES)? else {
                continue;
            };
            let mut pages = Vec::new();
            for &(slot, page) in table.slots {
                let image = match page {
                    PageSource::Member(index, member) => read_texture_page(source, index, member)?,
                    PageSource::Plates => match &plates {
                        Some(image) => paf::TexturePageImage::clone(image),
                        None => {
                            let image = crate::item_window_draw::read_plate_page(source)?;
                            plates = Some(image.clone());
                            image
                        }
                    },
                };
                pages.push((slot, image));
            }
            archives.push(Archive {
                table,
                archive,
                pages,
            });
        }
        Ok(Self { archives })
    }

    /// `{"ARCHIVE": {"MEMBER": frames, ...}}`: the members each archive
    /// holds, with their length in frames.
    pub fn index(&self) -> io::Result<serde_json::Value> {
        let mut out = serde_json::Map::new();
        for archive in &self.archives {
            let count = archive.archive.kods()?.count;
            let mut members = serde_json::Map::new();
            for index in 0..count {
                if let Ok(Some(member)) = archive.archive.member(index, &paf::Limits::default()) {
                    members.insert(index.to_string(), member.duration.into());
                }
            }
            out.insert(archive.table.id.to_string(), members.into());
        }
        Ok(out.into())
    }

    pub fn draw(&self, request: &PafRequest) -> io::Result<PafDrawing> {
        let archive = self
            .archives
            .iter()
            .find(|archive| archive.table.id == request.archive)
            .ok_or_else(|| io::Error::other("archive not served"))?;
        let member = |id: u16| -> io::Result<paf::Paf> {
            archive
                .archive
                .member(usize::from(id), &paf::Limits::default())?
                .ok_or_else(|| io::Error::other(format!("no member {id}")))
        };
        let mut pose = member(request.member)?;
        if !request.play.is_empty() {
            use lycoris_engine::world::camp_paf_window::CampPafWindow;
            let mut window = CampPafWindow::new(&pose);
            for &id in &request.play {
                window.play(id, std::sync::Arc::new(member(id)?), false, 1.0);
                for _ in 0..600 {
                    if window.idle() {
                        break;
                    }
                    window.run_primitives(1.0);
                    window.run_window(1.0);
                }
            }
            pose = window.pose().clone();
        }
        if let Some((anim, frame)) = request.at {
            let anim = member(anim)?;
            let duration = f32::from(anim.duration.max(1));
            crate::item_window_draw::replay_paf_animation(
                &mut pose,
                &anim,
                f32::from(frame) % duration,
            );
        }
        let clock = if request.end {
            f32::from(pose.duration)
        } else {
            f32::from(request.frame.unwrap_or(0))
        };
        let mut items = Vec::new();
        let mut images = Vec::new();
        let mut sequence = 0x18000;
        archive.emit(
            &mut items,
            &mut images,
            &pose,
            request,
            clock,
            &mut sequence,
        )?;
        if request.join {
            crate::camp_menu_draw::join_turned_panels(&mut items, 0, &mut sequence);
        }
        let mut region = crate::touch_bar_art::bounds(&items);
        if request.common
            && let Some(area) = &mut region
        {
            for item in &items {
                if let Some([_, top, _, bottom]) =
                    crate::touch_bar_art::bounds(std::slice::from_ref(item))
                {
                    area[1] = area[1].max(top);
                    area[3] = area[3].min(bottom);
                }
            }
        }
        if let Some(area) = request.area {
            region = Some(area.map(f64::from));
        }
        Ok(PafDrawing {
            items,
            images,
            region,
            opaque: request.opaque,
        })
    }
}

impl Archive {
    fn page(&self, slot: u16) -> Option<(u16, &paf::TexturePageImage)> {
        let find = |wanted: u16| {
            self.pages
                .iter()
                .find(|(held, _)| *held == wanted)
                .map(|(held, page)| (*held, page))
        };
        find(slot).or_else(|| find(self.table.fallback?))
    }

    fn emit(
        &self,
        items: &mut Vec<OverlayItem>,
        images: &mut Vec<OverlayImage>,
        pose: &paf::Paf,
        request: &PafRequest,
        clock: f32,
        sequence: &mut u32,
    ) -> io::Result<()> {
        let evaluated = pose.evaluate(clock, [0, 0]);
        let seed = if self.table.camp {
            crate::camp_menu_draw::camp_window_seed(request.member)
        } else {
            0
        };
        let mut bindings = Vec::with_capacity(evaluated.primitives.len());
        for (index, primitive) in evaluated.primitives.iter().enumerate() {
            let object = u16::try_from(index).unwrap_or(u16::MAX);
            let shown = request.show.contains(&object);
            if request.hide.contains(&object)
                || (!request.only.is_empty() && !request.only.contains(&object))
                || (primitive.hidden(seed) && !shown)
            {
                bindings.push(paf_draw::PrimitiveOverride {
                    hide: true,
                    ..Default::default()
                });
                continue;
            }
            let Some(word) = primitive.page() else {
                bindings.push(paf_draw::PrimitiveOverride {
                    show: shown,
                    ..Default::default()
                });
                continue;
            };
            let (slot, page) = self.page(word.texture_slot(0, 10)).ok_or_else(|| {
                io::Error::other(format!(
                    "archive {} member {} names an unknown 2-D slot",
                    self.table.id, request.member
                ))
            })?;
            let binding = word.binding(paf::PSMT8H);
            let key = TextureKey {
                id: 0xC5F0_0000_0000_0000
                    | (u64::from(self.table.id & 0xff) << 48)
                    | (u64::from(slot) << 40)
                    | (u64::from(binding.clut_block) << 16)
                    | (u64::from(binding.psm) << 8)
                    | u64::from(binding.csa),
                revision: 1,
            };
            let dimensions = match images.iter().find(|image| image.key == key) {
                Some(image) => image.dimensions,
                None => {
                    let rgba =
                        page.rgba(&binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
                    let dimensions = rgba.dimensions;
                    images.push(OverlayImage::new(key, &rgba)?);
                    dimensions
                }
            };
            bindings.push(paf_draw::PrimitiveOverride {
                page: Some(paf_draw::PageRef { key, dimensions }),
                show: shown,
                ..Default::default()
            });
        }
        for (index, primitive) in evaluated.primitives.iter().enumerate() {
            if bindings[index].hide {
                continue;
            }
            let mut single = vec![
                paf_draw::PrimitiveOverride {
                    hide: true,
                    ..Default::default()
                };
                bindings.len()
            ];
            single[index] = bindings[index];
            let draw = paf_draw::SequenceDraw {
                paf: pose,
                clock,
                offset: [0, 0],
                seed,
                priority: primitive
                    .depth
                    .and_then(|depth| u16::try_from(depth).ok())
                    .unwrap_or(40),
                colour: None,
                scale: None,
                translate: [0, 0],
            };
            let composed = paf_draw::sequence_items_with(&draw, None, *sequence, &single)?;
            *sequence = paf_draw::next_sequence(*sequence, &composed);
            items.extend(composed.items);
        }
        Ok(())
    }
}
