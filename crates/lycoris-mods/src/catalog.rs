//! Friendly names for mod targets (user, 2026-11-12): lowercase English
//! names from the USA disc, spaces as `-`, duplicates numbered.
//!
//! | Friendly name | Exact address |
//! |---|---|
//! | `characters/jack/model-1` | `1207#0.1` |
//! | `characters/jack/model-1/package` | `1207#0.1/1` |
//! | `characters/jack/field-animations-1` (and the other kinds below) | `1207#1.1` |
//! | `enemies/<name>/…` | the same for enemies |
//! | `entities/<id>/…` | the same for any entity, named or not |
//! | `events/500/13` | `186@500/13~0` (ids from 32768 on are disc 187) |
//! | `voices/story/10101/1` | `sound:3/10101001` |
//! | `voices/set-<kind>/<character>/<id>` | `sound:<kind>/<id * 10000 + entity>` (kinds 0, 1, 2, 4) |
//! | `sounds/event/<alias>` | `sound:5/<alias>` |
//! | `music/4` | `45` |
//! | `movies/6` | `13` |
//! | `items/338` | `item:338` |
//! | `textures/bank-1/3` | `190@3` |
//! | `messages/60` | `204@60` (the message files: Friends Book, books, item help) |
//!
//! Only the entity names are stored (`data/entity-names.tsv`, generated from
//! the USA disc by the `entity_names_gen` example); every other part is a
//! number, so a name resolves to the same address on every release without
//! reading the disc.
use lycoris_core::DiskIndex;
use lycoris_formats::{datacenter, paf};
use std::{collections::BTreeMap, sync::OnceLock};

const ENTITY_NAMES: &str = include_str!("../data/entity-names.tsv");

/// Entity kinds 1 to 8 by the word a friendly name uses (kind 0 is
/// `model-<n>`).
pub const KIND_WORDS: [(&str, usize); 8] = [
    ("field-animations", 1),
    ("field-sub-animations", 2),
    ("battle-sets", 3),
    ("battle-sub-sets", 4),
    ("event-animations", 5),
    ("ambient-animations", 6),
    ("actions", 7),
    ("algorithms", 8),
];

/// A name as friendly names write it: lowercase ASCII letters and digits,
/// everything else one `-`, none at either end.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for character in name.chars() {
        if character.is_ascii_alphanumeric() {
            out.push(character.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_owned()
}

/// `(category, slug) -> entity` and `entity -> (category, slug)`.
struct Names {
    by_name: BTreeMap<(String, String), u32>,
    by_entity: BTreeMap<u32, (String, String)>,
}

fn names() -> &'static Names {
    static NAMES: OnceLock<Names> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut by_name = BTreeMap::new();
        let mut by_entity = BTreeMap::new();
        for line in ENTITY_NAMES.lines() {
            let mut fields = line.split('\t');
            let (Some(id), Some(category), Some(name)) =
                (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let Ok(id) = id.parse::<u32>() else {
                continue;
            };
            by_name.insert((category.to_owned(), name.to_owned()), id);
            by_entity.insert(id, (category.to_owned(), name.to_owned()));
        }
        Names { by_name, by_entity }
    })
}

/// The friendly folder of an entity (`characters/jack`), when it has a name.
pub fn entity_folder(entity: u32) -> Option<String> {
    names()
        .by_entity
        .get(&entity)
        .map(|(category, name)| format!("{category}/{name}"))
}

fn number(text: &str) -> Result<u32, String> {
    text.parse()
        .map_err(|_| format!("`{text}` is not a number"))
}

fn suffixed<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    text.strip_prefix(prefix)?.strip_prefix('-')
}

