//! Writers for the datacenter (disc 5) and the entity files it lays out.
//!
//! An entity file has no header: disc 5's group tables hold its nine kind
//! regions (group entry `n*10`) and each kind's entry table (`n*10 + 1 +
//! kind`), all in 2048-byte sectors. Replacing an entry moves every later
//! entry and region, so the file, its tables, the group table holding them,
//! that group's SLZ block and disc 5's own Kods all change together.
//!
//! Everything the decoders read stays where they read it, quirks included:
//! untouched bytes are copied, untouched tables keep their values, and only
//! positions at or past a changed span move.
use crate::{
    datacenter,
    kods::{self, Kods, KodsTable, Splice},
    slz,
};
use std::io;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// The disc sector every entity span and disc file is measured in.
pub const SECTOR: u64 = 2048;

/// The disc-5 tables of one entity file: the region table (nine kinds and a
/// terminator) and each kind's entry table. A kind whose table slot is absent
/// or does not parse is `None`; the decoders give it no entries either.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityTables {
    pub regions: KodsTable,
    pub kinds: Vec<Option<KodsTable>>,
}

impl EntityTables {
    /// The tables of the entity in group slot `slot` (its id minus the
    /// group's bias) inside the decoded `group` table. `None` when the group
    /// has no region table for it, as [`datacenter::DataCenter::regions`]
    /// answers with no regions.
    pub fn read(group: &[u8], slot: usize) -> io::Result<Option<Self>> {
        let outer = Kods::parse(group, 0)?;
        let first = slot
            .checked_mul(10)
            .ok_or_else(|| invalid("entity slot overflow"))?;
        if first >= outer.count {
            return Ok(None);
        }
        let Some(base) = outer.internal_address(first)? else {
            return Ok(None);
        };
        let regions = KodsTable::read(group, base)?;
        if regions.first.len() != 10 {
            return Err(invalid(
                "entity region header must have nine kinds and terminator",
            ));
        }
        let kinds = (0..9)
            .map(|kind| match outer.internal_address(first + kind + 1) {
                Ok(Some(base)) => KodsTable::read(group, base).ok(),
                _ => None,
            })
            .collect();
        Ok(Some(Self { regions, kinds }))
    }
}

/// One loadable entry as [`datacenter::DataCenter::regions`] finds it, with
/// absolute file offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntrySpan {
    pub kind: usize,
    pub entry: usize,
    pub start: u64,
    pub end: u64,
}

/// One kind region as the decoders find it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegionSpan {
    pub kind: usize,
    pub start: u64,
    pub end: u64,
}

/// The spans the decoders read from an entity file of `file_bytes` bytes:
/// the same walk as [`datacenter::DataCenter::regions`], so a table the
/// decoders refuse is refused here too.
pub fn spans(
    tables: &EntityTables,
    file_bytes: u64,
) -> io::Result<(Vec<RegionSpan>, Vec<EntrySpan>)> {
    let region_bytes = tables.regions.to_bytes()?;
    let header = Kods::parse(&region_bytes, 0)?;
    let mut regions = Vec::new();
    let mut entries = Vec::new();
    for kind in 0..9 {
        let Some(span) = header.external_span(kind, file_bytes)? else {
            continue;
        };
        regions.push(RegionSpan {
            kind,
            start: span.start,
            end: span.end,
        });
        if span.start == span.end {
            continue;
        }
        let Some(Some(table)) = tables.kinds.get(kind) else {
            continue;
        };
        let Ok(table_bytes) = table.to_bytes() else {
            continue;
        };
        let Ok(kods) = Kods::parse(&table_bytes, 0) else {
            continue;
        };
        let room = file_bytes.saturating_sub(span.start);
        for entry in 0..kods.count.saturating_sub(1) {
            if let Ok(Some(item)) = kods.external_span(entry, room) {
                entries.push(EntrySpan {
                    kind,
                    entry,
                    start: span.start + item.start,
                    end: span.start + item.end,
                });
            }
        }
    }
    Ok((regions, entries))
}

