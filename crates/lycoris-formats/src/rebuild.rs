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

/// The disc-5 root entry holding the external Kods table that indexes
/// `disk`'s members: the sound discs (`GetSoundDatas`) and the texture banks
/// (`GetTextureFileDatas`).
pub fn external_table_entry(disk: DiskIndex) -> Option<usize> {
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
    let table = KodsTable::read(&index, base)?;
    let slot = match member {
        Member::Slot(slot) => slot,
        Member::Alias(alias) => {
            let aliases = table
                .second
                .as_ref()
                .ok_or_else(|| invalid("the index table has no alias table"))?;
            // The terminator slot is not a member.
            aliases
                .iter()
                .take(table.first.len().saturating_sub(1))
                .position(|&value| value == alias)
                .ok_or_else(|| invalid(format!("the sound kind has no clip with alias {alias}")))?
        }
    };
    let size = source.size(disk)?;
    let span = kods
        .external_span(slot, size)?
        .filter(|span| !span.is_empty())
        .ok_or_else(|| invalid("the member is empty; empty members are never filled"))?;
    if span.end - span.start > limit as u64 {
        return Err(invalid("member exceeds byte budget"));
    }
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
