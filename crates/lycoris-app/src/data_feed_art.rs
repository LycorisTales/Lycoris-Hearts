//! The Data Feed's art and names, drawn from the loaded disc: the camp's
//! parchment, each character's camp face and name, and map names on the
//! field's name plate. A thread of its own reads the disc (only once a
//! client first asks) and composites the
//! camp's own quads on the CPU, as the Touch Bar does; nothing is stored
//! outside the disc.

use crate::camp_menu_draw::CampMenuPage;
use crate::touch_bar_art::{self, Picture};
use lycoris_core::GameBuild;
use lycoris_engine::{
    flags::EventFlags,
    message::camp_windows::{self as law, PersonalNames},
    world::camp_presentation::CampPartyCard,
};
use lycoris_formats::{font::Font, source::AssetSource};
use lycoris_render::{
    overlay::{OverlayImage, OverlayItem},
    view,
};
use lycoris_session_assets::item_names::ENEMY_ID_BASE;
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        mpsc::{self, Receiver, Sender, SyncSender},
    },
    thread,
    time::Duration,
};

/// Pixels per camp plane unit.
const SCALE: f64 = 2.0;
const REPLY_TIMEOUT: Duration = Duration::from_secs(20);
const CACHE_LIMIT: usize = 1024;
/// A card's clock long after its entry animation.
const SETTLED: f32 = 1000.0;

/// One picture the page can ask for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ArtRequest {
    /// Character and item names, as JSON.
    Names,
    /// The disc font's glyphs for page text (`font.png`) and where each one
    /// sits with its advance (`font.json`); absent for a fixed-pitch font.
    GlyphAtlas,
    GlyphMetrics,
    Back,
    /// A camp menu tab's plate, resting or focused (`tab/N.png`,
    /// `tab/N-on.png`), whole: the camp shows its right 81 (resting) or 97
    /// (focused) of 134 units, the rest past the screen's edge.
    Tab(u8, bool),
    /// A character's camp face and name, from their record.
    Portrait(u16, Box<[u8; 0x84]>),
    /// A map's name on the plate the field shows when it is entered.
    MapName(u32),
    /// A map's walkable floor and wall lines, as JSON (`floor/N.json`).
    Floor(u32),
    /// The message box's parchment, unscaled (`message.png`).
    MessageBox,
    /// A fighter's camp party card with an empty HP gauge and no HP number,
    /// standing or down (`card/N/VARIANT/DOWN.png`): a character's from their
    /// record, a monster's from its enemy row. The page lays the gauge's fill
    /// and the number over it.
    Card(u16, u8, Option<Box<[u8; 0x84]>>, bool),
    /// The camp card's HP gauge, empty (`gauge-base.png`) or its fill alone
    /// (`gauge.png`).
    Gauge(bool),
    /// The camp card's HP/max alone (`hp/HP/MAX.png`).
    HpNumber(u32, u32),
    /// Where the card, the HP pictures and the gauge's fill sit, in plane
    /// units (`hp.json`).
    HpLayout,
    /// The frame of the camp party selector's Current Party window
    /// (`party.png`).
    PartyWindow,
}

impl ArtRequest {
    /// The request a path names (`back.png`, `portrait/46.png`, ...);
    /// portraits take the character's record from `record`.
    pub fn parse(path: &str, record: impl Fn(u16) -> Option<[u8; 0x84]>) -> Option<Self> {
        match path {
            "names.json" => return Some(Self::Names),
            "hp.json" => return Some(Self::HpLayout),
            "gauge.png" => return Some(Self::Gauge(true)),
            "gauge-base.png" => return Some(Self::Gauge(false)),
            "font.png" => return Some(Self::GlyphAtlas),
            "font.json" => return Some(Self::GlyphMetrics),
            _ => {}
        }
        if let Some(map) = path
            .strip_prefix("floor/")
            .and_then(|rest| rest.strip_suffix(".json"))
        {
            return Some(Self::Floor(map.parse().ok()?));
        }
        let name = path.strip_suffix(".png")?;
        if name == "back" {
            return Some(Self::Back);
        }
        if name == "message" {
            return Some(Self::MessageBox);
        }
        if name == "party" {
            return Some(Self::PartyWindow);
        }
        let (kind, number) = name.split_once('/')?;
        if kind == "card" {
            let mut parts = number.split('/').map(str::parse::<u32>);
            let mut next = || parts.next()?.ok();
            let (character, variant, down) = (next()?, next()?, next()?);
            let character = u16::try_from(character).ok()?;
            let record = if u32::from(character) < ENEMY_ID_BASE {
                Some(Box::new(record(character)?))
            } else {
                None
            };
            return Some(Self::Card(
                character,
                u8::try_from(variant).ok()?,
                record,
                down != 0,
            ));
        }
        if kind == "hp" {
            let (hp, max) = number.split_once('/')?;
            return Some(Self::HpNumber(hp.parse().ok()?, max.parse().ok()?));
        }
        if kind == "map" {
            return Some(Self::MapName(number.parse().ok()?));
        }
        if kind == "tab" {
            let (row, focused) = match number.strip_suffix("-on") {
                Some(row) => (row, true),
                None => (number, false),
            };
            let row: u8 = row.parse().ok()?;
            return (row < 6).then_some(Self::Tab(row, focused));
        }
        let character: u16 = number.parse().ok()?;
        (kind == "portrait").then_some(())?;
        Some(Self::Portrait(character, Box::new(record(character)?)))
    }
}

type Reply = SyncSender<Option<Arc<Vec<u8>>>>;

struct Disc {
    path: PathBuf,
    build: GameBuild,
    worker: Option<Sender<(ArtRequest, Reply)>>,
}

