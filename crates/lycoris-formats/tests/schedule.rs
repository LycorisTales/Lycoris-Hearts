use lycoris_core::DiskIndex;
use lycoris_formats::{schedule, source::AssetSource};
use std::io;

/// An internal Kods with 32-bit offsets and shift 0.
fn kods(offsets: &[Option<u32>], payload: &[u8]) -> Vec<u8> {
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&(offsets.len() as u32).to_le_bytes());
    for offset in offsets {
        bytes.extend_from_slice(&offset.unwrap_or(u32::MAX).to_le_bytes());
    }
    bytes.extend_from_slice(payload);
    bytes
}

/// An external Kods: values are region offsets, the last slot is a terminator.
fn external(values: &[Option<u32>]) -> Vec<u8> {
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&(values.len() as u32).to_le_bytes());
    for value in values {
        bytes.extend_from_slice(&value.unwrap_or(u32::MAX).to_le_bytes());
    }
    bytes
}

fn evd(tail: &[u8]) -> Vec<u8> {
    let mut bytes = b"EVD\x01".to_vec();
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(tail);
    bytes
}

/// Person 0 answers list numbers 1, 2 and 3 with two payloads (2 aliases 3, and
/// slot 0 aliases slot 1); persons 1 and 2 hold an empty but addressable span;
/// person 3 has no slot at all.
struct Fixture {
    index: Vec<u8>,
    lists: Vec<u8>,
    select: Vec<u8>,
}

impl Fixture {
    fn new() -> Self {
        let first = evd(&[0xf0, 0, 0, 0x90, 0xf0, 0x50, 0x46, 0x98, 0xff, 0, 0, 0]);
        let second = evd(&[0x91, 0x00, 0x00, 0xf0]);
        let mut block = kods(
            &[
                Some(0),
                Some(0),
                Some(first.len() as u32),
                Some(first.len() as u32),
            ],
            &first,
        );
        block.extend_from_slice(&second);
        let mut lists = block;
        lists.resize(0x800, 0);
        let table = external(&[Some(0), Some(0x800), Some(0x800), Some(0x800)]);
        // File 5: slot 7 holds the block table, so the table needs eight slots.
        let mut offsets = vec![None; 8];
        offsets[7] = Some(0);
        Self {
            index: kods(&offsets, &table),
            lists,
            select: kods(&[Some(0), None], &evd(&[])),
        }
    }
}

impl AssetSource for Fixture {
    fn indices(&self) -> Vec<DiskIndex> {
        vec![DiskIndex(5), DiskIndex(184), DiskIndex(185)]
    }
    fn size(&self, index: DiskIndex) -> io::Result<u64> {
        Ok(self.bytes(index)?.len() as u64)
    }
    fn read_range(&self, index: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        let bytes = self.bytes(index)?;
        let start = usize::try_from(offset).map_err(io::Error::other)?;
        let end = usize::try_from(offset + length).map_err(io::Error::other)?;
        bytes
            .get(start..end)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "fixture range"))
    }
}

impl Fixture {
    fn bytes(&self, index: DiskIndex) -> io::Result<&[u8]> {
        match index.0 {
            5 => Ok(&self.index),
            184 => Ok(&self.select),
            185 => Ok(&self.lists),
            _ => Err(io::Error::new(io::ErrorKind::NotFound, "no such file")),
        }
    }
}

#[test]
fn aliased_list_numbers_all_answer_and_name_the_highest_slot() -> io::Result<()> {
    let fixture = Fixture::new();
    let data = schedule::ScheduleData::load(&fixture, 1 << 20)?;
    // Three slot-7 entries survive, two of them empty and still addressable.
    assert_eq!(data.entries().len(), 3);
    assert_eq!(data.blocks().count(), 1);
    let block = data
        .person_block(0)?
        .ok_or_else(|| io::Error::other("missing person 0"))?;

    assert_eq!(
        block
            .numbers
            .iter()
            .map(|entry| (entry.number, entry.canonical))
            .collect::<Vec<_>>(),
        vec![(1, 1), (2, 3), (3, 3)]
    );
    assert_eq!(block.payloads().len(), 2);
    assert_eq!(block.aliases().count(), 1);
    assert_eq!(block.list(2), block.list(3));
    assert_ne!(block.list(1), block.list(2));
    assert_eq!(block.list(4), None);
    // The empty spans are entries with no lists, not missing persons; a person
    // with no slot at all answers the same way.
    assert!(data.person_block(1)?.is_none());
    assert!(data.person_block(2)?.is_none());
    assert!(data.person_block(3)?.is_none());
    assert_eq!(data.select_scripts()?.len(), 1);
    Ok(())
}

