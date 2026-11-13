//! Replace one Kods member deep inside a disc file and rebuild every
//! container around it, using the same addresses as [`crate::vfs`].
//!
//! The unit of replacement is a whole member as a Kods lists it: an entity
//! entry (`1207#0.1`, listed by disc 5's tables), an internal slot at any
//! depth (`1207#0.1/1`, the model package), or a whole disc file (`1207`). A
//! member may be named decompressed (`1207#0.1/1~0`). Nothing inside a member
//! is edited: a segment chain (`:n`) is replaced only as the whole member that
//! holds it (user decision, 2026-11-11), so a model's meshes, modifiers and
//! scene tree always travel together.
//!
//! The port never compresses (user decision, 2026-11-11): a piece that starts
//! with a valid `SLZ`/`SLE` header replaces a member as stored; an
//! uncompressed piece for an SLZ member, or a `~n` block, is stored (SLZ mode
//! 0, the member's encryption kept), which every decoder reads.
//!
//! When other Kods slots share the replaced slot's payload, only the named
//! slot changes: it gets its own copy (user decision). Replacing an entity
//! entry, or a member inside one, also updates every packed copy of that
//! entry in the packing files (discs `2425 + n`); a copy that already differed
//! from the entry is overwritten and noted, unless the caller keeps variants.
//!
//! [`replace_at`] reads only what it changes (the entry, disc 5, the packs
//! that hold copies) and answers edits ([`FileChange`]) relative to what its
//! source served, so the mod layer can compose them without ever holding a
//! whole rebuilt file.
//!
//! Some disc files are indexed from outside: disc 5 holds a Kods table of
//! their members' spans (the sound discs, the texture banks). A member of
//! one is named `190@3` and a sound clip by its alias, `sound:3/501012`
//! ([`Target`]); [`replace_external`] splices the member and moves the later
//! spans in disc 5. A whole-file or in-file replacement of any file disc 5
//! indexes (those, and the entity files) is refused, because disc 5 would keep
//! the old spans.
use crate::{
    datacenter,
    datacenter_writer::{self, DataCenterWriter},
    kods::{self, Kods, KodsTable, Splice},
    packing::{self, PackIndex},
    paf, seqw, slz,
    source::AssetSource,
    vfs::{Address, Step},
};
use lycoris_core::DiskIndex;
use std::{collections::BTreeMap, fmt, io, str::FromStr, sync::Arc};

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

const BLOCK_LIMIT: usize = 1024;

fn segment_refused() -> io::Error {
    invalid(
        "a chain segment is not replaced on its own; replace the Kods member that holds the chain",
    )
}

/// The SLZ header at the start of `bytes`, when there is a valid one.
fn slz_header(bytes: &[u8]) -> Option<slz::Header> {
    if !matches!(bytes.get(..3), Some(b"SLZ") | Some(b"SLE")) {
        return None;
    }
    slz::Header::parse(bytes).ok()
}

/// What `piece` becomes in place of `original`: itself when it is SLZ data
/// or the original is not, otherwise stored as a one-block SLZ chain (mode
/// 0) with the original's encryption.
fn fit_piece(original: &[u8], piece: &[u8]) -> io::Result<Vec<u8>> {
    if slz_header(piece).is_some() {
        return Ok(piece.to_vec());
    }
    let Some(header) = slz_header(original) else {
        return Ok(piece.to_vec());
    };
    let blocks = slz::chain_blocks(original, BLOCK_LIMIT)?;
    if blocks.len() > 1 {
        return Err(invalid(format!(
            "the member holds {} SLZ blocks; name one decompressed block (~0..~{}) or supply \
             the whole member compressed",
            blocks.len(),
            blocks.len() - 1
        )));
    }
    slz::encode_block(piece, 0, header.encrypted)
}

/// What a replacement names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A [`crate::vfs`] address: a disc file, an entity entry, an internal
    /// slot, a decompressed block (`1207#0.1/1~0`).
    Vfs(Address),
    /// Member `member` of a disc file disc 5 indexes from outside (`190@3`),
    /// with the steps below it (`190@3~0`).
    External {
        disk: DiskIndex,
        member: usize,
        steps: Vec<Step>,
    },
    /// One sound clip, `sound:<kind>/<alias>`: the first slot of the kind's
    /// table with that alias, as `GetKodsIndexFromAlias` finds it.
    Sound { kind: u32, alias: u32 },
}

impl FromStr for Target {
    type Err = io::Error;
    fn from_str(text: &str) -> io::Result<Self> {
        if let Some(rest) = text.strip_prefix("sound:") {
            let (kind, alias) = rest
                .split_once('/')
                .ok_or_else(|| invalid("a sound clip is named sound:<kind>/<alias>"))?;
            let number = |text: &str, what: &str| -> io::Result<u32> {
                if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
                    return Err(invalid(format!("the sound {what} is not a number")));
                }
                text.parse()
                    .map_err(|_| invalid(format!("the sound {what} is too large")))
            };
            let kind = number(kind, "kind")?;
            let alias = number(alias, "alias")?;
            if sound_kind(kind).is_none() {
                return Err(invalid(format!(
                    "sound kind {kind} does not exist; kinds are 0 to {}",
                    seqw::SOUND_KINDS.len() - 1
                )));
            }
            return Ok(Self::Sound { kind, alias });
        }
        if let Some((disk, rest)) = text.split_once('@') {
            let length = rest.bytes().take_while(u8::is_ascii_digit).count();
            if length == 0 || disk.is_empty() || !disk.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(invalid("an indexed member is named <disc>@<member>"));
            }
            let member = rest[..length]
                .parse()
                .map_err(|_| invalid("member index overflow"))?;
            // The steps below the member use the address grammar.
            let address: Address = format!("{disk}{}", &rest[length..]).parse()?;
            if address.region.is_some() {
                return Err(invalid("an indexed member takes no # part"));
            }
            return Ok(Self::External {
                disk: address.disk,
                member,
                steps: address.steps,
            });
        }
        text.parse().map(Self::Vfs)
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn steps(f: &mut fmt::Formatter<'_>, steps: &[Step]) -> fmt::Result {
            for step in steps {
                match step {
                    Step::Internal(index) => write!(f, "/{index}")?,
                    Step::Decompress(index) => write!(f, "~{index}")?,
                    Step::Segment(index) => write!(f, ":{index}")?,
                }
            }
            Ok(())
        }
        match self {
            Self::Vfs(address) => {
                write!(f, "{}", address.disk.0)?;
                if let Some((kind, entry)) = address.region {
                    write!(f, "#{kind}")?;
                    if let Some(entry) = entry {
                        write!(f, ".{entry}")?;
                    }
                }
                steps(f, &address.steps)
            }
            Self::External {
                disk,
                member,
                steps: below,
            } => {
                write!(f, "{}@{member}", disk.0)?;
                steps(f, below)
            }
            Self::Sound { kind, alias } => write!(f, "sound:{kind}/{alias}"),
        }
    }
}

impl Target {
    /// The disc file whose bytes the replacement changes (disc 5 may change
    /// too).
    pub fn disk(&self) -> DiskIndex {
        match self {
            Self::Vfs(address) => address.disk,
            Self::External { disk, .. } => *disk,
            Self::Sound { kind, .. } => {
                sound_kind(*kind).map_or(DiskIndex(u32::MAX), |kind| DiskIndex(kind.disk))
            }
        }
    }
    /// The steps below the named member.
    pub fn steps(&self) -> &[Step] {
        match self {
            Self::Vfs(address) => &address.steps,
            Self::External { steps, .. } => steps,
            Self::Sound { .. } => &[],
        }
    }
}