fn disc() -> &'static Mutex<Option<Disc>> {
    static DISC: OnceLock<Mutex<Option<Disc>>> = OnceLock::new();
    DISC.get_or_init(|| Mutex::new(None))
}

/// The game disc now loaded; its art is read on first request.
pub fn attach(path: &Path, build: Option<GameBuild>) {
    if let Ok(mut disc) = disc().lock() {
        *disc = build.map(|build| Disc {
            path: path.to_owned(),
            build,
            worker: None,
        });
    }
}

/// No game disc is loaded.
pub fn detach() {
    if let Ok(mut disc) = disc().lock() {
        *disc = None;
    }
}

/// The PNG for `request`, or `None` with no disc or when it cannot be drawn.
pub fn picture(request: ArtRequest) -> Option<Arc<Vec<u8>>> {
    let worker = {
        let mut disc = disc().lock().ok()?;
        let disc = disc.as_mut()?;
        if disc.worker.is_none() {
            let (sender, receiver) = mpsc::channel();
            let (path, build) = (disc.path.clone(), disc.build);
            thread::Builder::new()
                .name("data-feed-art".into())
                .spawn(move || work(&path, build, &receiver))
                .ok()?;
            disc.worker = Some(sender);
        }
        disc.worker.clone()?
    };
    let (reply, answer) = mpsc::sync_channel(1);
    worker.send((request, reply)).ok()?;
    answer.recv_timeout(REPLY_TIMEOUT).ok().flatten()
}

fn work(path: &Path, build: GameBuild, requests: &Receiver<(ArtRequest, Reply)>) {
    let art =
        lycoris_formats::source::open_source(path, lycoris_formats::source::DEFAULT_READ_LIMIT)
            .and_then(|source| FeedArt::load(source, build));
    let art = match art {
        Ok(art) => Some(art),
        Err(error) => {
            eprintln!("Data Feed: art unavailable: {error}");
            None
        }
    };
    let mut cache: HashMap<ArtRequest, Arc<Vec<u8>>> = HashMap::new();
    for (request, reply) in requests {
        let png = art.as_ref().and_then(|art| {
            if let Some(png) = cache.get(&request) {
                return Some(Arc::clone(png));
            }
            let png = Arc::new(match request {
                ArtRequest::Names => art.names.clone(),
                ArtRequest::GlyphAtlas => art.glyphs.as_ref()?.0.clone(),
                ArtRequest::GlyphMetrics => art.glyphs.as_ref()?.1.clone(),
                ArtRequest::HpLayout => art.layout_json.clone(),
                ArtRequest::Floor(map) => art.floor(map).ok()?,
                _ => art
                    .draw(&request)
                    .and_then(|picture| encode(&picture))
                    .ok()?,
            });
            if cache.len() >= CACHE_LIMIT {
                cache.clear();
            }
            cache.insert(request, Arc::clone(&png));
            Some(png)
        });
        let _ = reply.send(png);
    }
}

/// A record with no name, face or stats beyond an HP ceiling no card reaches.
const BLANK_CARD: [u8; 0x84] = {
    let mut bytes = [0u8; 0x84];
    bytes[0x0c] = 0xff;
    bytes[0x0d] = 0xff;
    bytes[0x0e] = 0xff;
    bytes[0x0f] = 0x7f;
    bytes
};

/// Plane areas, `x0, y0, x1, y1`, of the camp card and its HP pictures, and
/// the gauge fill's left and right.
#[derive(Debug, Clone, Copy, Default)]
struct HpLayout {
    card: [f64; 4],
    hp: [f64; 4],
    fill: [f64; 2],
}

struct FeedArt {
    source: Box<dyn AssetSource>,
    build: GameBuild,
    camp: CampMenuPage,
    cards: crate::item_window_draw::CampCardPage,
    window: Option<crate::live_message::WindowFramePage>,
    /// Enemy rows as a battle finds them, by number and variant.
    enemies: std::collections::BTreeMap<(u16, u8), Vec<u8>>,
    /// Where the card and its HP pictures sit.
    layout: HpLayout,
    layout_json: Vec<u8>,
    font: Font,
    /// `{"build": ..., "characters": [...], "items": [...], "missions": [...]}`,
    /// by number (missions from 1 at index 0).
    names: Vec<u8>,
    /// The glyph atlas PNG and its metrics JSON.
    glyphs: Option<(Vec<u8>, Vec<u8>)>,
}

/// The most a map archive or its landscape may decode to.
const FLOOR_BYTES: usize = 64 * 1024 * 1024;

/// Item numbers the item name table covers.
const ITEM_NAMES: u16 = 1024;

/// Thanos missions in the mission text file, four packets each (name and
/// rank, client, fee, description).
const MISSIONS: u16 = 50;

/// The mission names from Camp message file 1, without their rank mark; a
/// mission whose packet is absent or unreadable is "".
fn mission_names(
    source: &dyn AssetSource,
    build: GameBuild,
    codec: &lycoris_formats::message_text::GlyphCodec,
) -> Vec<String> {
    use lycoris_session_assets::item_window::{ItemDescriptions, read_message_data};
    let Ok(file) =
        read_message_data(source, 1).and_then(|bytes| ItemDescriptions::from_rmf(&bytes, build))
    else {
        return vec![String::new(); usize::from(MISSIONS)];
    };
    (0..MISSIONS)
        .map(|mission| {
            let Some(packet) = file.packet(mission * 4) else {
                return String::new();
            };
            let text =
                lycoris_formats::message_text::decode_packet(packet, codec).unwrap_or_default();
            if text.starts_with("{packet:") {
                return String::new();
            }
            let mut plain = String::new();
            let mut depth = 0;
            for ch in text.chars() {
                match ch {
                    '{' => depth += 1,
                    '}' => depth -= 1,
                    _ if depth == 0 => plain.push(ch),
                    _ => {}
                }
            }
            let plain = plain.trim();
            let plain = match plain.rfind('<') {
                Some(mark) if plain.ends_with('>') => &plain[..mark],
                _ => plain,
            };
            plain.trim().to_owned()
        })
        .collect()
}

