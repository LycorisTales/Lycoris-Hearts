//! Every condition operand on a source, read through the loaders playback
//! uses and decoded by [`lycoris_engine::condition_census`]:
//!
//! - event scripts (disk 186/187, script mode 1) and their RMF member;
//! - map scripts (map attachment 2, mode 3) and map messages (attachment 6);
//! - character action data (`disk#7.action`): members 0 and 2 (modes 4 and
//!   2), 4 and 5 (modes 0x0D and 0x0C), and the RMF member 1;
//! - person schedules: file 184 selection scripts (mode 0x0B) and file 185
//!   person schedule lists.
use crate::{DECODE_LIMIT, EventFiles};
use lycoris_engine::condition_census::{self, ConditionSite};
use lycoris_formats::{
    datacenter::{self, DataCenter},
    kods::Kods,
    schedule::ScheduleData,
    source::{AssetSource, DEFAULT_READ_LIMIT},
};
use std::{collections::BTreeSet, io};

/// Map numbers the source tools sweep.
pub const MAP_LIMIT: u32 = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ConditionSource {
    /// Event table disk 187 when `high`, otherwise disk 186.
    Event {
        high: bool,
        file: u32,
        script: u32,
    },
    /// The same script's RMF member (inner Kods slot 1).
    EventMessage {
        high: bool,
        file: u32,
        script: u32,
    },
    Map {
        map: u32,
        script: u32,
    },
    MapMessage {
        map: u32,
    },
    /// Character action data member, and the nested script for members 0/2.
    Action {
        entity: u32,
        action: u32,
        member: u32,
        script: Option<u32>,
    },
    ActionMessage {
        entity: u32,
        action: u32,
    },
    ScheduleSelect {
        number: u32,
    },
    /// Person schedule list payload (file 185), by person and payload index.
    ScheduleList {
        person: u32,
        payload: u32,
    },
}

impl ConditionSource {
    #[must_use]
    pub fn map(&self) -> Option<u32> {
        match *self {
            Self::Map { map, .. } | Self::MapMessage { map } => Some(map),
            _ => None,
        }
    }
    #[must_use]
    pub fn event_file(&self) -> Option<(bool, u32)> {
        match *self {
            Self::Event { high, file, .. } | Self::EventMessage { high, file, .. } => {
                Some((high, file))
            }
            _ => None,
        }
    }
    #[must_use]
    pub fn entity(&self) -> Option<u32> {
        match *self {
            Self::Action { entity, .. } | Self::ActionMessage { entity, .. } => Some(entity),
            _ => None,
        }
    }
    #[must_use]
    pub fn person(&self) -> Option<u32> {
        match *self {
            Self::ScheduleList { person, .. } => Some(person),
            _ => None,
        }
    }
}