/// Relocate the non-sentinel values of an external table whose offsets are
/// `value << shift` bytes from `base`, a span start that itself moves to
/// `new_base`.
fn relocate_table(
    table: &mut KodsTable,
    base: u64,
    new_base: u64,
    splices: &[Splice],
) -> io::Result<()> {
    let (shift, sentinel) = (table.shift(), table.sentinel());
    let unit = 1u64 << shift;
    let limit = if table.width() == 2 { 0xffff } else { u32::MAX };
    for value in &mut table.first {
        if *value == sentinel {
            continue;
        }
        let position = base + (u64::from(*value) << shift);
        let moved = kods::relocate(position, splices)
            .checked_sub(new_base)
            .ok_or_else(|| invalid("relocated entry precedes its region"))?;
        if moved & (unit - 1) != 0 {
            return Err(invalid("relocated entity offset is not a whole sector"));
        }
        *value = u32::try_from(moved >> shift)
            .ok()
            .filter(|&value| value < limit)
            .ok_or_else(|| invalid("relocated entity offset overflows its table"))?;
    }
    Ok(())
}

/// An entity file rebuilt with replaced entries, and its new tables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityRebuild {
    pub file: Vec<u8>,
    pub tables: EntityTables,
}

/// Replace whole entries `(kind, entry, bytes)` of an entity file.
///
/// Each replaced entry is zero-padded to whole sectors; every entry and
/// region after it moves by the difference. Refused: an entry the decoders
/// do not load, an empty entry (it shares its position with the next entry,
/// so new bytes there would belong to both), and an entry another entry or
/// region starts or ends strictly inside (overlapping spans; none occur on the
/// USA, Japan or ReMiX discs), and an entry another entry shares exactly (only
/// the named entry may change; none occur on the three discs either). Tables
/// of kinds the decoders never read are kept as they are.
pub fn replace_entries(
    file: &[u8],
    tables: &EntityTables,
    replacements: &[(usize, usize, Vec<u8>)],
) -> io::Result<EntityRebuild> {
    let plan = plan_entries(file.len() as u64, tables, replacements)?;
    let contents: Vec<&[u8]> = plan.contents.iter().map(Vec::as_slice).collect();
    Ok(EntityRebuild {
        file: kods::apply_splices(file, &plan.splices, &contents)?,
        tables: plan.tables,
    })
}

/// [`replace_entries`] as edits: the splices (relative to the entity file),
/// their sector-padded contents and the new tables. Needs only the file's
/// length, so a caller can rebuild an entity file without reading it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityPlan {
    pub splices: Vec<Splice>,
    pub contents: Vec<Vec<u8>>,
    pub tables: EntityTables,
}

/// See [`EntityPlan`] and [`replace_entries`].
pub fn plan_entries(
    file_bytes: u64,
    tables: &EntityTables,
    replacements: &[(usize, usize, Vec<u8>)],
) -> io::Result<EntityPlan> {
    let (regions, entries) = spans(tables, file_bytes)?;
    let mut boundaries: Vec<u64> = regions
        .iter()
        .flat_map(|region| [region.start, region.end])
        .chain(entries.iter().flat_map(|entry| [entry.start, entry.end]))
        .collect();
    boundaries.sort_unstable();
    boundaries.dedup();
    let mut edits: Vec<(u64, u64, &[u8])> = Vec::new();
    for (kind, entry, content) in replacements {
        let span = entries
            .iter()
            .find(|span| span.kind == *kind && span.entry == *entry)
            .ok_or_else(|| invalid(format!("entity has no loadable entry {kind}.{entry}")))?;
        if span.start == span.end {
            return Err(invalid(format!(
                "entry {kind}.{entry} is empty; its position belongs to the next entry"
            )));
        }
        if boundaries
            .iter()
            .any(|&boundary| boundary > span.start && boundary < span.end)
        {
            return Err(invalid(format!(
                "entry {kind}.{entry} overlaps another entry or region"
            )));
        }
        if let Some(other) = entries.iter().find(|other| {
            (other.kind, other.entry) != (*kind, *entry)
                && (other.start, other.end) == (span.start, span.end)
        }) {
            return Err(invalid(format!(
                "entry {kind}.{entry} shares its bytes with entry {}.{}; only one may change",
                other.kind, other.entry
            )));
        }
        match edits.iter().find(|edit| edit.0 == span.start) {
            Some(edit) if edit.2 != content.as_slice() => {
                return Err(invalid("two replacements for one entity span"));
            }
            Some(_) => {}
            None => edits.push((span.start, span.end, content.as_slice())),
        }
    }
    edits.sort_by_key(|edit| edit.0);
    let mut padded = Vec::new();
    let mut splices = Vec::new();
    for &(start, end, content) in &edits {
        let mut member = content.to_vec();
        if member.len() as u64 != end - start {
            let rounded = (member.len() as u64).div_ceil(SECTOR) * SECTOR;
            member.resize(
                usize::try_from(rounded).map_err(|_| invalid("entry length overflow"))?,
                0,
            );
        }
        splices.push(Splice {
            start,
            end,
            len: member.len() as u64,
        });
        padded.push(member);
    }
    let mut rebuilt = tables.clone();
    relocate_table(&mut rebuilt.regions, 0, 0, &splices)?;
    for region in &regions {
        if region.start == region.end {
            continue;
        }
        if let Some(Some(table)) = rebuilt.kinds.get_mut(region.kind) {
            let new_base = kods::relocate(region.start, &splices);
            relocate_table(table, region.start, new_base, &splices)?;
        }
    }
    Ok(EntityPlan {
        splices,
        contents: padded,
        tables: rebuilt,
    })
}