/// The enemy parameter rows a battle reads, by number and variant: for each
/// number, the first row with that number and variant from row
/// `number - 1000` up to the first zero number. Empty when the table is
/// unreadable.
fn enemy_rows(
    source: &dyn AssetSource,
    build: GameBuild,
) -> std::collections::BTreeMap<(u16, u8), Vec<u8>> {
    use lycoris_session_assets::item_names::{
        ENEMY_ID_END, ENEMY_KIND, enemy_layout, read_parameter_table,
    };
    let layout = enemy_layout(build);
    let table = read_parameter_table(source, ENEMY_KIND).unwrap_or_default();
    let rows: Vec<&[u8]> = table.chunks_exact(layout.stride).collect();
    let word = |row: &[u8], at: usize| u16::from_le_bytes([row[at], row[at + 1]]);
    let mut found = std::collections::BTreeMap::new();
    for enemy in ENEMY_ID_BASE + 1..ENEMY_ID_END {
        for row in rows.iter().skip((enemy - ENEMY_ID_BASE) as usize) {
            let id = word(row, 0x26);
            if id == 0 {
                break;
            }
            let variant = ((word(row, 0x10) >> 5) & 0xf) as u8;
            if u32::from(id) == enemy {
                found.entry((id, variant)).or_insert_with(|| row.to_vec());
            }
        }
    }
    found
}

fn names(
    source: &dyn AssetSource,
    build: GameBuild,
    codec: &lycoris_formats::message_text::GlyphCodec,
    enemies: &std::collections::BTreeMap<(u16, u8), Vec<u8>>,
) -> io::Result<(Vec<u8>, Vec<String>)> {
    use lycoris_session_assets::item_window::{CharaNameWords, ItemNameWords};
    let text = |words: Vec<u16>| -> String {
        words
            .into_iter()
            .take_while(|&word| word != 0)
            .map(|word| codec.character(word).unwrap_or(' '))
            .collect::<String>()
            .trim()
            .to_owned()
    };
    let characters = CharaNameWords::load(source, build)?;
    let items = ItemNameWords::load(source, build)?;
    let characters: Vec<String> = (0..characters.records())
        .map(|id| text(characters.words(id as u16)))
        .collect();
    let items: Vec<String> = (0..ITEM_NAMES).map(|id| text(items.words(id))).collect();
    let missions = mission_names(source, build, codec);
    // Monsters by `number:variant`; a variant the table lacks falls back to
    // variant 0, as in battle.
    let mut named = serde_json::Map::new();
    let layout = lycoris_session_assets::item_names::enemy_layout(build);
    for ((enemy, variant), row) in enemies {
        let word = |at: usize| u16::from_le_bytes([row[at], row[at + 1]]);
        let mut name = text(
            (0..layout.words)
                .map(|index| word(layout.offset + index * 2))
                .collect(),
        );
        // A few English names run on into untranslated text.
        if build != GameBuild::Japan
            && let Some(cut) =
                name.find(|ch: char| !ch.is_ascii() && !('\u{a0}'..='\u{17f}').contains(&ch))
        {
            name = name[..cut].trim_end().to_owned();
        }
        if !name.is_empty() {
            named.insert(format!("{enemy}:{variant}"), name.into());
        }
    }
    let enemies = named;
    let enemy_texts: Vec<String> = enemies
        .values()
        .filter_map(|name| name.as_str().map(str::to_owned))
        .collect();
    let release = if build == GameBuild::Japan {
        "japan"
    } else {
        "usa"
    };
    let json = serde_json::to_vec(&serde_json::json!({
        "build": release,
        "characters": characters,
        "items": items,
        "missions": missions,
        "enemies": enemies,
    }))
    .map_err(io::Error::other)?;
    Ok((
        json,
        characters
            .into_iter()
            .chain(items)
            .chain(missions)
            .chain(enemy_texts)
            .collect(),
    ))
}

/// Glyph cells across the atlas.
const ATLAS_COLUMNS: usize = 16;
/// A glyph cell's side in texels.
const CELL: usize = 32;

