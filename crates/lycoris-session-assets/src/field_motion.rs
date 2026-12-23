use lycoris_core::DiskIndex;
use lycoris_formats::{datacenter::DataCenter, kods::Kods, source::AssetSource};
use std::io;

/// Mods add motions to a character's sets, which grows them well past the
/// disc's own sizes.
const READ_LIMIT: usize = 64 * 1024 * 1024;
/// Distinct `(disk, set)` answers kept for the session.
///
/// A cache bound with no engine counterpart (the game re-reads each time). Fixed
/// inline storage, so the cost is stated rather than allocated; a longer run
/// recycles the oldest entry instead of growing.
const CACHE_ENTRIES: usize = 64;

/// The kind half of a packed animation-set id, `(kind << 10) | entry`
/// (`lycoris_engine::animation_driver::ANIM_KIND_SHIFT`), and the entry half's
/// mask (`ANIM_ENTRY_MASK`, `0x3FF`). Restated here because this crate takes
/// no engine dependency in this module.
const ANIM_KIND_SHIFT: u32 = 10;
const ANIM_ENTRY_MASK: u32 = 0x3FF;
/// Kind 1 is the field-motion Kods region, which is the region `load` selects
/// (`region.kind == 1`) and the kind `AnimationDriver`'s own substitution arm
/// tests before it asks for a presence byte.
const FIELD_MOTION_KIND: u32 = 1;
const BATTLE_MOTION_KIND: u32 = 3;

const GROUP_COUNT: usize = 7;

const GROUP_STRIDE: usize = 30;

#[derive(Clone, Copy)]
struct Entry {
    disk: DiskIndex,
    set: u32,
    attributes: Option<([u8; GROUP_COUNT], [u32; 8])>,
}

pub(super) struct Cache {
    entries: [Option<Entry>; CACHE_ENTRIES],
    next: usize,
}

impl Default for Cache {
    fn default() -> Self {
        Self {
            entries: [None; CACHE_ENTRIES],
            next: 0,
        }
    }
}

impl Cache {
    pub(super) fn len(&self) -> usize {
        self.entries.iter().flatten().count()
    }

    /// Fixed inline storage, excluding allocator metadata and process RSS.
    pub(super) fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
    }

    pub(super) fn action(
        &mut self,
        source: &dyn AssetSource,
        disk: DiskIndex,
        set: u32,
        motion: u8,
    ) -> io::Result<Option<bool>> {
        let _ = self.presence(source, disk, set, 0)?;
        Ok(self
            .entries
            .iter()
            .flatten()
            .find(|entry| entry.disk == disk && entry.set == set)
            .and_then(|entry| {
                entry.attributes.map(|attributes| {
                    attributes.1[usize::from(motion) / 32] & (1 << (motion % 32)) != 0
                })
            }))
    }

    pub(super) fn presence(
        &mut self,
        source: &dyn AssetSource,
        disk: DiskIndex,
        set: u32,
        group: u8,
    ) -> io::Result<Option<u8>> {
        // The field motion attributes fill seven stride-30 groups; the battle
        // ones fill five stride-50 groups. Both use the same no-motion bit
        // layout.
        let kind = set >> ANIM_KIND_SHIFT;
        let groups = match kind {
            FIELD_MOTION_KIND => GROUP_COUNT,
            BATTLE_MOTION_KIND => 5,
            _ => return Ok(None),
        };
        if usize::from(group) >= groups {
            return Ok(None);
        }
        if let Some(entry) = self
            .entries
            .iter()
            .flatten()
            .find(|entry| entry.disk == disk && entry.set == set)
        {
            return Ok(entry.attributes.map(|flags| flags.0[usize::from(group)]));
        }

        let attributes = load(source, disk, kind, set & ANIM_ENTRY_MASK)?;
        self.entries[self.next] = Some(Entry {
            disk,
            set,
            attributes,
        });
        self.next = (self.next + 1) % CACHE_ENTRIES;
        Ok(attributes.map(|flags| flags.0[usize::from(group)]))
    }
}

fn load(
    source: &dyn AssetSource,
    disk: DiskIndex,
    kind: u32,
    set: u32,
) -> io::Result<Option<([u8; GROUP_COUNT], [u32; 8])>> {
    let size = source.size(disk)?;
    let mut center = DataCenter::load(source, READ_LIMIT)?;
    let regions = center.regions_of_disk(disk, size)?;
    let Some(entry) = regions
        .iter()
        .find(|region| region.kind == kind as usize)
        .and_then(|region| {
            region
                .entries
                .iter()
                .find(|entry| entry.slot == set as usize)
        })
    else {
        return Ok(None);
    };
    if entry.bytes > READ_LIMIT as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "motion Kods exceeds 64 MiB preparation limit",
        ));
    }
    let bytes = source.read_range(disk, entry.offset, entry.bytes)?;
    if bytes.len() as u64 != entry.bytes {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "motion Kods source returned a short read",
        ));
    }
    let kods = Kods::parse(&bytes, 0)?;
    let (groups, stride) = match kind {
        FIELD_MOTION_KIND => (GROUP_COUNT, GROUP_STRIDE),
        BATTLE_MOTION_KIND => (5, 50),
        _ => unreachable!("presence qualified the motion kind"),
    };
    let mut action = [0u32; 8];
    let action_count = if kind == FIELD_MOTION_KIND {
        30
    } else {
        groups * stride
    };
    for motion in 0..action_count {
        if kods.count > motion * 2 && kods.internal_address(motion * 2)?.is_some() {
            action[motion / 32] |= 1 << (motion % 32);
        }
    }
    Ok(Some((decode_groups(&bytes, groups, stride)?, action)))
}

#[cfg(test)]
fn decode(bytes: &[u8]) -> io::Result<[u8; GROUP_COUNT]> {
    decode_groups(bytes, GROUP_COUNT, GROUP_STRIDE)
}

fn decode_groups(bytes: &[u8], count: usize, stride: usize) -> io::Result<[u8; GROUP_COUNT]> {
    const HAS_MEMBER_2: u8 = 0x10;
    const HAS_MEMBER_4: u8 = 0x01;
    const HAS_MEMBER_3: u8 = 0x02;
    const HAS_MEMBER_5: u8 = 0x04;
    const HAS_MEMBER_6: u8 = 0x08;

    let kods = Kods::parse(bytes, 0)?;
    let present = |index: usize| -> io::Result<bool> {
        let member = index * 2;
        if member >= kods.count {
            return Ok(false);
        }
        Ok(kods.internal_address(member)?.is_some())
    };
    let mut groups = [0u8; GROUP_COUNT];
    for (group, flags) in groups[..count].iter_mut().enumerate() {
        let base = group * stride;
        if present(base + 2)? {
            *flags |= HAS_MEMBER_2;
        }
        if present(base + 4)? {
            *flags |= HAS_MEMBER_4;
        } else if present(base + 3)? {
            *flags |= HAS_MEMBER_3;
        }
        if present(base + 5)? {
            *flags |= HAS_MEMBER_5;
        }
        if present(base + 6)? {
            *flags |= HAS_MEMBER_6;
        }
    }
    Ok(groups)
}

#[cfg(test)]
#[path = "../tests/unit/field_motion_tests.rs"]
mod tests;