fn sound_kind(kind: u32) -> Option<&'static seqw::SoundKind> {
    seqw::SOUND_KINDS.iter().find(|entry| entry.kind == kind)
}

/// Disc 5 root entries that index another disc file from outside, beyond the
/// sound and texture tables: the event files (186 low ids, 187 high ids),
/// the message files (204, read by `ReadMessageData` from disc 5 slot 1), the
/// PAF archive (203) and the other-data file (206).
const OTHER_EXTERNAL_TABLES: [(u32, usize); 5] = [
    (186, 0),
    (187, 9),
    (MESSAGE_DISC_FILE, MESSAGE_INDEX_SLOT),
    (paf::PAF_DISC_FILE, paf::PAF_INDEX_SLOT),
    (206, 25),
];

/// The disc file holding the game's message files (Friends Book, books, item
/// help, menus): `204@<n>`.
pub const MESSAGE_DISC_FILE: u32 = 204;
/// The disc-5 root entry indexing [`MESSAGE_DISC_FILE`].
pub const MESSAGE_INDEX_SLOT: usize = 1;

/// The disc-5 root entry holding the external Kods table that indexes
/// `disk`'s members: the event files, the message files, the sound discs
/// (`GetSoundDatas`), the texture banks (`GetTextureFileDatas`), the PAF
/// archive and the other-data file.
pub fn external_table_entry(disk: DiskIndex) -> Option<usize> {
    if let Some(&(_, entry)) = OTHER_EXTERNAL_TABLES
        .iter()
        .find(|(file, _)| *file == disk.0)
    {
        return Some(entry);
    }
    if let Some(kind) = seqw::SOUND_KINDS.iter().find(|kind| kind.disk == disk.0) {
        return kind.slot.checked_sub(seqw::SOUND_SLOT_BIAS);
    }
    disk.0
        .checked_sub(paf::TEXTURE_DISC_FILE_BASE)
        .and_then(paf::texture_index_slot)
}

/// Whether disc 5 holds `disk`'s layout (an entity file, a sound disc or a
/// texture bank), so the file is only changed member by member.
pub fn indexed_by_disc5(disk: DiskIndex) -> bool {
    datacenter::entity_for_disk(disk).is_some() || external_table_entry(disk).is_some()
}

/// Refuse replacing `disk` whole, or inside without naming an entry, when disc
/// 5 holds its layout ([`indexed_by_disc5`]).
pub fn check_whole_file(disk: DiskIndex) -> io::Result<()> {
    if !indexed_by_disc5(disk) {
        return Ok(());
    }
    Err(invalid(if datacenter::entity_for_disk(disk).is_some() {
        format!(
            "disc 5 lists the layout of disc file {}; replace one of its entries \
             ({}#kind.entry) instead",
            disk.0, disk.0
        )
    } else {
        format!(
            "disc 5 indexes disc file {}; replace one of its members ({}@member) or sound \
             clips (sound:kind/alias) instead",
            disk.0, disk.0
        )
    }))
}

/// Replace what `target` names; see [`replace_at`] and [`replace_external`].
pub fn replace_target(
    source: &dyn AssetSource,
    target: &Target,
    piece: &[u8],
    options: &ReplaceOptions<'_>,
    limit: usize,
) -> io::Result<Rebuild> {
    match target {
        Target::Vfs(address) => replace_at(source, address, piece, options, limit),
        Target::External {
            disk,
            member,
            steps,
        } => replace_external(source, *disk, Member::Slot(*member), steps, piece, limit),
        Target::Sound { kind, alias } => {
            let kind = sound_kind(*kind).ok_or_else(|| invalid("no such sound kind"))?;
            replace_external(
                source,
                DiskIndex(kind.disk),
                Member::Alias(*alias),
                &[],
                piece,
                limit,
            )
        }
    }
}

/// Which member of an external table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Member {
    /// The slot itself.
    Slot(usize),
    /// The first slot whose alias (second table) matches.
    Alias(u32),
}

/// Disc 5 as `source` serves it, within `limit`.
fn read_disc5(source: &dyn AssetSource, limit: usize) -> io::Result<Vec<u8>> {
    let size = source.size(DiskIndex(5))?;
    if size > limit as u64 {
        return Err(invalid("disc file 5 exceeds the byte budget"));
    }
    source.read_range(DiskIndex(5), 0, size)
}

/// Where one member of an externally indexed file is: disc 5's bytes, the
/// table's offset in them and the member's span in `disk`.
struct ExternalMember {
    index: Vec<u8>,
    base: usize,
    span: std::ops::Range<u64>,
}

fn locate_external(
    source: &dyn AssetSource,
    disk: DiskIndex,
    member: Member,
    limit: usize,
) -> io::Result<ExternalMember> {
    let table_entry = external_table_entry(disk).ok_or_else(|| {
        invalid(format!(
            "disc file {} is not indexed from disc 5; name it as a file or a Kods member",
            disk.0
        ))
    })?;
    let index = read_disc5(source, limit)?;
    let base = Kods::parse(&index, 0)?
        .internal_address(table_entry)?
        .ok_or_else(|| invalid("the index table is an empty slot of disc 5"))?;
    let kods = Kods::parse(&index, base)?;
    let slot = match member {
        Member::Slot(slot) => {
            let members = kods.count.saturating_sub(1);
            if slot >= members {
                return Err(invalid(format!(
                    "disc file {} has members 0 to {}; member {slot} is past the end of its \
                     table (a new member is added with [[add]])",
                    disk.0,
                    members.saturating_sub(1)
                )));
            }
            slot
        }
        Member::Alias(alias) => {
            if !kods.has_second_table {
                return Err(invalid("the index table has no alias table"));
            }
            // The terminator slot is not a member; the first match wins.
            (0..kods.count.saturating_sub(1))
                .find(|&slot| kods.raw(slot, true).is_ok_and(|value| value == alias))
                .ok_or_else(|| invalid(format!("the sound kind has no clip with alias {alias}")))?
        }
    };
    let size = source.size(disk)?;
    let span = kods
        .external_span(slot, size)?
        .filter(|span| !span.is_empty())
        .ok_or_else(|| {
            invalid(format!(
                "member {slot} of disc file {} is empty (a new member is added with [[add]])",
                disk.0
            ))
        })?;
    if span.end - span.start > limit as u64 {
        return Err(invalid("member exceeds byte budget"));
    }
    Ok(ExternalMember { index, base, span })
}

/// The span of entity entry `kind.entry` in `disk`, from disc 5's tables.
fn entity_entry_span(
    source: &dyn AssetSource,
    disk: DiskIndex,
    kind: usize,
    entry: usize,
    limit: usize,
) -> io::Result<std::ops::Range<u64>> {
    let entity = datacenter::entity_for_disk(disk)
        .ok_or_else(|| invalid("disk file is not an entity archive"))?;
    let mut center = DataCenterWriter::new(read_disc5(source, limit)?, limit)?;
    let tables = center
        .entity_tables(entity)?
        .ok_or_else(|| invalid("missing datacenter region"))?;
    let (_, spans) = datacenter_writer::spans(&tables, source.size(disk)?)?;
    let span = spans
        .iter()
        .find(|span| span.kind == kind && span.entry == entry)
        .ok_or_else(|| invalid("missing datacenter entry"))?;
    if span.end - span.start > limit as u64 {
        return Err(invalid("entry exceeds byte budget"));
    }
    Ok(span.start..span.end)
}