/// Every printable ASCII character and every character in `texts`, as the
/// game's text draws them: its glyph cell in the camp text colours and its
/// spacing-table advance (in texels of the 32-texel cell, drawn at half
/// width like the game's English text). `None` for a fixed-pitch font,
/// whose Latin glyphs are full-width cells.
fn glyph_font(
    font: &Font,
    codec: &lycoris_formats::message_text::GlyphCodec,
    texts: &[String],
    ink: u32,
) -> io::Result<Option<(Vec<u8>, Vec<u8>)>> {
    if font.fixed_pitch() {
        return Ok(None);
    }
    let mut characters: std::collections::BTreeSet<char> = ('!'..='~').collect();
    // Latin text only: the English disc's untranslated debug names carry kana.
    characters.extend(
        texts
            .iter()
            .flat_map(|text| text.chars())
            .filter(|ch| !ch.is_whitespace() && *ch < '\u{3000}'),
    );
    let tint = lycoris_render::overlay::corner_channels(ink);
    let mut cells = Vec::new();
    for character in characters {
        let Some(word) = codec.word(character) else {
            continue;
        };
        let Some(slot) = font.resolve(word, 1) else {
            continue;
        };
        let Some(image) = crate::settings_draw::bitmap_glyph(font, word) else {
            continue;
        };
        let Some(ink) = crate::settings_draw::ink_bounds(&image.pixels) else {
            continue;
        };
        let advance = font
            .spacing_byte(slot.page, slot.half, slot.index)
            .map_or((ink[2] + 1).min(CELL), usize::from);
        // The light cell under the camp text's own colour, as its quads draw it.
        let pixels: Vec<[u8; 4]> = image
            .pixels
            .iter()
            .map(|texel| {
                let lit = |lane: usize| lycoris_render::overlay::modulate(texel[lane], tint[lane]);
                [lit(0), lit(1), lit(2), texel[3]]
            })
            .collect();
        cells.push((character, pixels, advance));
    }
    let rows = cells.len().div_ceil(ATLAS_COLUMNS).max(1);
    let (width, height) = (ATLAS_COLUMNS * CELL, rows * CELL);
    let mut rgba = vec![0u8; width * height * 4];
    let mut glyphs = serde_json::Map::new();
    for (index, (character, pixels, advance)) in cells.iter().enumerate() {
        let (left, top) = (index % ATLAS_COLUMNS * CELL, index / ATLAS_COLUMNS * CELL);
        for (at, pixel) in pixels.iter().enumerate().take(CELL * CELL) {
            let (x, y) = (left + at % CELL, top + at / CELL);
            rgba[(y * width + x) * 4..][..4].copy_from_slice(pixel);
        }
        glyphs.insert(character.to_string(), serde_json::json!([index, advance]));
    }
    let png = encode(&Picture {
        width: width as u32,
        height: height as u32,
        rgba,
    })?;
    let metrics = serde_json::to_vec(&serde_json::json!({
        "cell": CELL,
        "columns": ATLAS_COLUMNS,
        "rows": rows,
        "glyphs": glyphs,
    }))
    .map_err(io::Error::other)?;
    Ok(Some((png, metrics)))
}

#[derive(Default)]
struct Drawn {
    items: Vec<OverlayItem>,
    images: Vec<OverlayImage>,
    notes: Vec<String>,
    sequence: u32,
}

impl FeedArt {
    fn load(source: Box<dyn AssetSource>, build: GameBuild) -> io::Result<Self> {
        let disc = source.as_ref();
        let font = Font::load(disc, build, &lycoris_formats::font::Limits::default())?;
        let codec = lycoris_formats::message_text::GlyphCodec::load(disc, build)?;
        let enemies = enemy_rows(disc, build);
        let (names, texts) = names(disc, build, &codec, &enemies)?;
        let mut art = Self {
            camp: CampMenuPage::load(disc, build)?,
            cards: crate::item_window_draw::CampCardPage::load(disc, build)?,
            window: crate::live_message::WindowFramePage::load(disc).ok(),
            enemies,
            layout: HpLayout::default(),
            layout_json: Vec::new(),
            font,
            names,
            glyphs: None,
            source,
            build,
        };
        art.layout = art.hp_layout()?;
        art.layout_json = serde_json::to_vec(&serde_json::json!({
            "card": art.layout.card,
            "hp": art.layout.hp,
            "fill": art.layout.fill,
        }))
        .map_err(io::Error::other)?;
        let ink = art.name_ink(&codec)?;
        art.glyphs = glyph_font(&art.font, &codec, &texts, ink)?;
        Ok(art)
    }

    /// The colour the Status card draws a name's glyphs in: the quads a
    /// one-letter name adds to a nameless card.
    fn name_ink(&self, codec: &lycoris_formats::message_text::GlyphCodec) -> io::Result<u32> {
        let mut named = [0u8; 0x84];
        if let Some(word) = codec.word('A') {
            named[0x2c..0x2e].copy_from_slice(&word.to_le_bytes());
        }
        let (mut with, mut without) = (Drawn::default(), Drawn::default());
        self.card(&mut with, 1, &named)?;
        self.card(&mut without, 1, &[0u8; 0x84])?;
        with.items
            .iter()
            .find(|item| {
                item.texture.as_ref().is_some_and(|texture| {
                    !without.images.iter().any(|image| image.key == texture.key)
                })
            })
            .map(|item| item.corners[0])
            .ok_or_else(|| io::Error::other("the Status card drew no name glyph"))
    }

    /// The map's own name (its message packet 0) on a settled name plate.
    /// The map's name plate, cut after the name's last glyph cell (the
    /// plate's brush runs on past the name).
    fn map_name(&self, drawn: &mut Drawn, map: u32) -> io::Result<[f64; 4]> {
        use crate::item_window_draw::{self as draw, MapNameRun};
        use lycoris_engine::message::{
            window::NameDispParam,
            window_camp::{MapNameSource, MapNameWindow},
        };
        let asset = draw::load_map_name_packet(self.source.as_ref(), self.build, map, 0)?;
        let mut window = MapNameWindow::default();
        window.live_map = map;
        window.set_name_parameter(
            &NameDispParam {
                x: i16::MIN,
                y: i16::MIN,
                simple: true,
                ..NameDispParam::default()
            },
            MapNameSource::Script,
        );
        window.send(11);
        for _ in 0..64 {
            window.run();
        }
        let plate = window
            .snapshot()
            .ok_or_else(|| io::Error::other("the map name plate did not show"))?;
        let run = MapNameRun::Packet(&asset.packet);
        let full_width = draw::map_name_run_full_width(&self.font, run, plate.packet)?;
        draw::draw_map_name_plate(
            &mut drawn.items,
            &mut drawn.images,
            &self.cards,
            &plate,
            full_width,
            &mut drawn.notes,
        )?;
        let plate_items = drawn.items.len();
        draw::draw_map_name_run(
            &mut drawn.items,
            &mut drawn.images,
            &self.font,
            run,
            asset.local_tiles.as_deref(),
            &plate,
            None,
        )?;
        let [left, top, right, bottom] = region(&drawn.items)?;
        let name = touch_bar_art::bounds(&drawn.items[plate_items..])
            .unwrap_or([left, top, right, bottom]);
        Ok([left, top, right.min(name[2]), bottom])
    }