impl std::fmt::Display for ConditionSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let table = |high: bool| if high { 187 } else { 186 };
        match *self {
            Self::Event { high, file, script } => {
                write!(f, "event {}:{file}/{script}", table(high))
            }
            Self::EventMessage { high, file, script } => {
                write!(f, "event-rmf {}:{file}/{script}", table(high))
            }
            Self::Map { map, script } => write!(f, "map {map}/{script}"),
            Self::MapMessage { map } => write!(f, "map-rmf {map}"),
            Self::Action {
                entity,
                action,
                member,
                script,
            } => match script {
                Some(script) => write!(f, "action {entity}#7.{action}/{member}/{script}"),
                None => write!(f, "action {entity}#7.{action}/{member}"),
            },
            Self::ActionMessage { entity, action } => {
                write!(f, "action-rmf {entity}#7.{action}/1")
            }
            Self::ScheduleSelect { number } => write!(f, "schedule-select {number}"),
            Self::ScheduleList { person, payload } => {
                write!(f, "schedule-list person {person} payload {payload}")
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SourcedCondition {
    pub source: ConditionSource,
    pub site: ConditionSite,
}

#[derive(Debug, Default)]
pub struct DiscConditions {
    pub conditions: Vec<SourcedCondition>,
    pub event_scripts: usize,
    pub map_scripts: usize,
    pub maps: usize,
    pub action_scripts: usize,
    pub schedule_scripts: usize,
    pub message_containers: usize,
    /// Sources that could not be read or walked to the end, with the reason.
    pub failures: Vec<String>,
}

impl DiscConditions {
    fn script(&mut self, source: ConditionSource, payload: &[u8]) {
        match condition_census::script_conditions(payload) {
            Ok(scan) => {
                if let Some(stop) = scan.stopped {
                    self.failures
                        .push(format!("{source}: walk stopped at {stop}"));
                }
                self.conditions.extend(
                    scan.sites
                        .into_iter()
                        .map(|site| SourcedCondition { source, site }),
                );
            }
            Err(error) => self.failures.push(format!("{source}: {error}")),
        }
    }

    fn message(&mut self, source: ConditionSource, container: &[u8]) {
        if lycoris_formats::rmf::find_magic(container).is_none() {
            return;
        }
        self.message_containers += 1;
        match condition_census::message_conditions(container) {
            Ok(sites) => self.conditions.extend(
                sites
                    .into_iter()
                    .map(|site| SourcedCondition { source, site }),
            ),
            Err(error) => self.failures.push(format!("{source}: {error}")),
        }
    }

    /// Every distinct EVD member of a script table, keyed by its first slot.
    fn table(
        &mut self,
        table: &[u8],
        source: impl Fn(u32) -> ConditionSource,
    ) -> io::Result<usize> {
        let mut seen = BTreeSet::new();
        let mut scripts = 0;
        for slice in Kods::parse(table, 0)?.internal_slices()? {
            if !seen.insert(slice.offset) {
                continue;
            }
            let Some(payload) = table.get(slice.offset..slice.offset.saturating_add(slice.bytes))
            else {
                continue;
            };
            if payload.get(..4) != Some(b"EVD\x01") {
                continue;
            }
            scripts += 1;
            self.script(source(slice.slot as u32), payload);
        }
        Ok(scripts)
    }
}

/// A map attachment that is not a compressed block holds nothing to walk.
fn attachment(
    archive: &lycoris_assets::map_archive::PreparedMapArchive,
    slot: usize,
) -> io::Result<Option<Vec<u8>>> {
    match archive.decode_attachment(slot, DECODE_LIMIT) {
        Err(error) if error.to_string().contains("missing SLZ/SLE magic") => Ok(None),
        other => other,
    }
}

/// Walk the whole source. Read failures are collected, not fatal, so one bad
/// member cannot hide the rest of the census.
pub fn walk(source: &dyn AssetSource) -> io::Result<DiscConditions> {
    let mut out = DiscConditions::default();
    events(source, &mut out)?;
    maps(source, &mut out);
    actions(source, &mut out)?;
    schedules(source, &mut out);
    Ok(out)
}

fn events(source: &dyn AssetSource, out: &mut DiscConditions) -> io::Result<()> {
    let mut files = EventFiles::load(source)?;
    for high in [false, true] {
        for file in 0..files.file_count(high)? as u32 {
            let scripts = match files.scripts(source, high, file) {
                Ok(scripts) => scripts,
                Err(error) => {
                    let table = if high { 187 } else { 186 };
                    out.failures
                        .push(format!("event table {table} file {file}: {error}"));
                    continue;
                }
            };
            for script in scripts {
                let script = script as u32;
                let event = ConditionSource::Event { high, file, script };
                let payload = match files.script_payload(source, high, file, script) {
                    Ok(Some(payload)) => payload,
                    Ok(None) => continue,
                    Err(error) => {
                        out.failures.push(format!("{event}: {error}"));
                        continue;
                    }
                };
                out.event_scripts += 1;
                out.script(event, &payload);
                // `script_payload` retains the decoded inner archive; its
                // member 1 is the script's message container.
                let message = ConditionSource::EventMessage { high, file, script };
                match files
                    .retained_archives
                    .get(&(high, file, script))
                    .map(|inner| member(inner, 1))
                    .transpose()
                {
                    Ok(Some(Some(rmf))) => out.message(message, rmf),
                    Ok(_) => {}
                    Err(error) => out.failures.push(format!("{message}: {error}")),
                }
            }
        }
    }
    Ok(())
}

fn maps(source: &dyn AssetSource, out: &mut DiscConditions) {
    for map in 0..MAP_LIMIT {
        let archive = match lycoris_assets::map_archive::PreparedMapArchive::load_in_session(
            source,
            map,
            DEFAULT_READ_LIMIT as usize,
        ) {
            Ok(Some(archive)) => archive,
            Ok(None) => continue,
            Err(error) => {
                out.failures.push(format!("map {map}: {error}"));
                continue;
            }
        };
        out.maps += 1;
        match attachment(&archive, 2).and_then(|table| match table {
            Some(table) => out.table(&table, |script| ConditionSource::Map { map, script }),
            None => Ok(0),
        }) {
            Ok(scripts) => out.map_scripts += scripts,
            Err(error) => out.failures.push(format!("map {map} scripts: {error}")),
        }
        match attachment(&archive, 6) {
            Ok(Some(container)) => out.message(ConditionSource::MapMessage { map }, &container),
            Ok(None) => {}
            Err(error) => out.failures.push(format!("map {map} messages: {error}")),
        }
    }
}

fn actions(source: &dyn AssetSource, out: &mut DiscConditions) -> io::Result<()> {
    let mut center = DataCenter::load(source, DECODE_LIMIT)?;
    for entity in datacenter::entity_ids() {
        let Some(location) = datacenter::entity_lookup(entity) else {
            continue;
        };
        let size = match source.size(location.disk) {
            Ok(size) => size,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                out.failures.push(format!("entity {entity}: {error}"));
                continue;
            }
        };
        let regions = match center.regions(entity, size) {
            Ok(regions) => regions,
            Err(error) => {
                out.failures
                    .push(format!("entity {entity} regions: {error}"));
                continue;
            }
        };
        let Some(region) = regions.iter().find(|region| region.kind == 7) else {
            continue;
        };
        for entry in &region.entries {
            if entry.bytes == 0 {
                continue;
            }
            let action = entry.slot as u32;
            let result = (|| -> io::Result<()> {
                if entry.bytes > DECODE_LIMIT as u64 {
                    return Err(io::Error::other("action data exceeds the decode limit"));
                }
                let bytes = source.read_range(location.disk, entry.offset, entry.bytes)?;
                for slot in [0usize, 2, 4, 5] {
                    let Some(data) = member(&bytes, slot)? else {
                        continue;
                    };
                    let member = slot as u32;
                    if data.get(..4) == Some(b"EVD\x01") {
                        out.action_scripts += 1;
                        let at = ConditionSource::Action {
                            entity,
                            action,
                            member,
                            script: None,
                        };
                        out.script(at, data);
                    } else if data.get(..4) == Some(b"Kods") {
                        out.action_scripts +=
                            out.table(data, |script| ConditionSource::Action {
                                entity,
                                action,
                                member,
                                script: Some(script),
                            })?;
                    }
                }
                if let Some(rmf) = member(&bytes, 1)? {
                    out.message(ConditionSource::ActionMessage { entity, action }, rmf);
                }
                Ok(())
            })();
            if let Err(error) = result {
                out.failures
                    .push(format!("action {}#7.{action}: {error}", location.disk.0));
            }
        }
    }
    Ok(())
}

fn schedules(source: &dyn AssetSource, out: &mut DiscConditions) {
    let data = match ScheduleData::load(source, DECODE_LIMIT) {
        Ok(data) => data,
        Err(error) => {
            out.failures.push(format!("schedule files: {error}"));
            return;
        }
    };
    match data.select_scripts() {
        Ok(scripts) => {
            for script in scripts
                .iter()
                .filter(|script| script.canonical == script.number)
            {
                out.schedule_scripts += 1;
                let number = script.number as u32;
                out.script(ConditionSource::ScheduleSelect { number }, &script.payload);
            }
        }
        Err(error) => out.failures.push(format!("schedule file 184: {error}")),
    }
    for block in data.blocks() {
        match data.person_block(block.person) {
            Ok(Some(person)) => {
                for (index, payload) in person.payloads().iter().enumerate() {
                    out.schedule_scripts += 1;
                    let at = ConditionSource::ScheduleList {
                        person: person.person as u32,
                        payload: index as u32,
                    };
                    out.script(at, payload);
                }
            }
            Ok(None) => {}
            Err(error) => out
                .failures
                .push(format!("schedule person {}: {error}", block.person)),
        }
    }
}

fn member(archive: &[u8], slot: usize) -> io::Result<Option<&[u8]>> {
    let kods = Kods::parse(archive, 0)?;
    Ok(kods
        .internal_slices()?
        .into_iter()
        .find(|slice| slice.slot == slot)
        .and_then(|slice| archive.get(slice.offset..slice.offset.saturating_add(slice.bytes))))
}