/// The bytes `target` names, as [`replace_target`] takes a piece for it: a
/// whole file, an entity entry, an indexed member or clip, with the steps
/// below it read like [`read_nested`].
pub fn read_target(source: &dyn AssetSource, target: &Target, limit: usize) -> io::Result<Vec<u8>> {
    let (disk, span, steps) = match target {
        Target::Vfs(address) => {
            let span = match address.region {
                None => {
                    let size = source.size(address.disk)?;
                    if size > limit as u64 {
                        return Err(invalid("disc file exceeds byte budget"));
                    }
                    0..size
                }
                Some((kind, entry)) => {
                    let entry =
                        entry.ok_or_else(|| invalid("a whole kind region is not one member"))?;
                    entity_entry_span(source, address.disk, kind, entry, limit)?
                }
            };
            (address.disk, span, address.steps.as_slice())
        }
        Target::External {
            disk,
            member,
            steps,
        } => (
            *disk,
            locate_external(source, *disk, Member::Slot(*member), limit)?.span,
            steps.as_slice(),
        ),
        Target::Sound { kind, alias } => {
            let kind = sound_kind(*kind).ok_or_else(|| invalid("no such sound kind"))?;
            let disk = DiskIndex(kind.disk);
            (
                disk,
                locate_external(source, disk, Member::Alias(*alias), limit)?.span,
                &[][..],
            )
        }
    };
    let bytes = source.read_range(disk, span.start, span.end - span.start)?;
    read_nested(&bytes, steps, limit)
}

/// Replace one member of `disk`, a file disc 5 indexes from outside: splice
/// the member (rebuilt at `steps`, padded to the table's granule) into the
/// file and move every later span in the table, which is rewritten in place.
/// An empty member (a sentinel or a zero-length span) is never filled.
pub fn replace_external(
    source: &dyn AssetSource,
    disk: DiskIndex,
    member: Member,
    steps: &[Step],
    piece: &[u8],
    limit: usize,
) -> io::Result<Rebuild> {
    if steps.iter().any(|step| matches!(step, Step::Segment(_))) {
        return Err(segment_refused());
    }
    let ExternalMember { index, base, span } = locate_external(source, disk, member, limit)?;
    let table = KodsTable::read(&index, base)?;
    let old = source.read_range(disk, span.start, span.end - span.start)?;
    let mut content = replace_nested(&old, steps, piece, limit)?;
    let shift = table.shift();
    let sentinel = table.sentinel();
    // Keep the alignment every live span shares (sector-aligned files stay
    // so), at least the table's own unit.
    let shared = table
        .first
        .iter()
        .filter(|&&value| value != sentinel && value != 0)
        .map(|&value| (u64::from(value) << shift).trailing_zeros())
        .min()
        .unwrap_or(11)
        .min(11);
    let granule = 1u64 << shift.max(shared);
    let padded = (content.len() as u64).div_ceil(granule) * granule;
    content.resize(
        usize::try_from(padded).map_err(|_| invalid("member exceeds address space"))?,
        0,
    );
    let splice = Splice {
        start: span.start,
        end: span.end,
        len: padded,
    };
    let mut moved = table.clone();
    for value in &mut moved.first {
        if *value == sentinel {
            continue;
        }
        let position = u64::from(*value) << shift;
        let relocated = kods::relocate(position, &[splice]);
        if relocated == position {
            continue;
        }
        *value = u32::try_from(relocated >> shift)
            .ok()
            .filter(|&value| value < sentinel)
            .ok_or_else(|| invalid("the index table cannot hold the moved offsets"))?;
    }
    let table_bytes = moved.to_bytes()?;
    let table_len = table.byte_len() as u64;
    let base = base as u64;
    Ok(Rebuild {
        changes: vec![
            FileChange::new(disk, vec![splice], vec![content]),
            FileChange::new(
                DiskIndex(5),
                vec![Splice {
                    start: base,
                    end: base + table_len,
                    len: table_len,
                }],
                vec![table_bytes],
            ),
        ],
        notes: Vec::new(),
    })
}

/// Add entry `entry` to kind `kind` of entity file `disk` (see
/// [`datacenter_writer::plan_add_entry`]): the file grows at the end of the
/// kind's region and disc 5's tables for the entity are rewritten. No packed
/// copy exists for a new entry, so no pack changes.
pub fn add_entity_entry(
    source: &dyn AssetSource,
    disk: DiskIndex,
    kind: usize,
    entry: usize,
    piece: &[u8],
    limit: usize,
) -> io::Result<Rebuild> {
    let entity = datacenter::entity_for_disk(disk)
        .ok_or_else(|| invalid("disk file is not an entity archive"))?;
    if piece.len() > limit {
        return Err(invalid("entry exceeds byte budget"));
    }
    let size = source.size(disk)?;
    let index_size = source.size(DiskIndex(5))?;
    let mut center = DataCenterWriter::new(read_disc5(source, limit)?, limit)?;
    let tables = center
        .entity_tables(entity)?
        .ok_or_else(|| invalid("missing datacenter region"))?;
    let plan = datacenter_writer::plan_add_entry(size, &tables, kind, entry, piece)?;
    center.set_entity_tables(entity, &plan.tables)?;
    Ok(Rebuild {
        changes: vec![
            FileChange::new(disk, plan.splices, plan.contents),
            FileChange::whole(DiskIndex(5), index_size, center.to_bytes()?),
        ],
        notes: Vec::new(),
    })
}

/// Add entry `entry` to kind `kind` of entity file `disk`, as an `[[add]]`
/// does: [`add_entity_entry`], with `alias` for the alias table battle sets
/// carry. A battle set or sub-set (kinds 3 and 4,
/// [`datacenter_writer::ALIASED_KINDS`]) needs one, since a battle finds its
/// sets by alias (bits 6-11 name the model: `0x40` is model 1), and keeps an
/// empty entry after it, the stop every shipped battle table has. A kind the
/// character has no table for (Yuri's and Nogueira's battle sets) gets one in
/// disc 5 when its region is empty.
pub fn add_entity_entry_aliased(
    source: &dyn AssetSource,
    disk: DiskIndex,
    kind: usize,
    entry: usize,
    piece: &[u8],
    alias: Option<u32>,
    limit: usize,
) -> io::Result<Rebuild> {
    let entity = datacenter::entity_for_disk(disk)
        .ok_or_else(|| invalid("disk file is not an entity archive"))?;
    let battle = datacenter_writer::ALIASED_KINDS.contains(&kind);
    if battle && alias.is_none() {
        return Err(invalid(format!(
            "a battle set (kind {kind}) needs `alias`: battles find sets by it, and bits 6-11 \
             name the model (0x40 is model 1)"
        )));
    }
    if piece.len() > limit {
        return Err(invalid("entry exceeds byte budget"));
    }
    let size = source.size(disk)?;
    let index_size = source.size(DiskIndex(5))?;
    let mut center = DataCenterWriter::new(read_disc5(source, limit)?, limit)?;
    let tables = center
        .entity_tables(entity)?
        .ok_or_else(|| invalid("missing datacenter region"))?;
    let new_table = tables.kinds.get(kind).is_some_and(Option::is_none);
    let plan = datacenter_writer::plan_add_entries(
        size,
        &tables,
        &[datacenter_writer::NewEntry {
            kind,
            entry,
            content: piece,
            trailing_empty: battle,
            alias,
        }],
    )?;
    center.set_entity_tables(entity, &plan.tables)?;
    let mut notes = Vec::new();
    if new_table {
        notes.push(format!(
            "the character had no kind {kind} table; disc 5 now has one"
        ));
    }
    Ok(Rebuild {
        changes: vec![
            FileChange::new(disk, plan.splices, plan.contents),
            FileChange::whole(DiskIndex(5), index_size, center.to_bytes()?),
        ],
        notes,
    })
}

