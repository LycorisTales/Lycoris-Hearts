use lycoris_core::{DiskIndex, GameBuild};
use lycoris_engine::game_state::{ITEM_PARAMETER_BYTES, SeedSource};
use lycoris_formats::{revision::SourceRevision, source::AssetSource};
use lycoris_session_assets::{SourceAssets, session_initializer::InitializerAssets};
use std::{collections::BTreeMap, io};

struct Source {
    files: BTreeMap<DiskIndex, Vec<u8>>,
}

impl AssetSource for Source {
    fn revision(&self) -> io::Result<SourceRevision> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "in-memory test source",
        ))
    }

    fn indices(&self) -> Vec<DiskIndex> {
        self.files.keys().copied().collect()
    }

    fn size(&self, index: DiskIndex) -> io::Result<u64> {
        self.files
            .get(&index)
            .map(|bytes| bytes.len() as u64)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "fixture file absent"))
    }

    fn read_range(&self, index: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        let bytes = self
            .files
            .get(&index)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "fixture file absent"))?;
        let start = usize::try_from(offset).map_err(io::Error::other)?;
        let length = usize::try_from(length).map_err(io::Error::other)?;
        let end = start
            .checked_add(length)
            .ok_or_else(|| io::Error::other("fixture range overflow"))?;
        bytes
            .get(start..end)
            .map(ToOwned::to_owned)
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "fixture range"))
    }
}

fn datacenter_index() -> Vec<u8> {
    const SLOTS: u32 = 10;
    const EXTERNAL_ENTRIES: u32 = 802;
    let mut index = Vec::new();
    index.extend_from_slice(b"Kods");
    index.extend_from_slice(&SLOTS.to_le_bytes());
    for slot in 0..SLOTS {
        let raw = if slot == 0 || slot == 9 {
            0u32
        } else {
            u32::MAX
        };
        index.extend_from_slice(&raw.to_le_bytes());
    }
    index.extend_from_slice(b"Kods");
    index.extend_from_slice(&EXTERNAL_ENTRIES.to_le_bytes());
    for _ in 0..EXTERNAL_ENTRIES {
        index.extend_from_slice(&u32::MAX.to_le_bytes());
    }
    index
}

fn stored_slz(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + bytes.len());
    out.extend_from_slice(b"SLZ\0");
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(bytes);
    out
}

#[test]
fn bounded_parameter_loader_builds_source_qualified_presets() -> io::Result<()> {
    let mut people = vec![0; 305 * 0x23c];
    people[0x23c + 0x77] = 1;
    let items = vec![0; ITEM_PARAMETER_BYTES];
    let source = Source {
        files: BTreeMap::from([
            (DiskIndex(5), datacenter_index()),
            (DiskIndex(18), stored_slz(&people)),
            (DiskIndex(23), stored_slz(&items)),
        ]),
    };
    let assets = InitializerAssets::load(&source, GameBuild::Debug, "fixture-revision".to_owned())?;
    assert_eq!(assets.character_parameters(), people);
    assert_eq!(assets.item_parameters(), items);
    let blank = assets.blank()?;
    assert_eq!(
        blank.ready().map(|seed| seed.provenance.source),
        Some(SeedSource::Blank)
    );
    let r1 = assets.fresh_r1()?;
    assert_eq!(
        r1.ready().map(|seed| seed.entry.active_map),
        Some(Some(754))
    );
    let r2 = assets.debug_r2()?;
    assert_eq!(
        r2.ready().map(|seed| seed.entry.active_map),
        Some(Some(994))
    );
    Ok(())
}