    /// A map's landscape as the field holds it, every group in its order:
    /// `kind` (flags' low three bits), `id`, the wall `edges` as `x, z`
    /// pairs and the floor `triangles` as `x, z` corners plus mean height,
    /// both relative to the group's origin; `origin` (`x, z`) where it sits at
    /// rest (see [`floor_origins`]) and `off` when it is off at rest. The feed's
    /// `landscape` carries each group's live origin and flags. World units,
    /// rounded.
    fn floor(&self, map: u32) -> io::Result<Vec<u8>> {
        use lycoris_formats::reader::Reader;
        let archive = lycoris_assets::map_archive::PreparedMapArchive::load(
            self.source.as_ref(),
            map,
            FLOOR_BYTES,
        )?
        .ok_or_else(|| io::Error::other("no such map"))?;
        let terrain = archive
            .decode_attachment(lycoris_render::map_scene::TERRAIN_SLOT, FLOOR_BYTES)?
            .ok_or_else(|| io::Error::other("map has no landscape"))?;
        let landscape = lycoris_formats::rlf::parse(&terrain, 255, 1_000_000)?;
        let (origins, objects) = floor_origins(&archive, &landscape)?;
        let vertex = |index: u16| -> io::Result<[f32; 3]> {
            let bytes = Reader::new(landscape.vertices)
                .bytes(usize::from(index) * 16, 12)
                .map_err(io::Error::other)?;
            let reader = Reader::new(bytes);
            let mut out = [0.0; 3];
            for (lane, value) in out.iter_mut().enumerate() {
                *value = f32::from_bits(reader.u32(lane * 4).map_err(io::Error::other)?);
            }
            Ok(out)
        };
        let mut groups = Vec::new();
        for (group, origin) in landscape.groups.iter().zip(origins) {
            let authored = lycoris_assets::landscape::GroupState::from_authored(group)?.origin;
            let rest = origin.unwrap_or(authored);
            let mut triangles = Vec::new();
            // Per drawn triangle, its exit byte (0 none; 1..=100 the exit it
            // takes Jack through; 101 and up only preload exit N - 100) and, on
            // event floor, the scripts a kick or a step there starts (three
            // lanes of a byte each).
            let mut exits = Vec::new();
            let mut events = Vec::new();
            for triangle in group.triangles.as_chunks::<12>().0 {
                let reader = Reader::new(triangle);
                let mut corners = [[0.0; 3]; 3];
                for (lane, corner) in corners.iter_mut().enumerate() {
                    *corner = vertex(reader.u16(lane * 2).map_err(io::Error::other)?)?;
                }
                if !corners.iter().flatten().all(|value| value.is_finite()) {
                    continue;
                }
                for [x, _, z] in corners {
                    triangles.extend([x.round() as i32, z.round() as i32]);
                }
                let height = corners.iter().map(|corner| corner[1]).sum::<f32>() / 3.0;
                triangles.push(height.round() as i32);
                exits.push(triangle[10]);
                events.push(if group.flags & 7 == 0 {
                    0
                } else {
                    u32::from_le_bytes([triangle[8], triangle[9], triangle[10], 0])
                });
            }
            let mut edges = Vec::new();
            for edge in group.edges.as_chunks::<4>().0 {
                let reader = Reader::new(edge);
                let mut ends = [[0.0; 3]; 2];
                for (lane, end) in ends.iter_mut().enumerate() {
                    *end = vertex(reader.u16(lane * 2).map_err(io::Error::other)?)?;
                }
                if !ends.iter().flatten().all(|value| value.is_finite()) {
                    continue;
                }
                for [x, _, z] in ends {
                    edges.extend([x.round() as i32, z.round() as i32]);
                }
            }
            let rest = if rest.iter().all(|value| value.is_finite()) {
                rest
            } else {
                [0.0; 3]
            };
            groups.push(serde_json::json!({
                "kind": group.flags & 7,
                "id": group.id,
                "origin": [rest[0].round() as i32, rest[2].round() as i32],
                "off": origin.is_none(),
                "triangles": triangles,
                "exits": if exits.iter().any(|exit| *exit != 0) { exits } else { Vec::new() },
                "events": if events.iter().any(|event| *event != 0) { events } else { Vec::new() },
                "edges": edges,
            }));
        }
        serde_json::to_vec(&serde_json::json!({ "groups": groups, "objects": objects }))
            .map_err(io::Error::other)
    }