/// Add `piece` as the new thing `target` names, as an `[[add]]` does:
/// - a sound clip, `sound:<kind>/<alias>` ([`add_sound`]);
/// - an entity entry, `<disc>#<kind>.<entry>` ([`add_entity_entry_aliased`],
///   with `alias` for battle sets);
/// - a member of a file disc 5 indexes, `186@900`, `191@510` or an empty
///   `192@88` ([`add_external`], with `alias` for a table that has an alias
///   table);
/// - an internal Kods slot below any of those or below a disc file,
///   `186@500/20` ([`add_internal`]).
///
/// New models (`<disc>#0.<n>` built from another model) are
/// [`add_entity_model`].
pub fn add_target(
    source: &dyn AssetSource,
    target: &Target,
    piece: &[u8],
    alias: Option<u32>,
    options: &ReplaceOptions<'_>,
    limit: usize,
) -> io::Result<Rebuild> {
    if target
        .steps()
        .iter()
        .any(|step| matches!(step, Step::Segment(_)))
    {
        return Err(segment_refused());
    }
    if let Target::Sound { kind, alias: clip } = target {
        if alias.is_some() {
            return Err(invalid(
                "a sound clip is named by its alias (sound:<kind>/<alias>); `alias` is not used",
            ));
        }
        return add_sound(source, *kind, *clip, piece, limit);
    }
    if !target.steps().is_empty() {
        if alias.is_some() {
            return Err(invalid(
                "`alias` is for battle sets and indexed members, not internal slots",
            ));
        }
        // `…/<slot>` takes the member as stored; `…/<slot>~0` takes it
        // decompressed (an event script's inner Kods, as `mod event-import`
        // writes it), stored as a one-block SLZ chain (mode 0, never
        // compressed by the port) with its siblings' encryption.
        let (slot, parent_steps, decoded) = match target.steps() {
            [parent @ .., Step::Internal(slot)] => (*slot, parent, false),
            [parent @ .., Step::Internal(slot), Step::Decompress(0)] => (*slot, parent, true),
            _ => {
                return Err(invalid(
                    "an [[add]] names a new member: an internal slot (…/<slot>, or …/<slot>~0 \
                     decompressed), an indexed member (<disc>@<member>), an entity entry \
                     (<disc>#<kind>.<entry>) or a sound clip",
                ));
            }
        };
        let mut parent = target.clone();
        match &mut parent {
            Target::Vfs(address) => address.steps = parent_steps.to_vec(),
            Target::External { steps, .. } => *steps = parent_steps.to_vec(),
            Target::Sound { .. } => {}
        }
        if decoded {
            let siblings = read_target(source, &parent, limit)?;
            let encrypted = sibling_encryption(&siblings);
            let block = slz::encode_block(piece, 0, encrypted)?;
            return add_internal(source, &parent, slot, &block, options, limit);
        }
        return add_internal(source, &parent, slot, piece, options, limit);
    }
    match target {
        Target::External { disk, member, .. } => {
            add_external(source, *disk, *member, piece, alias, limit)
        }
        Target::Vfs(address) => match address.region {
            Some((kind, Some(entry))) => {
                add_entity_entry_aliased(source, address.disk, kind, entry, piece, alias, limit)
            }
            _ => Err(invalid(
                "a disc file or a whole kind region is replaced, not added; add an entity entry \
                 (<disc>#<kind>.<entry>), an indexed member (<disc>@<member>) or a slot \
                 (…/<slot>)",
            )),
        },
        Target::Sound { .. } => Err(invalid("a sound clip is added by its alias")),
    }
}

/// Whether the SLZ members of the Kods `bytes` holds are encrypted (`SLE`):
/// the first member that is an SLZ block says; unencrypted when none is.
fn sibling_encryption(bytes: &[u8]) -> bool {
    let Ok(kods) = Kods::parse(bytes, 0) else {
        return false;
    };
    let Ok(slices) = kods.internal_slices() else {
        return false;
    };
    slices
        .iter()
        .find_map(|slice| slz_header(&bytes[slice.offset..slice.offset + slice.bytes]))
        .is_some_and(|header| header.encrypted)
}

/// Add internal slot `slot` to the Kods `parent` holds
/// ([`kods::add_slot_splices`]: past the table, or a sentinel slot) and
/// rebuild around it as a replacement of `parent` ([`replace_target`]): an
/// event's outer Kods grows by one script (`186@500/20`), and the event
/// member, the event file and disc 5's table move with it. A compressed
/// parent is named decompressed (`…~0/<slot>`).
pub fn add_internal(
    source: &dyn AssetSource,
    parent: &Target,
    slot: usize,
    piece: &[u8],
    options: &ReplaceOptions<'_>,
    limit: usize,
) -> io::Result<Rebuild> {
    if piece.is_empty() {
        return Err(invalid("a new member needs at least one byte"));
    }
    if piece.len() > limit {
        return Err(invalid("member exceeds byte budget"));
    }
    let bytes = read_target(source, parent, limit)?;
    if bytes.get(..4) != Some(b"Kods") {
        return Err(invalid(if slz_header(&bytes).is_some() {
            format!(
                "{parent} is compressed; name the slot in its decompressed block \
                 ({parent}~0/{slot})"
            )
        } else {
            format!("{parent} holds no Kods table to add slot {slot} to")
        }));
    }
    let (splices, contents) = kods::add_slot_splices(&bytes, slot, piece)
        .map_err(|error| invalid(format!("{parent}: {error}")))?;
    let contents: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
    let grown = kods::apply_splices(&bytes, &splices, &contents)?;
    replace_target(source, parent, &grown, options, limit)
}