#[test]
fn japanese_roster_records_widen_into_the_transcribed_layout() -> io::Result<()> {
    const JP_STRIDE: usize = 0x22c;
    let mut people = vec![0u8; 305 * JP_STRIDE];
    // Character 1: a name of eight words, Money 100 at the Japanese +0x4C, an
    // armour selector at the Japanese +0x67, and item 823 in the first slot of
    // the ten-entry bank at the Japanese +0x74.
    let record = JP_STRIDE;
    for word in 0..8u16 {
        let at = record + 0x2c + usize::from(word) * 2;
        people[at..at + 2].copy_from_slice(&(0x0041 + word).to_le_bytes());
    }
    people[record + 0x4c..record + 0x50].copy_from_slice(&100u32.to_le_bytes());
    people[record + 0x67] = 1;
    people[record + 0x74..record + 0x76].copy_from_slice(&823u16.to_le_bytes());
    people[record + 0x76] = 3;
    // And one entry in the hundred-entry bank at the Japanese +0x9C.
    people[record + 0x9c..record + 0x9e].copy_from_slice(&282u16.to_le_bytes());

    let items = vec![0; ITEM_PARAMETER_BYTES];
    let source = Source {
        files: BTreeMap::from([
            (DiskIndex(5), datacenter_index()),
            (DiskIndex(18), stored_slz(&people)),
            (DiskIndex(23), stored_slz(&items)),
        ]),
    };
    let assets = InitializerAssets::load(&source, GameBuild::Japan, "fixture-revision".to_owned())?;
    let widened = assets.character_parameters();
    assert_eq!(
        widened.len(),
        305 * 0x23c,
        "the widened table is the transcribed record's own length"
    );
    let at = 0x23c;
    // The name keeps its offset and its eight words, and the eight words the
    // Japanese record does not carry are zero — a name is NUL-terminated, so
    // nothing decodes differently.
    for word in 0..8u16 {
        let start = at + 0x2c + usize::from(word) * 2;
        assert_eq!(
            u16::from_le_bytes([widened[start], widened[start + 1]]),
            0x0041 + word
        );
    }
    assert!(widened[at + 0x3c..at + 0x4c].iter().all(|byte| *byte == 0));
    assert_eq!(
        u32::from_le_bytes([
            widened[at + 0x5c],
            widened[at + 0x5d],
            widened[at + 0x5e],
            widened[at + 0x5f],
        ]),
        100,
        "Japanese +0x4C Money must land on the transcribed +0x5C"
    );
    assert_eq!(widened[at + 0x77], 1, "armour selector +0x67 -> +0x77");
    assert_eq!(
        u16::from_le_bytes([widened[at + 0x84], widened[at + 0x85]]),
        823,
        "the ten-entry bank +0x74 -> +0x84"
    );
    assert_eq!(widened[at + 0x86], 3);
    assert_eq!(
        u16::from_le_bytes([widened[at + 0xac], widened[at + 0xad]]),
        282,
        "the hundred-entry bank +0x9C -> +0xAC"
    );

    Ok(())
}

/// Each supplied disc image initializes from its own tables and identifies
/// its build from source metadata.
#[test]
fn supplied_disc_images_initialise_from_their_own_tables() -> io::Result<()> {
    for (name, build) in [
        ("LYCORIS_USA_ISO", GameBuild::Usa),
        ("LYCORIS_JAPAN_ISO", GameBuild::Japan),
        // A modified USA disc: its own tables differ from the shipped ones and
        // it must still initialise.
        ("LYCORIS_ALTERNATE_USA_ISO", GameBuild::Usa),
    ] {
        let Some(path) = std::env::var_os(name).map(std::path::PathBuf::from) else {
            continue;
        };
        let (assets, identified, _) = SourceAssets::open(&path)?;
        assert_eq!(identified, build, "{name} identifies from its own evidence");
        let initializer = assets.session_initializer_assets()?;
        let (seed, report) = initializer.fresh_r1_executed()?;
        assert!(report.finished, "{name}: event 800/2 ran to completion");
        assert_eq!(
            report.ticks, 3,
            "{name}: the immediate header prologue precedes three ordinary Run calls"
        );
        assert!(
            report.inventory_add > 0 && report.equipment_updates > 0,
            "{name}: the disc's own 800/2 wrote inventory and equipment"
        );
        let ready = seed
            .ready()
            .ok_or_else(|| io::Error::other(format!("{name} produced no ready seed")))?;
        assert_eq!(ready.entry.active_map, Some(754));
        assert_eq!(ready.state.config.party()[0], 1);
        let (r2_seed, r2_report) = initializer.debug_r2_executed()?;
        assert!(r2_report.finished);
        let r2 = r2_seed
            .ready()
            .ok_or_else(|| io::Error::other("R2 produced no ready seed"))?;
        assert_eq!(r2.entry.active_map, Some(994));
        assert_eq!(r2.entry.global_status, 0x40);
        let returned = r2
            .entry
            .return_location
            .ok_or_else(|| io::Error::other("R2 return location missing"))?;
        assert_eq!(returned.map, 754);
        assert_eq!(returned.position, [-173, 0, 247]);
        assert_eq!(r2.state.config.return_location(), returned);
        assert_eq!(r2.entry.hero_position, ready.entry.hero_position);
        assert_eq!(r2.entry.hero_posture, ready.entry.hero_posture);
        let mut world = lycoris_engine::world::World::new(
            build,
            lycoris_engine::world::PlaybackPolicy::default(),
        );
        world.install_session_seed(r2.clone());
        let installed = world
            .session_seed
            .as_ref()
            .ok_or_else(|| io::Error::other("R2 world seed missing"))?;
        assert_eq!(installed.entry.global_status, 0x40);
        assert_eq!(installed.state.config.return_location(), returned);
    }
    Ok(())
}
