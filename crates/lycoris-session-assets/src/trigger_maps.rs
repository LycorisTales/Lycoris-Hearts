use lycoris_engine::trigger_entry::{
    EntrySource, StandSource, TriggerKind, TriggerMapEntry, TriggerMapOrigin,
};
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// The checked-in table, compiled in. No session reads it from disc: it is
/// analysis output, not game data.
const TABLE_SOURCE: &str = include_str!("../data/trigger_maps.tsv");

/// The first line of the file.
pub const TABLE_FORMAT: &str = "lycoris-trigger-maps 3";

/// Every column of one row, in the order the generator writes them.
const COLUMNS: usize = 16;

/// The parsed table, plus what the parse could not use.
#[derive(Debug, Default)]
pub struct TriggerMapTable {
    rows: BTreeMap<(u32, u32), TriggerMapEntry>,
    /// Lines that were not a complete row. A checked-in table has none, and a
    /// unit test says so; a session that somehow met one reports it rather
    /// than guessing.
    pub skipped: Vec<String>,
    /// Whether the first line carried [`TABLE_FORMAT`].
    pub format_ok: bool,
}

impl TriggerMapTable {
    /// The row for one event, keyed the way the analysis keys it: the plain
    /// event file number and the script number.
    #[must_use]
    pub fn get(&self, file: u32, script: u32) -> Option<&TriggerMapEntry> {
        self.rows.get(&(file, script))
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// How many rows name a single launching map.
    #[must_use]
    pub fn resolved(&self) -> usize {
        self.rows.values().filter(|row| row.map.is_some()).count()
    }

    /// How many rows the chain read as displaying no map of their own.
    #[must_use]
    pub fn without_own_map(&self) -> usize {
        self.rows
            .values()
            .filter(|row| row.own_map.is_none())
            .count()
    }
}

/// The compiled-in table, parsed once.
pub fn table() -> &'static TriggerMapTable {
    static TABLE: OnceLock<TriggerMapTable> = OnceLock::new();
    TABLE.get_or_init(|| parse(TABLE_SOURCE))
}

fn numbers(field: &str) -> Vec<u32> {
    if field == "-" {
        return Vec::new();
    }
    field
        .split(',')
        .filter_map(|part| part.parse().ok())
        .collect()
}

fn optional(field: &str) -> Option<&str> {
    if field == "-" { None } else { Some(field) }
}

fn trigger_kinds(field: &str) -> Vec<TriggerKind> {
    optional(field)
        .map(|value| {
            value
                .split(',')
                .filter_map(|kind| match kind {
                    "init" => Some(TriggerKind::Init),
                    "contact" => Some(TriggerKind::Contact),
                    "local" => Some(TriggerKind::Local),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_origins(field: &str) -> Option<Vec<TriggerMapOrigin>> {
    if field == "-" {
        return Some(Vec::new());
    }
    field
        .split(';')
        .map(|encoded| {
            let parts: Vec<_> = encoded.split('|').collect();
            if parts.len() != 12 {
                return None;
            }
            Some(TriggerMapOrigin {
                map: parts[0].parse().ok()?,
                kinds: trigger_kinds(parts[1]),
                selected_trigger: parts[2].to_owned(),
                triggers: parts[3].to_owned(),
                stand: parts[4].parse().ok()?,
                stand_source: match parts[5] {
                    "rbad_entrance" => StandSource::RbadEntrance,
                    "default" => StandSource::Default,
                    _ => return None,
                },
                clock_ticks: optional(parts[6]).and_then(|value| value.parse().ok()),
                clock_window: parts[7].to_owned(),
                flags_set: numbers(parts[8]),
                flags_clear: numbers(parts[9]),
                context_ambiguous: match parts[10] {
                    "0" => false,
                    "1" => true,
                    _ => return None,
                },
                alternative_count: parts[11].parse().ok()?,
            })
        })
        .collect()
}

fn parse(source: &str) -> TriggerMapTable {
    let mut table = TriggerMapTable::default();
    let mut lines = source.lines();
    table.format_ok = lines.next().map(str::trim) == Some(TABLE_FORMAT);
    for line in lines {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() != COLUMNS {
            table.skipped.push(line.to_owned());
            continue;
        }
        let Some((file, script)) = fields[0].split_once('/') else {
            table.skipped.push(line.to_owned());
            continue;
        };
        let (Ok(file), Ok(script), Ok(stand)) = (
            file.parse::<u32>(),
            script.parse::<u32>(),
            fields[6].parse::<u32>(),
        ) else {
            table.skipped.push(line.to_owned());
            continue;
        };
        let Some(origins) = parse_origins(fields[15]) else {
            table.skipped.push(line.to_owned());
            continue;
        };
        let entry = TriggerMapEntry {
            entry_source: match fields[1] {
                "map_trigger" => EntrySource::MapTrigger,
                "npc" => EntrySource::Npc,
                "map_trigger+npc" => EntrySource::MapTriggerAndNpc,
                "authored_preview" => EntrySource::AuthoredPreview,
                "debug_preview" => EntrySource::DebugPreview,
                _ => {
                    table.skipped.push(line.to_owned());
                    continue;
                }
            },
            map: optional(fields[2]).and_then(|value| value.parse().ok()),
            candidates: numbers(fields[3]),
            kinds: trigger_kinds(fields[4]),
            triggers: fields[5].to_owned(),
            stand,
            stand_source: match fields[7] {
                "rbad_entrance" => StandSource::RbadEntrance,
                _ => StandSource::Default,
            },
            clock_ticks: optional(fields[8]).and_then(|value| value.parse().ok()),
            clock_window: fields[9].to_owned(),
            flags_set: numbers(fields[11]),
            flags_clear: numbers(fields[12]),
            verdict: fields[13].to_owned(),
            own_map: optional(fields[14]).and_then(|value| value.parse().ok()),
            origins,
        };
        table.rows.insert((file, script), entry);
    }
    table
}

#[cfg(test)]
#[path = "../tests/unit/trigger_maps/tests.rs"]
mod tests;