    fn draw(&self, request: &ArtRequest) -> io::Result<Picture> {
        let mut drawn = Drawn {
            sequence: 0x18000,
            ..Drawn::default()
        };
        match request {
            ArtRequest::Names
            | ArtRequest::GlyphAtlas
            | ArtRequest::GlyphMetrics
            | ArtRequest::HpLayout
            | ArtRequest::Floor(_) => Err(io::Error::other("served as built at load")),
            ArtRequest::MapName(map) => {
                let region = self.map_name(&mut drawn, *map)?;
                transparent_in(&drawn.items, &drawn.images, region)
            }
            ArtRequest::MessageBox => {
                let pages = self
                    .window
                    .as_ref()
                    .ok_or_else(|| io::Error::other("no message box frame"))?;
                crate::live_message::draw_message_box_body(
                    &mut drawn.items,
                    &mut drawn.images,
                    pages,
                )?;
                transparent(&drawn.items, &drawn.images)
            }
            ArtRequest::Card(character, variant, record, down) => {
                let bytes = match record {
                    Some(bytes) => **bytes,
                    None => self
                        .enemy_row(*character, *variant)
                        .ok_or_else(|| io::Error::other("no such enemy"))?,
                };
                // Down: HP 0, as the camp draws a knocked-out member.
                let hp = u32::from(!*down);
                let mut drawn = self.hp_card(*character, &bytes, hp, 0, false)?;
                // A monster has no experience to its next level.
                if record.is_none() {
                    let left = touch_bar_art::pieces_in(&drawn.items, touch_bar_art::LEFT);
                    drawn.items.retain(|item| !left.contains(item));
                }
                transparent_in(&drawn.items, &drawn.images, self.layout.card)
            }
            ArtRequest::Gauge(fill) => {
                let empty = self.hp_card(0, &BLANK_CARD, 1, 0, false)?;
                let base = touch_bar_art::pieces_in(&empty.items, touch_bar_art::HP);
                if !*fill {
                    return transparent_in(&base, &empty.images, self.layout.hp);
                }
                let full = self.hp_card(0, &BLANK_CARD, 1, 1, false)?;
                let gauge: Vec<OverlayItem> =
                    touch_bar_art::pieces_in(&full.items, touch_bar_art::HP)
                        .into_iter()
                        .filter(|item| !base.contains(item))
                        .collect();
                transparent_in(&gauge, &full.images, self.layout.hp)
            }
            ArtRequest::HpNumber(hp, max) => {
                // The quads the number adds: the two drawings match up to it.
                let bare = self.hp_card(0, &BLANK_CARD, *hp, *max, false)?;
                let shown = self.hp_card(0, &BLANK_CARD, *hp, *max, true)?;
                let first = bare
                    .items
                    .iter()
                    .zip(&shown.items)
                    .position(|(bare, shown)| bare != shown)
                    .unwrap_or(bare.items.len());
                let added = shown.items.len().saturating_sub(bare.items.len());
                let digits = &shown.items[first..first + added];
                // Past 9999 the number runs on right of the HP spot.
                let mut area = self.layout.hp;
                area[2] = area[2].max(region(digits)?[2]);
                transparent_in(digits, &shown.images, area)
            }
            ArtRequest::PartyWindow => {
                self.party_window(&mut drawn)?;
                transparent(&drawn.items, &drawn.images)
            }
            ArtRequest::Back => {
                // The back's panels without the time-of-day wash (objects 2, 3).
                crate::camp_menu_draw::emit_source_member(
                    &mut drawn.items,
                    &mut drawn.images,
                    &self.camp,
                    self.camp.back(),
                    18,
                    &mut drawn.sequence,
                    40,
                    [0, 0],
                    view::DisplayMode::FourThree,
                    &[],
                    &[2, 3],
                    &mut drawn.notes,
                )?;
                crate::camp_menu_draw::join_turned_panels(&mut drawn.items, 0, &mut drawn.sequence);
                // Only the rows both panels cover: the panels sit a little
                // apart vertically.
                let mut region = region(&drawn.items)?;
                for item in &drawn.items {
                    if let Some([_, y0, _, y1]) = touch_bar_art::bounds(std::slice::from_ref(item))
                    {
                        region[1] = region[1].max(y0);
                        region[3] = region[3].min(y1);
                    }
                }
                touch_bar_art::rasterize(&drawn.items, &drawn.images, region, SCALE, false)
            }
            ArtRequest::Tab(row, focused) => {
                let pose = self
                    .camp
                    .row_pose(usize::from(*row), *focused)
                    .ok_or_else(|| io::Error::other("no such tab"))?;
                // The plate and its shadow, without the camp's icon and label.
                crate::camp_menu_draw::emit_source_member(
                    &mut drawn.items,
                    &mut drawn.images,
                    &self.camp,
                    &pose,
                    20 + u16::from(*row) * 2,
                    &mut drawn.sequence,
                    42,
                    [0, 0],
                    view::DisplayMode::FourThree,
                    &[],
                    &[2, 3],
                    &mut drawn.notes,
                )?;
                transparent(&drawn.items, &drawn.images)
            }
            ArtRequest::Portrait(character, bytes) => {
                // A face, not a condition: drawn at full HP and with no
                // ailment, as a knocked-out or ailing card darkens.
                let mut bytes = **bytes;
                let field = |at: usize| {
                    i32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
                };
                let full = field(0x04)
                    .saturating_add(field(0x08))
                    .clamp(0, field(0x0c).max(0));
                bytes[0..4].copy_from_slice(&full.to_le_bytes());
                bytes[0x54] = 0;
                let bytes = &bytes;
                // The card drawn without its name: what naming it adds is the
                // name's glyphs.
                let mut nameless = Drawn {
                    sequence: 0x18000,
                    ..Drawn::default()
                };
                let mut unnamed = *bytes;
                unnamed[0x2c..0x4c].fill(0);
                self.card(&mut drawn, *character, bytes)?;
                self.card(&mut nameless, *character, &unnamed)?;
                let mut kept = touch_bar_art::pieces_in(&drawn.items, touch_bar_art::FACE);
                kept.extend(
                    drawn
                        .items
                        .iter()
                        .filter(|item| {
                            item.texture.as_ref().is_some_and(|texture| {
                                !nameless.images.iter().any(|image| image.key == texture.key)
                            })
                        })
                        .cloned(),
                );
                transparent(&kept, &drawn.images)
            }
        }
    }