/// One entry to add to an entity file ([`plan_add_entries`]).
#[derive(Debug, Clone, Copy)]
pub struct NewEntry<'a> {
    pub kind: usize,
    /// The new entry's number, below 256: past the kind's last slot, or one
    /// of the empty slots at the table's end (every slot from it to the
    /// terminator empty), which battle sets need because their search stops
    /// at the first empty slot.
    pub entry: usize,
    pub content: &'a [u8],
    /// Also add an empty slot after the entry (the shape kind 0's tables have:
    /// every character's model table ends with an empty slot).
    pub trailing_empty: bool,
    /// The new slot's alias, for a table with an alias table (battle sets).
    pub alias: Option<u32>,
}

/// The kinds whose entry tables carry an alias table (battle sets and their
/// sub-sets): every shipped table of kinds 3 and 4 has one, no other kind's
/// does.
pub const ALIASED_KINDS: [usize; 2] = [3, 4];

/// The control word's alias-table bit.
const SECOND_TABLE: u32 = 0x2000_0000;

/// An empty entry table for `kind`: entry 0 empty and the terminator, with
/// the flags of the entity's region table (every shipped entity table shares
/// them) and an alias table for [`ALIASED_KINDS`].
fn new_kind_table(regions_flags: u32, kind: usize) -> KodsTable {
    let aliased = ALIASED_KINDS.contains(&kind);
    KodsTable {
        flags: if aliased {
            regions_flags | SECOND_TABLE
        } else {
            regions_flags & !SECOND_TABLE
        },
        first: vec![0, 0],
        second: aliased.then(|| vec![0, 0]),
    }
}

/// Add entry `entry` to kind `kind` (see [`plan_add_entries`]).
pub fn plan_add_entry(
    file_bytes: u64,
    tables: &EntityTables,
    kind: usize,
    entry: usize,
    content: &[u8],
) -> io::Result<EntityPlan> {
    plan_add_entries(
        file_bytes,
        tables,
        &[NewEntry {
            kind,
            entry,
            content,
            trailing_empty: false,
            alias: None,
        }],
    )
}