/// Add member `slot` to `disk`, a file disc 5 indexes from outside (events
/// `186@900`, textures `191@510`, messages `204@61`), or fill a member that
/// is empty inside the table (`192@88`). The piece is padded to the table's
/// granule like [`replace_external`]'s.
///
/// - **Past the table's end:** the member goes where the terminator points
///   (the end of the indexed data) and the table grows to it: the numbers
///   between become empty members (zero-length spans at the old end, the shape
///   ReMiX's own event table has) and a new terminator closes it.
/// - **An empty member inside the table:** the bytes go at its position and
///   every member after it moves; empty members before it stay where they are.
///
/// The table is rewritten in disc 5 and disc 5's root Kods moves every member
/// after it ([`kods::replace_members_splices`]). Refused: a member that holds
/// bytes (replace it), a sentinel slot, the sound discs (a clip is added by
/// its alias, [`add_sound`]), and a table with an alias table without `alias`.
pub fn add_external(
    source: &dyn AssetSource,
    disk: DiskIndex,
    slot: usize,
    piece: &[u8],
    alias: Option<u32>,
    limit: usize,
) -> io::Result<Rebuild> {
    let entry = external_table_entry(disk).ok_or_else(|| {
        invalid(format!(
            "disc file {} is not indexed from disc 5; name it as a file or a Kods member",
            disk.0
        ))
    })?;
    if seqw::SOUND_KINDS.iter().any(|kind| kind.disk == disk.0) {
        return Err(invalid(
            "a new sound clip is added by its alias (sound:<kind>/<alias>)",
        ));
    }
    if piece.is_empty() || piece.len() > limit {
        return Err(invalid("a new member must be 1 byte to the byte budget"));
    }
    let index = read_disc5(source, limit)?;
    let root = Kods::parse(&index, 0)?;
    let base = root
        .internal_address(entry)?
        .ok_or_else(|| invalid("the index table is an empty slot of disc 5"))?;
    let table = KodsTable::read(&index, base)?;
    let terminator = table
        .first
        .len()
        .checked_sub(1)
        .ok_or_else(|| invalid("the index table has no terminator slot"))?;
    let (shift, sentinel) = (table.shift(), table.sentinel());
    let end_value = table.first[terminator];
    if end_value == sentinel {
        return Err(invalid("the index table's terminator is a sentinel"));
    }
    match (&table.second, alias) {
        (None, Some(_)) => {
            return Err(invalid(format!(
                "disc file {}'s index has no alias table; `alias` is not used",
                disk.0
            )));
        }
        (Some(_), None) => {
            return Err(invalid(format!(
                "disc file {}'s index has an alias table; the new member needs `alias`",
                disk.0
            )));
        }
        _ => {}
    }
    let shared = table
        .first
        .iter()
        .filter(|&&value| value != sentinel && value != 0)
        .map(|&value| (u64::from(value) << shift).trailing_zeros())
        .min()
        .unwrap_or(11)
        .min(11);
    let granule = 1u64 << shift.max(shared);
    let padded = (piece.len() as u64).div_ceil(granule) * granule;
    let units = padded >> shift;
    let moved = |value: u32| -> io::Result<u32> {
        u64::from(value)
            .checked_add(units)
            .and_then(|value| u32::try_from(value).ok())
            .filter(|&value| value < sentinel)
            .ok_or_else(|| invalid("the index table cannot hold the moved offsets"))
    };
    let mut grown = table.clone();
    let mut notes = Vec::new();
    let position = if slot < terminator {
        let value = table.first[slot];
        if value == sentinel {
            return Err(invalid(format!(
                "member {slot} of disc file {} is a sentinel slot; it cannot be filled",
                disk.0
            )));
        }
        if table.first[slot + 1] != value {
            return Err(invalid(format!(
                "member {slot} of disc file {} holds bytes; replace it instead",
                disk.0
            )));
        }
        let position = u64::from(value) << shift;
        for (index, value) in grown.first.iter_mut().enumerate() {
            if *value == sentinel {
                continue;
            }
            let at = u64::from(*value) << shift;
            if at > position || (at == position && index > slot) {
                *value = moved(*value)?;
            }
        }
        if let (Some(second), Some(alias)) = (&mut grown.second, alias) {
            second[slot] = alias;
        }
        position
    } else {
        let position = u64::from(end_value) << shift;
        if position > source.size(disk)? {
            return Err(invalid(format!(
                "disc file {}'s index ends past the file",
                disk.0
            )));
        }
        // Anything stored past the terminator's position (no shipped table
        // has such a value) moves with the data after it.
        for value in &mut grown.first[..terminator] {
            if *value != sentinel && (u64::from(*value) << shift) > position {
                *value = moved(*value)?;
            }
        }
        let closing = grown.second.as_ref().map_or(0, |second| second[terminator]);
        grown.first.truncate(terminator);
        if let Some(second) = &mut grown.second {
            second.truncate(terminator);
        }
        for _ in terminator..=slot {
            grown.first.push(end_value);
            if let Some(second) = &mut grown.second {
                second.push(0);
            }
        }
        grown.first.push(moved(end_value)?);
        if let Some(second) = &mut grown.second {
            second.push(closing);
            if let Some(alias) = alias {
                second[slot] = alias;
            }
        }
        if slot > terminator {
            notes.push(format!(
                "members {terminator} to {} of disc file {} are empty",
                slot - 1,
                disk.0
            ));
        }
        position
    };
    let mut content = piece.to_vec();
    content.resize(
        usize::try_from(padded).map_err(|_| invalid("member exceeds address space"))?,
        0,
    );
    // The table's member in disc 5, with whatever followed the table kept.
    let member = root
        .internal_slices()?
        .into_iter()
        .find(|slice| slice.slot == entry)
        .ok_or_else(|| invalid("the index table's slot is absent"))?;
    let old_member = &index[member.offset..member.offset + member.bytes];
    let mut new_member = grown.to_bytes()?;
    new_member.extend_from_slice(old_member.get(table.byte_len()..).unwrap_or(&[]));
    let (splices, contents) = kods::replace_members_splices(&index, &[(entry, new_member)])?;
    Ok(Rebuild {
        changes: vec![
            FileChange::new(
                disk,
                vec![Splice {
                    start: position,
                    end: position,
                    len: padded,
                }],
                vec![content],
            ),
            FileChange::new(DiskIndex(5), splices, contents),
        ],
        notes,
    })
}