    /// The party selector's Current Party window's frame, settled.
    fn party_window(&self, drawn: &mut Drawn) -> io::Result<()> {
        let state = law::CampCardState::new(
            13,
            law::PARTY_SELECT_CURRENT_PARTY_VARIANT,
            "party now list window",
            true,
            SETTLED,
            0,
            0,
            0,
            0,
            [0; law::PARTY_SLOTS],
            0,
            0,
        );
        let layout = crate::item_window_draw::lay_camp_card_for_display(
            &self.cards,
            &self.font,
            &state,
            false,
            &PersonalNames::new(vec![[0u16; 16]; 0x131]),
        )?;
        crate::item_window_draw::draw_camp_card(
            &mut drawn.items,
            &mut drawn.images,
            &self.cards,
            &self.font,
            None,
            &state,
            &layout,
            &mut drawn.notes,
            None,
        )?;
        // Its first two plates, the frame and its panel: each plate takes the
        // next eight sequence numbers.
        let first = drawn
            .items
            .iter()
            .map(|item| item.sequence)
            .min()
            .unwrap_or(0);
        drawn.items.retain(|item| item.sequence < first + 16);
        Ok(())
    }

    /// A camp card at `hp`/`max`, with or without its HP number.
    fn hp_card(
        &self,
        character: u16,
        bytes: &[u8; 0x84],
        hp: u32,
        max: u32,
        number: bool,
    ) -> io::Result<Drawn> {
        let mut drawn = Drawn {
            sequence: 0x18000,
            ..Drawn::default()
        };
        let flags = EventFlags::from_words([0; 256]);
        let mut card = CampPartyCard::from_record(character, bytes, &flags, false);
        card.hp = hp;
        card.max_hp = max;
        let hidden = lycoris_engine::world::camp_item_use::CampUseHpNumber {
            hp: -1,
            max: -1,
            colour: 0,
        };
        self.camp.draw_settled_card_with_hp(
            &mut drawn.items,
            &mut drawn.images,
            &card,
            (!number).then_some(hidden),
            &self.font,
            &mut drawn.sequence,
            &mut drawn.notes,
        )?;
        Ok(drawn)
    }

    /// Where the card, the HP pictures and the gauge's fill sit: the card's
    /// plate, the HP pieces at their widest (a full gauge under 9999/9999),
    /// and the fill's left and right.
    fn hp_layout(&self) -> io::Result<HpLayout> {
        let plate = self.hp_card(0, &BLANK_CARD, 1, 0, false)?;
        let widest = self.hp_card(0, &BLANK_CARD, 9999, 9999, true)?;
        let hp = region(&touch_bar_art::pieces_in(&widest.items, touch_bar_art::HP))?;
        let base = touch_bar_art::pieces_in(&plate.items, touch_bar_art::HP);
        let full = self.hp_card(0, &BLANK_CARD, 1, 1, false)?;
        let fill: Vec<OverlayItem> = touch_bar_art::pieces_in(&full.items, touch_bar_art::HP)
            .into_iter()
            .filter(|item| !base.contains(item))
            .collect();
        let fill = region(&fill)?;
        Ok(HpLayout {
            card: region(&plate.items)?,
            hp,
            fill: [fill[0], fill[2]],
        })
    }

    /// A monster's enemy row as a battle reads it, as a record: its variant's
    /// row, else variant 0's.
    fn enemy_row(&self, enemy: u16, variant: u8) -> Option<[u8; 0x84]> {
        let row = self
            .enemies
            .get(&(enemy, variant))
            .or_else(|| self.enemies.get(&(enemy, 0)))?;
        let mut bytes = [0u8; 0x84];
        let length = row.len().min(bytes.len());
        bytes[..length].copy_from_slice(&row[..length]);
        Some(bytes)
    }

    fn card(&self, drawn: &mut Drawn, character: u16, bytes: &[u8; 0x84]) -> io::Result<()> {
        let flags = EventFlags::from_words([0; 256]);
        let card = CampPartyCard::from_record(character, bytes, &flags, false);
        self.camp
            .draw_settled_card(
                &mut drawn.items,
                &mut drawn.images,
                &card,
                &self.font,
                &mut drawn.sequence,
                &mut drawn.notes,
            )
            .map(|_| ())
    }
}

fn region(items: &[OverlayItem]) -> io::Result<[f64; 4]> {
    touch_bar_art::bounds(items).ok_or_else(|| io::Error::other("nothing was drawn"))
}

/// Drawn over black and over white; the difference gives each pixel's
/// coverage, and the black copy divided by it the colour.
fn transparent(items: &[OverlayItem], images: &[OverlayImage]) -> io::Result<Picture> {
    transparent_in(items, images, region(items)?)
}

fn transparent_in(
    items: &[OverlayItem],
    images: &[OverlayImage],
    region: [f64; 4],
) -> io::Result<Picture> {
    let black = touch_bar_art::rasterize_over(items, images, region, SCALE, false, [0; 3])?;
    let white = touch_bar_art::rasterize_over(items, images, region, SCALE, false, [255; 3])?;
    let rgba = black
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(white.rgba.as_chunks::<4>().0)
        .flat_map(|(dark, light)| {
            let alpha = 255
                - (0..3)
                    .map(|lane| light[lane].saturating_sub(dark[lane]))
                    .max()
                    .unwrap_or(0);
            let colour = |lane: usize| {
                if alpha == 0 {
                    0
                } else {
                    ((u32::from(dark[lane]) * 255 + u32::from(alpha) / 2) / u32::from(alpha))
                        .min(255) as u8
                }
            };
            [colour(0), colour(1), colour(2), alpha]
        })
        .collect();
    Ok(Picture {
        width: black.width,
        height: black.height,
        rgba,
    })
}