/// The exact address a friendly name stands for. `Err` says why it does not
/// resolve.
pub fn resolve(name: &str) -> Result<String, String> {
    let parts: Vec<&str> = name.split('/').collect();
    let unknown = || {
        format!(
            "`{name}` is not a friendly name (characters/<name>/model-<n>, events/<id>/<script>, \
             voices/story/<event>/<line>, music/<n>, movies/<n>, items/<n>, textures/bank-<i>/<m>, \
             messages/<n>, …)"
        )
    };
    match parts[..] {
        [
            category @ ("characters" | "enemies" | "entities"),
            entity_name,
            what,
            ref rest @ ..,
        ] => {
            let entity = if category == "entities" {
                number(entity_name)?
            } else {
                *names()
                    .by_name
                    .get(&(category.to_owned(), entity_name.to_owned()))
                    .ok_or_else(|| format!("no {category} named `{entity_name}` in the catalog"))?
            };
            let disk = datacenter::entity_lookup(entity)
                .ok_or_else(|| format!("entity {entity} has no file"))?
                .disk
                .0;
            if let Some(model) = suffixed(what, "model") {
                let model = number(model)?;
                return match rest {
                    [] => Ok(format!("{disk}#0.{model}")),
                    ["package"] => Ok(format!("{disk}#0.{model}/1")),
                    _ => Err(unknown()),
                };
            }
            if !rest.is_empty() {
                return Err(unknown());
            }
            for (word, kind) in KIND_WORDS {
                if let Some(entry) = suffixed(what, word) {
                    return Ok(format!("{disk}#{kind}.{}", number(entry)?));
                }
            }
            Err(unknown())
        }
        ["events", event, script] => {
            let event = number(event)?;
            let script = number(script)?;
            Ok(if event & 0x8000 != 0 {
                format!("187@{}/{script}~0", event & 0x7fff)
            } else {
                format!("186@{event}/{script}~0")
            })
        }
        ["voices", "story", event, line] => {
            let alias = number(event)?
                .checked_mul(1000)
                .and_then(|alias| alias.checked_add(number(line).ok()?))
                .ok_or_else(unknown)?;
            Ok(format!("sound:3/{alias}"))
        }
        ["voices", set, character, id] => {
            let kind = suffixed(set, "set")
                .map(number)
                .transpose()?
                .ok_or_else(unknown)?;
            if !matches!(kind, 0 | 1 | 2 | 4) {
                return Err(format!(
                    "voice set {kind} does not exist; sets are 0, 1, 2 and 4"
                ));
            }
            let entity = match character.parse::<u32>() {
                Ok(entity) => entity,
                Err(_) => *names()
                    .by_name
                    .get(&("characters".to_owned(), character.to_owned()))
                    .ok_or_else(|| format!("no character named `{character}` in the catalog"))?,
            };
            let alias = number(id)?
                .checked_mul(10_000)
                .and_then(|alias| alias.checked_add(entity))
                .ok_or_else(unknown)?;
            Ok(format!("sound:{kind}/{alias}"))
        }
        ["sounds", "event", alias] => Ok(format!("sound:5/{}", number(alias)?)),
        ["music", track] => {
            let track = number(track)?;
            if !(1..=134).contains(&track) {
                return Err("music tracks are 1 to 134".to_owned());
            }
            Ok((41 + track).to_string())
        }
        ["movies", movie] => {
            let movie = number(movie)?;
            if !(1..=10).contains(&movie) {
                return Err("movies are 1 to 10".to_owned());
            }
            Ok((movie + 7).to_string())
        }
        ["items", item] => Ok(format!("item:{}", number(item)?)),
        ["textures", bank, member] => {
            let bank = suffixed(bank, "bank")
                .map(number)
                .transpose()?
                .ok_or_else(unknown)?;
            let disk = paf::texture_disc_file(bank)
                .ok_or_else(|| format!("texture bank {bank} does not exist; banks are 0 to 12"))?;
            Ok(format!("{}@{}", disk.0, number(member)?))
        }
        ["messages", file] => Ok(format!(
            "{}@{}",
            lycoris_formats::rebuild::MESSAGE_DISC_FILE,
            number(file)?
        )),
        _ => Err(unknown()),
    }
}