/// Add entries to an entity file. Each goes at the end of its kind's region
/// (zero-padded to whole sectors), in order: its slot comes after the kind's
/// last one (with empty slots for any numbers between, zero-length spans as
/// the numbering gaps already are) or is one of the empty slots at the end
/// of the table. Every region after a grown kind moves; the other kinds' entry
/// tables are relative to their regions and do not change. Needs only the
/// file's length. A kind with an empty region and no entry table gets one
/// (written to disc 5 by [`DataCenterWriter::set_entity_tables`]), shaped as
/// shipped tables are, with an alias table for [`ALIASED_KINDS`]. Refused: a
/// kind with no region, a kind whose region holds bytes but has no table, a
/// number that holds bytes or has bytes after it, a number above 255, an alias
/// for a kind without an alias table, and two entries with one number.
pub fn plan_add_entries(
    file_bytes: u64,
    tables: &EntityTables,
    adds: &[NewEntry<'_>],
) -> io::Result<EntityPlan> {
    let (regions, _) = spans(tables, file_bytes)?;
    let mut rebuilt = tables.clone();
    // Per kind: where its bytes go in the original file and the bytes.
    let mut inserts: Vec<(usize, u64, Vec<u8>)> = Vec::new();
    for add in adds {
        let NewEntry {
            kind,
            entry,
            content,
            trailing_empty,
            alias,
        } = *add;
        if content.is_empty() {
            return Err(invalid("a new entry needs at least one byte"));
        }
        if entry > 255 {
            return Err(invalid(
                "entry numbers above 255 cannot be named (one byte)",
            ));
        }
        let region = regions
            .iter()
            .find(|region| region.kind == kind)
            .ok_or_else(|| invalid(format!("the entity has no kind {kind} region")))?;
        let regions_flags = rebuilt.regions.flags;
        let slot = rebuilt
            .kinds
            .get_mut(kind)
            .ok_or_else(|| invalid(format!("the entity has no kind {kind}")))?;
        if slot.is_none() {
            // A kind the character has no table for (Yuri's battle sets):
            // the first entry starts its table, shaped as every shipped one
            // (entry 0 empty, the terminator at the region's end, which an
            // empty region has at 0).
            if region.start != region.end {
                return Err(invalid(format!(
                    "the entity's kind {kind} region holds bytes no table lists; nothing can be \
                     added"
                )));
            }
            *slot = Some(new_kind_table(regions_flags, kind));
        }
        let Some(table) = slot.as_mut() else {
            return Err(invalid(format!(
                "the entity has no kind {kind} entry table"
            )));
        };
        if alias.is_some() && table.second.is_none() {
            return Err(invalid(format!(
                "kind {kind} has no alias table; an alias is only for battle sets (kinds 3 and 4)"
            )));
        }
        let terminator = table
            .first
            .len()
            .checked_sub(1)
            .ok_or_else(|| invalid("the entry table has no terminator"))?;
        let shift = table.shift();
        let end_value = table.first[terminator];
        if end_value == table.sentinel() {
            return Err(invalid("the entry table's terminator is a sentinel"));
        }
        // The kind's bytes so far: the region's own plus earlier additions.
        let grown = inserts
            .iter()
            .find(|(other, _, _)| *other == kind)
            .map_or(0, |(_, _, bytes)| bytes.len() as u64);
        if (u64::from(end_value) << shift) != region.end - region.start + grown {
            return Err(invalid(
                "the entry table does not end where its region ends; nothing can be appended",
            ));
        }
        if entry < terminator
            && table.first[entry..=terminator]
                .iter()
                .any(|&value| value != end_value)
        {
            return Err(invalid(format!(
                "kind {kind} entry {entry} holds bytes or has bytes after it; replace it instead"
            )));
        }
        let padded = (content.len() as u64).div_ceil(SECTOR) * SECTOR;
        if padded % (1u64 << shift) != 0 {
            return Err(invalid("the entry table's unit is larger than a sector"));
        }
        let limit = if table.width() == 2 { 0xffff } else { u32::MAX };
        let new_end = u32::try_from(((u64::from(end_value) << shift) + padded) >> shift)
            .ok()
            .filter(|&value| value < limit)
            .ok_or_else(|| invalid("the entry table cannot hold the new end"))?;
        // Slots up to the new entry (empty), the entry, an optional empty
        // slot, then the terminator.
        let wanted = entry + 1 + usize::from(trailing_empty) + 1;
        let fill = table.second.as_ref().map_or(0, |second| second[terminator]);
        while table.first.len() < wanted {
            table.first.insert(terminator, end_value);
            if let Some(second) = &mut table.second {
                second.insert(terminator, fill);
            }
        }
        for value in &mut table.first[entry + 1..] {
            *value = new_end;
        }
        if let (Some(alias), Some(second)) = (alias, &mut table.second) {
            second[entry] = alias;
        }
        let mut member = content.to_vec();
        member.resize(
            usize::try_from(padded).map_err(|_| invalid("entry length overflow"))?,
            0,
        );
        match inserts.iter_mut().find(|(other, _, _)| *other == kind) {
            Some((_, _, bytes)) => bytes.extend(member),
            None => inserts.push((kind, region.end, member)),
        }
    }
    // Every region after a grown kind moves by that kind's bytes.
    let shift = rebuilt.regions.shift();
    let sentinel = rebuilt.regions.sentinel();
    let limit = if rebuilt.regions.width() == 2 {
        0xffff
    } else {
        u32::MAX
    };
    for slot in 1..rebuilt.regions.first.len() {
        let value = tables.regions.first[slot];
        if value == sentinel {
            continue;
        }
        let position = u64::from(value) << shift;
        let growth: u64 = inserts
            .iter()
            .filter(|(kind, at, _)| *kind < slot && position >= *at)
            .map(|(_, _, bytes)| bytes.len() as u64)
            .sum();
        if growth == 0 {
            continue;
        }
        rebuilt.regions.first[slot] = u32::try_from((position + growth) >> shift)
            .ok()
            .filter(|&value| value < limit)
            .ok_or_else(|| invalid("the region table cannot hold the moved regions"))?;
    }
    inserts.sort_by_key(|(kind, at, _)| (*at, *kind));
    let splices = inserts
        .iter()
        .map(|(_, at, bytes)| Splice {
            start: *at,
            end: *at,
            len: bytes.len() as u64,
        })
        .collect();
    Ok(EntityPlan {
        splices,
        contents: inserts.into_iter().map(|(_, _, bytes)| bytes).collect(),
        tables: rebuilt,
    })
}

/// A decoded group table and the stored SLZ header it came from.
struct Group {
    header: slz::Header,
    decoded: Vec<u8>,
    changed: bool,
}

/// Disc 5 with group tables that can be rewritten. Untouched groups keep
/// their stored SLZ blocks; a changed group is re-encoded with its original
/// mode and encryption, and disc 5's Kods moves the slots after it.
pub struct DataCenterWriter {
    index: Vec<u8>,
    groups: [Option<Group>; 5],
    limit: usize,
}

impl DataCenterWriter {
    pub fn new(index: Vec<u8>, limit: usize) -> io::Result<Self> {
        Kods::parse(&index, 0)?;
        Ok(Self {
            index,
            groups: std::array::from_fn(|_| None),
            limit,
        })
    }

    fn group_slot(group: usize) -> io::Result<usize> {
        if group >= 5 {
            return Err(invalid("invalid datacenter group"));
        }
        Ok(group + 2)
    }

    fn load_group(&mut self, group: usize) -> io::Result<&mut Group> {
        let slot = Self::group_slot(group)?;
        if self.groups[group].is_none() {
            let offset = Kods::parse(&self.index, 0)?
                .internal_address(slot)?
                .ok_or_else(|| invalid("missing datacenter group"))?;
            let block = &self.index[offset..];
            let header = slz::Header::parse(block)?;
            let end = 16usize
                .checked_add(header.compressed_size as usize)
                .ok_or_else(|| invalid("datacenter compressed extent overflow"))?;
            let mut payload = block
                .get(16..end)
                .ok_or_else(|| invalid("truncated datacenter group"))?
                .to_vec();
            if header.encrypted {
                slz::decrypt(&mut payload);
            }
            let decoded =
                slz::decode_payload(&payload, header.mode, header.raw_size as usize, self.limit)?;
            self.groups[group] = Some(Group {
                header,
                decoded,
                changed: false,
            });
        }
        self.groups[group]
            .as_mut()
            .ok_or_else(|| invalid("missing decoded group"))
    }

    /// The decoded group table, as [`datacenter::DataCenter`] reads it.
    pub fn group(&mut self, group: usize) -> io::Result<&[u8]> {
        Ok(&self.load_group(group)?.decoded)
    }

    /// Re-encode `group` on the next [`Self::to_bytes`] even if its table is
    /// unchanged (an encoder round trip).
    pub fn mark_changed(&mut self, group: usize) -> io::Result<()> {
        self.load_group(group)?.changed = true;
        Ok(())
    }

    /// Replace a whole decoded group table.
    pub fn set_group(&mut self, group: usize, decoded: Vec<u8>) -> io::Result<()> {
        Kods::parse(&decoded, 0)?;
        let entry = self.load_group(group)?;
        entry.changed |= entry.decoded != decoded;
        entry.decoded = decoded;
        Ok(())
    }

    /// The disc-5 tables of `entity`, or `None` when it has none.
    pub fn entity_tables(&mut self, entity: u32) -> io::Result<Option<EntityTables>> {
        let location = datacenter::entity_lookup(entity)
            .ok_or_else(|| invalid("entity outside engine ranges"))?;
        EntityTables::read(self.group(location.group)?, location.slot)
    }

    /// Write `tables` for `entity`. Each table goes back to the group slot it
    /// was read from, with any bytes stored after the table kept; a kind the
    /// entity had no table for gets one in its group slot (a sentinel slot),
    /// appended to the group. A table cannot be removed.
    pub fn set_entity_tables(&mut self, entity: u32, tables: &EntityTables) -> io::Result<()> {
        let location = datacenter::entity_lookup(entity)
            .ok_or_else(|| invalid("entity outside engine ranges"))?;
        let current = self
            .entity_tables(entity)?
            .ok_or_else(|| invalid("entity has no tables to replace"))?;
        if tables.kinds.len() != current.kinds.len() {
            return Err(invalid("entity tables must list nine kinds"));
        }
        let first = location.slot * 10;
        let group = self.group(location.group)?;
        let outer = Kods::parse(group, 0)?;
        let slices = outer.internal_slices()?;
        let mut replacements = Vec::new();
        let mut additions = Vec::new();
        let changes = std::iter::once((first, Some(&current.regions), Some(&tables.regions)))
            .chain((0..9).map(|kind| {
                (
                    first + kind + 1,
                    current.kinds[kind].as_ref(),
                    tables.kinds[kind].as_ref(),
                )
            }));
        for (slot, old, new) in changes {
            match (old, new) {
                (Some(old), Some(new)) if old != new => {
                    let slice = slices
                        .iter()
                        .find(|slice| slice.slot == slot)
                        .ok_or_else(|| invalid("entity table slot is absent"))?;
                    let member = &group[slice.offset..slice.offset + slice.bytes];
                    let mut bytes = new.to_bytes()?;
                    bytes.extend_from_slice(member.get(old.byte_len()..).unwrap_or(&[]));
                    replacements.push((slot, bytes));
                }
                (None, Some(new)) => additions.push((slot, new.to_bytes()?)),
                (Some(_), None) => return Err(invalid("cannot remove an entity table")),
                _ => {}
            }
        }
        if replacements.is_empty() && additions.is_empty() {
            return Ok(());
        }
        let mut rebuilt = kods::replace_members(group, &replacements)?;
        // A new table (a kind the entity had none for) goes into its group
        // slot, which holds a sentinel; the group's other tables keep their
        // bytes and values.
        for (slot, bytes) in additions {
            if outer.count <= slot {
                return Err(invalid("the entity's table slot is outside its group"));
            }
            let (splices, contents) = kods::add_slot_splices(&rebuilt, slot, &bytes)?;
            let contents: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
            rebuilt = kods::apply_splices(&rebuilt, &splices, &contents)?;
        }
        self.set_group(location.group, rebuilt)
    }

    /// The rebuilt disc 5, zero-padded to whole sectors as disc files are.
    /// With no group changed it is the original bytes.
    pub fn to_bytes(&self) -> io::Result<Vec<u8>> {
        let mut replacements = Vec::new();
        for (group, entry) in self.groups.iter().enumerate() {
            let Some(entry) = entry.as_ref().filter(|entry| entry.changed) else {
                continue;
            };
            let block =
                slz::encode_block(&entry.decoded, entry.header.mode, entry.header.encrypted)?;
            replacements.push((Self::group_slot(group)?, block));
        }
        if replacements.is_empty() {
            return Ok(self.index.clone());
        }
        let mut out = kods::replace_members(&self.index, &replacements)?;
        let rounded = (out.len() as u64).div_ceil(SECTOR) * SECTOR;
        out.resize(
            usize::try_from(rounded).map_err(|_| invalid("disc 5 length overflow"))?,
            0,
        );
        Ok(out)
    }
}