/// Add model `number` to entity file `disk`, built from model `from`: the new
/// kind-0 entry is model `from`'s entry with its package (member 1) replaced
/// by `package` (or `package` itself when it is a whole model entry, a Kods),
/// so attributes, collision and the embedded animations are `from`'s; the
/// field animations (kind 1) and the ambient set (kind 6) get copies of
/// `from`'s entries under the same number, which loading model `number`
/// needs, unless an entry of that kind is already there under `number`
/// (added before the model, e.g. another character's field set, as ReMiX's
/// Jack 45 has Ridley's): that one is kept. `number` must be odd (even
/// numbers are battle variants), past every slot of kind 0 (empty entries are
/// never filled) and at most 254; no pack may already name an entry it adds.
///
/// With `battle`, model `from`'s battle sets are copied too (characters other
/// than Jack, whose sets follow his weapon class). A battle looks a model's
/// sets up in kind 3 by alias (bits 6-11 the model), walking entries 1, 2, …
/// and stopping at the first empty one, so the copies go into the empty slots
/// at the end of the list (the one place the "never filled" rule gives way,
/// as an option), with the alias naming `number`; kind 4 gets the matching
/// entries at the same numbers. `number` must then be at most 63.
#[allow(clippy::too_many_arguments)]
pub fn add_entity_model(
    source: &dyn AssetSource,
    disk: DiskIndex,
    number: usize,
    from: usize,
    package: &[u8],
    battle: bool,
    packs: Option<&PackIndex>,
    limit: usize,
) -> io::Result<Rebuild> {
    let entity = datacenter::entity_for_disk(disk)
        .ok_or_else(|| invalid("disk file is not an entity archive"))?;
    if number % 2 == 0 || number > 254 {
        return Err(invalid(format!(
            "model {number}: a new model number is odd (even numbers are battle variants) and at \
             most 254"
        )));
    }
    let size = source.size(disk)?;
    let index_size = source.size(DiskIndex(5))?;
    let mut center = DataCenterWriter::new(read_disc5(source, limit)?, limit)?;
    let tables = center
        .entity_tables(entity)?
        .ok_or_else(|| invalid("missing datacenter region"))?;
    let (_, spans) = datacenter_writer::spans(&tables, size)?;
    let entry_of = |kind: usize, entry: usize| -> io::Result<Option<Vec<u8>>> {
        match spans
            .iter()
            .find(|span| span.kind == kind && span.entry == entry && span.end > span.start)
        {
            Some(span) => {
                if span.end - span.start > limit as u64 {
                    return Err(invalid("entry exceeds byte budget"));
                }
                source
                    .read_range(disk, span.start, span.end - span.start)
                    .map(Some)
            }
            None => Ok(None),
        }
    };
    let model = entry_of(0, from)?
        .ok_or_else(|| invalid(format!("the character has no model {from} to copy")))?;
    let entry = if package.starts_with(b"Kods") {
        package.to_vec()
    } else {
        replace_nested(&model, &[Step::Internal(1)], package, limit)?
    };
    let mut copies: Vec<(usize, Vec<u8>)> = Vec::new();
    // Kind 1/6 entries the mod set already added under `number` are kept.
    let mut kept: Vec<usize> = Vec::new();
    for kind in [1usize, 6] {
        if tables.kinds.get(kind).is_none_or(Option::is_none) {
            continue;
        }
        if spans
            .iter()
            .any(|span| span.kind == kind && span.entry == number && span.end > span.start)
        {
            kept.push(kind);
        } else if let Some(bytes) = entry_of(kind, from)? {
            copies.push((kind, bytes));
        }
    }
    if let Some(packs) = packs {
        let (Ok(number8), Ok(entity16)) = (u8::try_from(number), u16::try_from(entity)) else {
            return Err(invalid("the model number does not fit a pack alias"));
        };
        let added = std::iter::once(0usize).chain(copies.iter().map(|(kind, _)| *kind));
        for kind in added {
            let kind = u8::try_from(kind).map_err(|_| invalid("entity kind overflow"))?;
            if !packs
                .copies(packing::alias(kind, number8, entity16))
                .is_empty()
            {
                return Err(invalid(format!(
                    "a packing file already holds entry {kind}.{number} of this character"
                )));
            }
        }
    }
    let mut notes = Vec::new();
    // Battle sets: (kind, number, bytes, alias).
    let mut battle_sets: Vec<(usize, usize, Vec<u8>, Option<u32>)> = Vec::new();
    if battle && entity == 1 {
        notes.push(
            "Jack's battle sets follow his weapon class; `battle` is not used for him".to_owned(),
        );
    } else if battle {
        if number > 63 {
            return Err(invalid(format!(
                "model {number}: a battle set's alias names models up to 63"
            )));
        }
        let sets = tables
            .kinds
            .get(3)
            .and_then(Option::as_ref)
            .ok_or_else(|| invalid("the character has no battle sets (kind 3) to copy"))?;
        let aliases = sets
            .second
            .as_ref()
            .ok_or_else(|| invalid("the battle sets have no alias table"))?;
        let terminator = sets.first.len().saturating_sub(1);
        let filled = |kind: usize, entry: usize| {
            spans
                .iter()
                .any(|span| span.kind == kind && span.entry == entry && span.end > span.start)
        };
        // The search walks entries 1, 2, … and stops at the first empty one.
        let first_empty = (1..terminator)
            .find(|&entry| !filled(3, entry))
            .unwrap_or(terminator);
        if (first_empty..terminator).any(|entry| filled(3, entry)) {
            return Err(invalid(
                "the battle list has an empty entry before its last set; a new set there could \
                 not be reached",
            ));
        }
        let matches: Vec<(usize, u32)> = (1..first_empty)
            .filter(|&entry| (aliases[entry] >> 6) & 0x3f == from as u32)
            .map(|entry| (entry, aliases[entry]))
            .collect();
        if matches.is_empty() {
            notes.push(format!(
                "model {from} has no battle sets of its own; battles use the field animations"
            ));
        }
        let with_model = |alias: u32| (alias & !(0x3f << 6)) | ((number as u32) << 6);
        let sub_aliases = tables
            .kinds
            .get(4)
            .and_then(Option::as_ref)
            .and_then(|table| table.second.clone());
        for (index, (entry, alias)) in matches.into_iter().enumerate() {
            let at = first_empty + index;
            if let Some(bytes) = entry_of(3, entry)? {
                battle_sets.push((3, at, bytes, Some(with_model(alias))));
            }
            if tables.kinds.get(4).is_some_and(Option::is_some)
                && let Some(bytes) = entry_of(4, entry)?
            {
                let alias = sub_aliases
                    .as_ref()
                    .and_then(|aliases| aliases.get(entry).copied())
                    .map(with_model);
                battle_sets.push((4, at, bytes, alias));
            }
        }
    }
    let mut adds = vec![datacenter_writer::NewEntry {
        kind: 0,
        entry: number,
        content: &entry,
        trailing_empty: true,
        alias: None,
    }];
    for (kind, bytes) in &copies {
        adds.push(datacenter_writer::NewEntry {
            kind: *kind,
            entry: number,
            content: bytes,
            trailing_empty: false,
            alias: None,
        });
    }
    for (kind, at, bytes, alias) in &battle_sets {
        adds.push(datacenter_writer::NewEntry {
            kind: *kind,
            entry: *at,
            content: bytes,
            trailing_empty: false,
            alias: *alias,
        });
    }
    let plan = datacenter_writer::plan_add_entries(size, &tables, &adds)?;
    center.set_entity_tables(entity, &plan.tables)?;
    notes.insert(
        0,
        format!(
            "model {number} added from model {from} (kind 0{}{}){}",
            copies
                .iter()
                .map(|(kind, _)| format!(", kind {kind}"))
                .collect::<String>(),
            if battle_sets.is_empty() {
                String::new()
            } else {
                format!(", {} battle set entries", battle_sets.len())
            },
            kept.iter()
                .map(|kind| format!("; kind {kind} entry {number} was added before it and is kept"))
                .collect::<String>()
        ),
    );
    if entity != 1 && number > 63 {
        notes.push(format!(
            "model {number} is above 63: battles cannot name it in a battle set alias"
        ));
    }
    Ok(Rebuild {
        changes: vec![
            FileChange::new(disk, plan.splices, plan.contents),
            FileChange::whole(DiskIndex(5), index_size, center.to_bytes()?),
        ],
        notes,
    })
}