/// The friendly name of an entity entry, when the entity has one.
pub fn entity_entry_name(disk: DiskIndex, kind: usize, entry: usize) -> Option<String> {
    let entity = datacenter::entity_for_disk(disk)?;
    let folder = entity_folder(entity)?;
    Some(match kind {
        0 => format!("{folder}/model-{entry}"),
        _ => {
            let (word, _) = KIND_WORDS.iter().find(|(_, k)| *k == kind)?;
            format!("{folder}/{word}-{entry}")
        }
    })
}

/// One line of the catalog: a friendly name, its exact address and a note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogLine {
    pub name: String,
    pub address: String,
    pub note: String,
}

/// Every friendly name `source` has, in the order entities, events, voices,
/// sounds, music, movies, items, textures, message files and built-ins. Item
/// notes are left for the caller (names come from the game's tables).
pub fn listing(
    source: &dyn lycoris_formats::source::AssetSource,
    limit: usize,
) -> std::io::Result<Vec<CatalogLine>> {
    use lycoris_formats::{
        datacenter_writer::{self, DataCenterWriter},
        kods::Kods,
        seqw::{SOUND_KINDS, SoundIndex},
    };
    let mut lines = Vec::new();
    let mut push = |name: String, address: String, note: String| {
        lines.push(CatalogLine {
            name,
            address,
            note,
        });
    };
    let index = source.read_range(DiskIndex(5), 0, source.size(DiskIndex(5))?)?;
    let mut center = DataCenterWriter::new(index.clone(), limit)?;
    for entity in datacenter::entity_ids() {
        let Some(location) = datacenter::entity_lookup(entity) else {
            continue;
        };
        let Ok(size) = source.size(location.disk) else {
            continue;
        };
        let Ok(Some(tables)) = center.entity_tables(entity) else {
            continue;
        };
        let Ok((_, spans)) = datacenter_writer::spans(&tables, size) else {
            continue;
        };
        let folder = entity_folder(entity).unwrap_or_else(|| format!("entities/{entity}"));
        for span in spans.iter().filter(|span| span.end > span.start) {
            let disk = location.disk.0;
            let bytes = format!("{} bytes", span.end - span.start);
            if span.kind == 0 {
                push(
                    format!("{folder}/model-{}", span.entry),
                    format!("{disk}#0.{}", span.entry),
                    bytes.clone(),
                );
                push(
                    format!("{folder}/model-{}/package", span.entry),
                    format!("{disk}#0.{}/1", span.entry),
                    String::new(),
                );
            } else if let Some((word, _)) = KIND_WORDS.iter().find(|(_, kind)| *kind == span.kind) {
                push(
                    format!("{folder}/{word}-{}", span.entry),
                    format!("{disk}#{}.{}", span.kind, span.entry),
                    bytes,
                );
            }
        }
    }
    // Events: disc 5 root entries 0 (disc 186) and 9 (disc 187).
    let root = Kods::parse(&index, 0)?;
    for (disk, entry, high) in [(186u32, 0usize, 0u32), (187, 9, 0x8000)] {
        let Some(base) = root.internal_address(entry)? else {
            continue;
        };
        let table = Kods::parse(&index, base)?;
        let Ok(size) = source.size(DiskIndex(disk)) else {
            continue;
        };
        for event in 0..table.count.saturating_sub(1) {
            let Ok(Some(span)) = table.external_span(event, size) else {
                continue;
            };
            if span.is_empty() || span.end - span.start > limit as u64 {
                continue;
            }
            let record = source.read_range(DiskIndex(disk), span.start, span.end - span.start)?;
            let Ok(scripts) = Kods::parse(&record, 0) else {
                continue;
            };
            for script in 0..scripts.count {
                if matches!(scripts.internal_address(script), Ok(Some(_))) {
                    push(
                        format!("events/{}/{script}", event as u32 | high),
                        format!("{disk}@{event}/{script}~0"),
                        String::new(),
                    );
                }
            }
        }
    }
    // Voices and event sounds.
    let sounds = SoundIndex::load(source, limit as u64)?;
    for kind in SOUND_KINDS {
        let table = sounds.table(&kind)?;
        let size = source.size(table.disk())?;
        for slot in 0..table.len() {
            let (Ok(alias), Ok(Some(span))) = (table.alias(slot), table.span(slot, size)) else {
                continue;
            };
            if span.is_empty() {
                continue;
            }
            let name = match kind.kind {
                3 => format!("voices/story/{}/{}", alias / 1000, alias % 1000),
                5 => format!("sounds/event/{alias}"),
                set => {
                    let character = alias % 10_000;
                    let who = names()
                        .by_entity
                        .get(&character)
                        .filter(|(category, _)| category == "characters")
                        .map_or_else(|| character.to_string(), |(_, name)| name.clone());
                    format!("voices/set-{set}/{who}/{}", alias / 10_000)
                }
            };
            push(
                name,
                format!("sound:{}/{alias}", kind.kind),
                format!("{} bytes", span.end - span.start),
            );
        }
    }
    for track in 1..=134u32 {
        if source
            .size(DiskIndex(41 + track))
            .is_ok_and(|size| size > 0)
        {
            push(
                format!("music/{track}"),
                (41 + track).to_string(),
                String::new(),
            );
        }
    }
    for movie in 1..=10u32 {
        if source.size(DiskIndex(movie + 7)).is_ok_and(|size| size > 0) {
            push(
                format!("movies/{movie}"),
                (movie + 7).to_string(),
                String::new(),
            );
        }
    }
    // Item records: the decoded table's length.
    let items = DiskIndex(lycoris_formats::item_parameters::ITEM_PARAMETER_DISK);
    if let Ok(size) = source.size(items) {
        let raw = source.read_range(items, 0, size)?;
        let decoded = if raw.starts_with(b"SLZ") || raw.starts_with(b"SLE") {
            lycoris_formats::slz::decode_chain(&raw, limit, 16)?.concat()
        } else {
            raw
        };
        for item in 0..decoded.len() / lycoris_formats::item_parameters::RECORD_BYTES {
            push(
                format!("items/{item}"),
                format!("item:{item}"),
                String::new(),
            );
        }
    }
    for bank in 0..paf::TEXTURE_INDEX_COUNT {
        let (Some(disk), Some(slot)) =
            (paf::texture_disc_file(bank), paf::texture_index_slot(bank))
        else {
            continue;
        };
        let Some(base) = root.internal_address(slot)? else {
            continue;
        };
        let table = Kods::parse(&index, base)?;
        let Ok(size) = source.size(disk) else {
            continue;
        };
        for member in 0..table.count.saturating_sub(1) {
            if let Ok(Some(span)) = table.external_span(member, size)
                && !span.is_empty()
            {
                push(
                    format!("textures/bank-{bank}/{member}"),
                    format!("{}@{member}", disk.0),
                    format!("{} bytes", span.end - span.start),
                );
            }
        }
    }
    if let Some(base) = root.internal_address(lycoris_formats::rebuild::MESSAGE_INDEX_SLOT)? {
        let disk = DiskIndex(lycoris_formats::rebuild::MESSAGE_DISC_FILE);
        let table = Kods::parse(&index, base)?;
        if let Ok(size) = source.size(disk) {
            for member in 0..table.count.saturating_sub(1) {
                if let Ok(Some(span)) = table.external_span(member, size)
                    && !span.is_empty()
                {
                    push(
                        format!("messages/{member}"),
                        format!("{}@{member}", disk.0),
                        format!("{} bytes", span.end - span.start),
                    );
                }
            }
        }
    }
    for (name, _) in crate::resolve::Builtin::ALL {
        push(name.to_owned(), name.to_owned(), String::new());
    }
    Ok(lines)
}