fn encode(picture: &Picture) -> io::Result<Vec<u8>> {
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, picture.width, picture.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(io::Error::other)?;
    writer
        .write_image_data(&picture.rgba)
        .map_err(io::Error::other)?;
    writer.finish().map_err(io::Error::other)?;
    Ok(png)
}

#[cfg(test)]
#[path = "../tests/unit/data_feed_art/tests.rs"]
mod tests;

/// Scene object names to their world `x, z`.
type ObjectSpots = serde_json::Map<String, serde_json::Value>;

/// Where each landscape group sits, as the field places it at rest: a group
/// attached to a scene object (`RLF_Normal07` and the like) at that object's
/// world position, any other at the origin its header gives. `None` for a
/// group that is off: disabled as authored, or its object hidden. With the
/// world `x, z` of the scene's event objects (`EVA_` names: chests, pots,
/// crates, doors), where the map's item scripts are placed.
fn floor_origins(
    archive: &lycoris_assets::map_archive::PreparedMapArchive,
    landscape: &lycoris_formats::rlf::Landscape<'_>,
) -> io::Result<(Vec<Option<[f32; 3]>>, ObjectSpots)> {
    use lycoris_assets::landscape::{
        AttachmentUpdate, GroupState, SceneObjectName, TerrainScene, attachment_update,
    };
    use lycoris_assets::terrain_scene::{RuntimeRoot, StaticTerrainScene};
    use lycoris_assets::transform::{NodeMatrices, ScaleFlagMode};
    use lycoris_formats::{chain, ssf};
    let authored = |group| -> io::Result<Option<[f32; 3]>> {
        let state = GroupState::from_authored(group)?;
        Ok(
            (state.flags & 0x8000 == 0 && state.origin.iter().all(|v| v.is_finite()))
                .then_some(state.origin),
        )
    };
    let scene_bytes =
        archive.decode_attachment(lycoris_render::map_scene::SCENE_SLOT, FLOOR_BYTES)?;
    let Some(scene_bytes) = scene_bytes else {
        return Ok((
            landscape
                .groups
                .iter()
                .map(authored)
                .collect::<io::Result<_>>()?,
            serde_json::Map::new(),
        ));
    };
    let segments = chain::segments(&scene_bytes, 65536)?;
    let mut handlers = segments.iter().filter(|segment| segment.magic == *b"FSS\0");
    let (Some(segment), None) = (handlers.next(), handlers.next()) else {
        return Ok((
            landscape
                .groups
                .iter()
                .map(authored)
                .collect::<io::Result<_>>()?,
            serde_json::Map::new(),
        ));
    };
    let tree = ssf::parse(segment, 65536, 65536)?;
    let names: Vec<SceneObjectName<'_>> = tree
        .nodes
        .iter()
        .map(|node| SceneObjectName {
            present: true,
            name: node.name,
        })
        .collect();
    let mut attached = Vec::new();
    let mut required = Vec::new();
    let event_objects: Vec<usize> = tree
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| node.name.is_some_and(|name| name.starts_with(b"EVA_")))
        .map(|(index, _)| index)
        .collect();
    for group in &landscape.groups {
        let update = attachment_update(group.flags, group.id, Some(&names), 65536)?;
        if let AttachmentUpdate::Attach { object_index, .. } = update {
            required.push(object_index);
        }
        attached.push(update);
    }
    let identity = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ];
    let build = |events: &[usize]| {
        let mut nodes = required.clone();
        nodes.extend(events);
        StaticTerrainScene::from_tree(
            &tree,
            &segments,
            RuntimeRoot {
                visibility: lycoris_assets::visibility::VisibilityNode::plain_hierarchy(),
                local_position: [0.; 3],
                matrices: NodeMatrices {
                    base: identity,
                    world: identity,
                },
            },
            ScaleFlagMode::ForceInherit,
            1,
            65536,
            &nodes,
        )
    };
    // Event objects of a class the static scene cannot place (sound and effect
    // objects) are left without a marker rather than losing the whole plan.
    let mut placed = event_objects.clone();
    if build(&placed).is_err() {
        placed.clear();
        for &index in &event_objects {
            placed.push(index);
            if build(&placed).is_err() {
                placed.pop();
            }
        }
    }
    // A scene it cannot build at all leaves the groups where they were authored.
    let Ok(mut scene) = build(&placed) else {
        return Ok((
            landscape
                .groups
                .iter()
                .map(authored)
                .collect::<io::Result<_>>()?,
            serde_json::Map::new(),
        ));
    };
    let mut objects = serde_json::Map::new();
    for index in placed {
        let Some(name) = tree.nodes[index].name else {
            continue;
        };
        let name: Vec<u8> = name.iter().copied().take_while(|byte| *byte != 0).collect();
        let [x, _, z] = scene.world_position(scene.object_id(index)?)?;
        if x.is_finite() && z.is_finite() {
            objects.insert(
                String::from_utf8_lossy(&name).into_owned(),
                serde_json::json!([x.round() as i32, z.round() as i32]),
            );
        }
    }
    let mut origins = Vec::new();
    for (group, update) in landscape.groups.iter().zip(attached) {
        let Some(origin) = authored(group)? else {
            origins.push(None);
            continue;
        };
        origins.push(match update {
            AttachmentUpdate::Attach {
                object_index,
                disabled,
                visibility,
            } => {
                let object = scene.attach(object_index, disabled, visibility)?;
                if scene.flags(object)? & 0x41 != 0 {
                    None
                } else {
                    Some(scene.world_position(object)?)
                }
            }
            _ => Some(origin),
        });
    }
    Ok((origins, objects))
}