#[test]
fn f0_words_decode_as_gonextstep_reads_them() -> io::Result<()> {
    let fixture = Fixture::new();
    let data = schedule::ScheduleData::load(&fixture, 1 << 20)?;
    let block = data
        .person_block(0)?
        .ok_or_else(|| io::Error::other("missing person 0"))?;
    let list = block
        .list(1)
        .ok_or_else(|| io::Error::other("missing list 1"))?;
    let markers = schedule::markers(list, 64)?;
    let [midnight, five] = markers.as_slice() else {
        return Err(io::Error::other("expected two markers"));
    };
    assert_eq!(
        (midnight.mode, midnight.seconds, midnight.ticks),
        (schedule::SCHEDULE_MARKER_MODE, 0, 0)
    );
    assert!(!midnight.restart_flag);

    assert_eq!((five.mode, five.seconds, five.ticks), (1, 18000, 1_080_000));
    assert!(five.restart_flag);
    assert_eq!(schedule::marker(0, 0x0000_00ff), None);
    let percent = schedule::marker(0, 0xa000_64f0).map(|entry| (entry.mode, entry.seconds));
    assert_eq!(percent, Some((schedule::PERCENT_MARKER_MODE, 100)));
    // The walk is bounded, and a truncated final command ends it quietly.
    assert!(schedule::markers(list, 1).is_err());
    assert_eq!(schedule::markers(&list[..list.len() - 1], 64)?.len(), 2);
    Ok(())
}

/// Check the shared structure of the supported releases using explicitly configured source data.
#[test]
fn shipped_schedule_corpus_decodes() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_SOURCE") else {
        println!("skipped: set LYCORIS_GAME_SOURCE to a game folder or ISO to run this");
        return Ok(());
    };
    let source = lycoris_formats::source::open_source(
        std::path::Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let revision = source.revision()?;
    let data = schedule::ScheduleData::load(
        source.as_ref(),
        lycoris_formats::source::DEFAULT_READ_LIMIT as usize,
    )?;
    let mut numbers = 0usize;
    let mut payloads = 0usize;
    let mut aliases = 0usize;
    let mut with_lists = 0usize;
    for entry in data.blocks() {
        let Some(block) = data.person_block(entry.person)? else {
            continue;
        };
        if block.numbers.is_empty() {
            continue;
        }
        with_lists += 1;
        numbers += block.numbers.len();
        payloads += block.payloads().len();
        aliases += block.aliases().count();
        for list in block.payloads() {
            schedule::markers(list, 1 << 16)?;
        }
    }
    assert_eq!(data.blocks().count(), 288);
    assert_eq!(
        (with_lists, numbers, payloads, aliases),
        (275, 459, 439, 20)
    );
    assert_eq!(data.select_scripts()?.len(), 278);
    source.validate_revision(&revision)?;
    Ok(())
}

#[test]
fn action_data_splits_by_sub_slot() -> io::Result<()> {
    let mode2 = kods(&[Some(0)], &evd(&[]));
    let mut payload = mode2.clone();
    payload.extend_from_slice(b"RMF1rest");
    let entry = kods(
        &[None, Some(mode2.len() as u32), Some(0), None, None, None],
        &payload,
    );
    let act = schedule::act_data(&entry, 1 << 20)?;
    assert_eq!(act.mode2.len(), 1);
    assert!(act.mode4.is_empty());
    assert_eq!(
        act.rmf.as_deref().and_then(|b| b.get(..4)),
        Some(&b"RMF1"[..])
    );
    assert!(act.mode_c.is_none() && act.mode_d.is_none());
    assert!(schedule::act_data(b"Kods", 1 << 20).is_err());
    Ok(())
}

#[test]
fn selection_members_are_direct_native_script_pointers() -> io::Result<()> {
    let mut fixture = Fixture::new();

    fixture.select = kods(&[Some(0)], &kods(&[Some(0)], &evd(&[])));
    let data = schedule::ScheduleData::load(&fixture, 1 << 20)?;
    assert!(
        data.select_scripts()
            .is_err_and(|error| error.kind() == io::ErrorKind::InvalidData)
    );
    Ok(())
}