/// Add a new clip `alias` to sound kind `kind`: the clip goes at the end of
/// the kind's data (where the terminator slot points, padded to the table's
/// granule), and the kind's table gains a slot before its terminator with
/// that offset and alias. The table grows in disc 5, so disc 5's root Kods
/// moves every member after it ([`kods::replace_members_splices`]). An alias
/// the kind already has is refused: that is a replacement.
pub fn add_sound(
    source: &dyn AssetSource,
    kind: u32,
    alias: u32,
    piece: &[u8],
    limit: usize,
) -> io::Result<Rebuild> {
    let kind = sound_kind(kind).ok_or_else(|| invalid("no such sound kind"))?;
    let disk = DiskIndex(kind.disk);
    let entry = kind
        .slot
        .checked_sub(seqw::SOUND_SLOT_BIAS)
        .ok_or_else(|| invalid("sound kind slot below the entry bias"))?;
    let index = read_disc5(source, limit)?;
    let root = Kods::parse(&index, 0)?;
    let base = root
        .internal_address(entry)?
        .ok_or_else(|| invalid("the sound table is an empty slot of disc 5"))?;
    let table = KodsTable::read(&index, base)?;
    let aliases = table
        .second
        .as_ref()
        .ok_or_else(|| invalid("the sound table has no alias table"))?;
    let terminator = table
        .first
        .len()
        .checked_sub(1)
        .ok_or_else(|| invalid("the sound table has no terminator slot"))?;
    if aliases[..terminator].contains(&alias) {
        return Err(invalid(format!(
            "sound kind {} already has a clip with alias {alias}; replace it instead",
            kind.kind
        )));
    }
    let shift = table.shift();
    let sentinel = table.sentinel();
    let end_value = table.first[terminator];
    if end_value == sentinel {
        return Err(invalid("the sound table's terminator is a sentinel"));
    }
    let start = u64::from(end_value) << shift;
    let size = source.size(disk)?;
    if start > size {
        return Err(invalid("the sound table ends past its disc file"));
    }
    if piece.is_empty() || piece.len() > limit {
        return Err(invalid("a sound clip must be 1 byte to the byte budget"));
    }
    let shared = table
        .first
        .iter()
        .filter(|&&value| value != sentinel && value != 0)
        .map(|&value| (u64::from(value) << shift).trailing_zeros())
        .min()
        .unwrap_or(11)
        .min(11);
    let granule = 1u64 << shift.max(shared);
    let padded = (piece.len() as u64).div_ceil(granule) * granule;
    let mut content = piece.to_vec();
    content.resize(
        usize::try_from(padded).map_err(|_| invalid("clip exceeds address space"))?,
        0,
    );
    let new_end = u32::try_from((start + padded) >> shift)
        .ok()
        .filter(|&value| value < sentinel)
        .ok_or_else(|| invalid("the sound table cannot hold the new end offset"))?;
    let mut grown = table.clone();
    grown.first.insert(terminator, end_value);
    grown.first[terminator + 1] = new_end;
    if let Some(second) = &mut grown.second {
        second.insert(terminator, alias);
    }
    // The table's member in disc 5, with whatever followed the table kept.
    let member = root
        .internal_slices()?
        .into_iter()
        .find(|slice| slice.slot == entry)
        .ok_or_else(|| invalid("the sound table's slot is absent"))?;
    let old_member = &index[member.offset..member.offset + member.bytes];
    let mut new_member = grown.to_bytes()?;
    new_member.extend_from_slice(old_member.get(table.byte_len()..).unwrap_or(&[]));
    let (splices, contents) = kods::replace_members_splices(&index, &[(entry, new_member)])?;
    Ok(Rebuild {
        changes: vec![
            FileChange::new(
                disk,
                vec![Splice {
                    start,
                    end: start,
                    len: padded,
                }],
                vec![content],
            ),
            FileChange::new(DiskIndex(5), splices, contents),
        ],
        notes: Vec::new(),
    })
}

/// `data` with the piece at `steps` replaced by `piece`, every container on
/// the way rebuilt. `piece` is what [`crate::vfs::Vfs::read_prepared`] reads
/// at that address, with one difference for an internal Kods slot: the piece
/// is the member alone (up to the next member), not the rest of the buffer.
/// A segment step (`:n`) is refused.
pub fn replace_nested(
    data: &[u8],
    steps: &[Step],
    piece: &[u8],
    limit: usize,
) -> io::Result<Vec<u8>> {
    let Some((step, rest)) = steps.split_first() else {
        return fit_piece(data, piece);
    };
    match *step {
        Step::Internal(slot) => {
            let (splices, contents) = replace_internal(data, slot, rest, piece, limit)?;
            let contents: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
            kods::apply_splices(data, &splices, &contents)
        }
        Step::Decompress(block) => {
            if slz::stream_runs_past(data, BLOCK_LIMIT) {
                return Err(invalid(
                    "SLZ chain runs past its member; its bytes are not all known",
                ));
            }
            let blocks = slz::decode_chain(data, limit, BLOCK_LIMIT)?;
            let raw = blocks
                .get(block)
                .ok_or_else(|| invalid("missing compressed block"))?;
            let rebuilt = match rest.split_first() {
                // The decompressed block itself: stored, never compressed.
                None => piece.to_vec(),
                Some(_) => replace_nested(raw, rest, piece, limit)?,
            };
            slz::rebuild_chain_stored(data, &[(block, rebuilt)], BLOCK_LIMIT)
        }
        Step::Segment(_) => Err(segment_refused()),
    }
}

/// Edits to the internal Kods `data` that replace slot `slot`'s member (with
/// the steps below it applied), for that slot alone.
fn replace_internal(
    data: &[u8],
    slot: usize,
    rest: &[Step],
    piece: &[u8],
    limit: usize,
) -> io::Result<(Vec<Splice>, Vec<Vec<u8>>)> {
    if data.get(..4) != Some(b"Kods") {
        return Err(invalid("missing internal Kods slot"));
    }
    let slice = Kods::parse(data, 0)?
        .internal_slices()?
        .into_iter()
        .find(|slice| slice.slot == slot)
        .ok_or_else(|| invalid("missing internal Kods slot"))?;
    let member = &data[slice.offset..slice.offset + slice.bytes];
    let rebuilt = replace_nested(member, rest, piece, limit)?;
    kods::replace_slot_splices(data, slot, rebuilt)
}

/// The member bytes an internal Kods step addresses: the slot's offset up to
/// the next distinct member, as [`replace_nested`] takes them.
pub fn read_nested(data: &[u8], steps: &[Step], limit: usize) -> io::Result<Vec<u8>> {
    let Some((step, rest)) = steps.split_first() else {
        return Ok(data.to_vec());
    };
    match *step {
        Step::Internal(slot) => {
            if data.get(..4) != Some(b"Kods") {
                return Err(invalid("missing internal Kods slot"));
            }
            let slice = Kods::parse(data, 0)?
                .internal_slices()?
                .into_iter()
                .find(|slice| slice.slot == slot)
                .ok_or_else(|| invalid("missing internal Kods slot"))?;
            read_nested(&data[slice.offset..slice.offset + slice.bytes], rest, limit)
        }
        Step::Decompress(block) => {
            let blocks = slz::decode_chain(data, limit, BLOCK_LIMIT)?;
            let raw = blocks
                .get(block)
                .ok_or_else(|| invalid("missing compressed block"))?;
            read_nested(raw, rest, limit)
        }
        Step::Segment(_) => Err(segment_refused()),
    }
}

/// One disc file's edits, relative to the content the source served.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub disk: DiskIndex,
    pub splices: Vec<Splice>,
    pub contents: Vec<Arc<[u8]>>,
}

impl FileChange {
    fn new(disk: DiskIndex, splices: Vec<Splice>, contents: Vec<Vec<u8>>) -> Self {
        Self {
            disk,
            splices,
            contents: contents.into_iter().map(Arc::from).collect(),
        }
    }
    /// The whole file replaced by `bytes`.
    fn whole(disk: DiskIndex, old_len: u64, bytes: Vec<u8>) -> Self {
        let len = bytes.len() as u64;
        Self::new(
            disk,
            vec![Splice {
                start: 0,
                end: old_len,
                len,
            }],
            vec![bytes],
        )
    }
}

/// What one replacement changes: every disc file's edits, and notes for the
/// mods report (packed copies overwritten or kept).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rebuild {
    pub changes: Vec<FileChange>,
    pub notes: Vec<String>,
}

/// How [`replace_at`] treats packed copies.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReplaceOptions<'a> {
    /// Leave packed copies that already differed from the entry as they are.
    pub keep_pack_variants: bool,
    /// Where the packed copies are; `None` updates no packs.
    pub packs: Option<&'a PackIndex>,
}

/// Whether two copies hold the same bytes, ignoring trailing zero padding.
fn same_copy(left: &[u8], right: &[u8]) -> bool {
    let shared = left.len().min(right.len());
    left[..shared] == right[..shared]
        && left[shared..].iter().all(|&byte| byte == 0)
        && right[shared..].iter().all(|&byte| byte == 0)
}

/// Replace the piece at `address` (read through `source`, which may already
/// serve earlier replacements) and return every disc file's edits: the
/// addressed file; disc 5 when an entity's layout moved; and every pack
/// holding a copy of a replaced entity entry, when `options.packs` is given.
///
/// Whole kind regions (`1207#0` without an entry) cannot be replaced, and
/// files outside the entity ranges take no `#` part, as [`crate::vfs`] reads.
pub fn replace_at(
    source: &dyn AssetSource,
    address: &Address,
    piece: &[u8],
    options: &ReplaceOptions<'_>,
    limit: usize,
) -> io::Result<Rebuild> {
    let disk = address.disk;
    let size = source.size(disk)?;
    let Some((kind, entry)) = address.region else {
        check_whole_file(disk)?;
        return replace_file(source, address, piece, size, limit);
    };
    let entry = entry.ok_or_else(|| invalid("a whole kind region cannot be replaced"))?;
    let entity = datacenter::entity_for_disk(disk)
        .ok_or_else(|| invalid("disk file is not an entity archive"))?;
    let index_size = source.size(DiskIndex(5))?;
    let index = source.read_range(DiskIndex(5), 0, index_size)?;
    let mut center = DataCenterWriter::new(index, limit)?;
    let tables = center
        .entity_tables(entity)?
        .ok_or_else(|| invalid("missing datacenter region"))?;
    let (_, spans) = datacenter_writer::spans(&tables, size)?;
    let span = spans
        .iter()
        .find(|span| span.kind == kind && span.entry == entry)
        .ok_or_else(|| invalid("missing datacenter entry"))?;
    if span.end - span.start > limit as u64 {
        return Err(invalid("entry exceeds byte budget"));
    }
    let member = source.read_range(disk, span.start, span.end - span.start)?;
    let rebuilt_entry = replace_nested(&member, &address.steps, piece, limit)?;
    let plan = datacenter_writer::plan_entries(size, &tables, &[(kind, entry, rebuilt_entry)])?;
    // The entry as the entity file now holds it (sector padded).
    let new_copy = plan.contents.first().cloned().unwrap_or_default();
    let mut rebuild = Rebuild::default();
    rebuild
        .changes
        .push(FileChange::new(disk, plan.splices, plan.contents));
    if plan.tables != tables {
        center.set_entity_tables(entity, &plan.tables)?;
        rebuild.changes.push(FileChange::whole(
            DiskIndex(5),
            index_size,
            center.to_bytes()?,
        ));
    }
    if let Some(packs) = options.packs {
        update_packs(
            source,
            packs,
            (kind, entry, entity),
            &member,
            &new_copy,
            options.keep_pack_variants,
            limit,
            &mut rebuild,
        )?;
    }
    Ok(rebuild)
}

/// A replacement in a file outside the datacenter's entity ranges (or the
/// whole of any file).
fn replace_file(
    source: &dyn AssetSource,
    address: &Address,
    piece: &[u8],
    size: u64,
    limit: usize,
) -> io::Result<Rebuild> {
    let disk = address.disk;
    let change = match address.steps.split_first() {
        None => {
            let head = source.read_range(disk, 0, size.min(16))?;
            let bytes = if slz_header(&head).is_some() && slz_header(piece).is_none() {
                if size > limit as u64 {
                    return Err(invalid("disc file exceeds byte budget"));
                }
                fit_piece(&source.read_range(disk, 0, size)?, piece)?
            } else {
                piece.to_vec()
            };
            FileChange::whole(disk, size, bytes)
        }
        Some((first, rest)) => {
            if size > limit as u64 {
                return Err(invalid("disc file exceeds byte budget"));
            }
            let data = source.read_range(disk, 0, size)?;
            match *first {
                Step::Internal(slot) => {
                    let (splices, contents) = replace_internal(&data, slot, rest, piece, limit)?;
                    FileChange::new(disk, splices, contents)
                }
                _ => FileChange::whole(
                    disk,
                    size,
                    replace_nested(&data, &address.steps, piece, limit)?,
                ),
            }
        }
    };
    Ok(Rebuild {
        changes: vec![change],
        notes: Vec::new(),
    })
}

/// Point every packed copy of entity entry `(kind, entry, entity)` at
/// `new_copy`.
#[allow(clippy::too_many_arguments)]
fn update_packs(
    source: &dyn AssetSource,
    packs: &PackIndex,
    (kind, entry, entity): (usize, usize, u32),
    original: &[u8],
    new_copy: &[u8],
    keep_variants: bool,
    limit: usize,
    rebuild: &mut Rebuild,
) -> io::Result<()> {
    let (Ok(kind8), Ok(entry8), Ok(entity16)) = (
        u8::try_from(kind),
        u8::try_from(entry),
        u16::try_from(entity),
    ) else {
        // The alias cannot name it, so no pack holds it.
        return Ok(());
    };
    let alias = packing::alias(kind8, entry8, entity16);
    let mut by_pack: BTreeMap<DiskIndex, Vec<usize>> = BTreeMap::new();
    for &(pack, slot) in packs.copies(alias) {
        by_pack.entry(pack).or_default().push(slot);
    }
    for (pack, slots) in by_pack {
        let size = source.size(pack)?;
        if size > limit as u64 {
            rebuild.notes.push(format!(
                "pack disc {} exceeds the byte budget; its copy of {kind}.{entry} was not updated",
                pack.0
            ));
            continue;
        }
        let bytes = source.read_range(pack, 0, size)?;
        let members = packing::members(&bytes)?;
        let mut replacements = Vec::new();
        for slot in slots {
            let Some(member) = members.iter().find(|member| member.slot == slot) else {
                continue;
            };
            let copy = &bytes[member.start..member.end];
            if !same_copy(copy, original) {
                if keep_variants {
                    rebuild.notes.push(format!(
                        "kept pack disc {} slot {slot}: its copy of entity {entity} entry \
                         {kind}.{entry} differed from the entry",
                        pack.0
                    ));
                    continue;
                }
                rebuild.notes.push(format!(
                    "overwrote pack disc {} slot {slot}: its copy of entity {entity} entry \
                     {kind}.{entry} differed from the entry",
                    pack.0
                ));
            }
            replacements.push((slot, new_copy.to_vec()));
        }
        if replacements.is_empty() {
            continue;
        }
        match packing::replace_members_splices(&bytes, &replacements) {
            Ok((splices, contents)) => rebuild
                .changes
                .push(FileChange::new(pack, splices, contents)),
            Err(error) => rebuild.notes.push(format!(
                "pack disc {}: its copy of entity {entity} entry {kind}.{entry} was not \
                 updated ({error})",
                pack.0
            )),
        }
    }
    Ok(())
}
