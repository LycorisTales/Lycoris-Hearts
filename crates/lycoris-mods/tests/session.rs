//! End to end without a disc image: a folder game source (disc 5, entity
//! file 1207, a pack) and a mods folder, through `session::load`, the
//! installed layer and `open_source`.
use lycoris_core::DiskIndex;
use lycoris_formats::{
    packing, slz,
    source::{self, AssetSource},
    vfs::Vfs,
};
use lycoris_mods::session::{self, ModState};
use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

fn table(control: u32, values: &[u32]) -> Vec<u8> {
    let mut out = b"Kods".to_vec();
    out.extend_from_slice(&(control | values.len() as u32).to_le_bytes());
    for value in values {
        if (control >> 20) & 3 == 1 {
            out.extend_from_slice(&(*value as u16).to_le_bytes());
        } else {
            out.extend_from_slice(&value.to_le_bytes());
        }
    }
    out
}

/// An internal Kods, 16-bit, shift 2; `None` members are sentinel slots.
fn internal(members: &[Option<Vec<u8>>]) -> Vec<u8> {
    let mut values = Vec::new();
    let mut payload = Vec::new();
    for member in members {
        match member {
            Some(bytes) => {
                values.push((payload.len() / 4) as u32);
                payload.extend_from_slice(bytes);
                payload.resize(payload.len().next_multiple_of(4), 0);
            }
            None => values.push(0xffff),
        }
    }
    let mut out = table(0x0012_0000, &values);
    out.extend(payload);
    out
}

/// Entity 1: kind 0 entries 0 and 1 (one sector each), kind 7 entry 0.
fn jack_group() -> Vec<u8> {
    let mut members: Vec<Option<Vec<u8>>> = vec![None; 20];
    members[10] = Some(table(0x401b_0000, &[0, 2, 2, 2, 2, 2, 2, 2, 3, 3]));
    members[11] = Some(table(0x401b_0000, &[0, 1, 2]));
    members[18] = Some(table(0x401b_0000, &[0, 1]));
    internal(&members)
}

fn disc5() -> io::Result<Vec<u8>> {
    let empty = internal(&[None, None]);
    let mut members = vec![table(0x401b_0000, &[0, 0]), b"other slot".to_vec()];
    members.push(slz::encode_block(&jack_group(), 3, false)?);
    for _ in 0..4 {
        members.push(slz::encode_block(&empty, 3, false)?);
    }
    let mut values = Vec::new();
    let mut payload = Vec::new();
    for member in &members {
        values.push((payload.len() / 4) as u32);
        payload.extend_from_slice(member);
        payload.resize(payload.len().next_multiple_of(4), 0);
    }
    let mut out = table(0x0002_0000, &values);
    out.extend(payload);
    out.resize(out.len().next_multiple_of(2048), 0);
    Ok(out)
}

fn pack(alias: u32, member: &[u8]) -> Vec<u8> {
    let mut out = b"Kods".to_vec();
    out.extend_from_slice(&0x2002_0002u32.to_le_bytes());
    for value in [0, (member.len() / 4) as u32, alias, 0] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(member);
    out
}

fn write_mod(mods: &Path, folder: &str, id: &str, target: &str, piece: &[u8]) -> io::Result<()> {
    let dir = mods.join(folder);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join("mod.toml"),
        format!(
            "id = \"{id}\"\nname = \"{id}\"\nversion = \"1.0\"\n\n[[replace]]\ntarget = \"{target}\"\nfile = \"piece.bin\"\n"
        ),
    )?;
    std::fs::write(dir.join("piece.bin"), piece)
}

struct Fixture {
    root: PathBuf,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn a_mod_set_loads_clashes_reports_and_serves_the_modded_disc() -> io::Result<()> {
    let fixture = Fixture {
        root: std::env::temp_dir().join(format!("lycoris-mods-session-{}", std::process::id())),
    };
    let game = fixture.root.join("game");
    let mods = fixture.root.join("mods");
    std::fs::create_dir_all(&game)?;
    std::fs::write(game.join("5"), disc5()?)?;
    let jack: Vec<u8> = [1u8, 2, 7]
        .iter()
        .flat_map(|&fill| std::iter::repeat_n(fill, 2048))
        .collect();
    std::fs::write(game.join("1207"), &jack)?;
    std::fs::write(game.join("2426"), pack(packing::alias(0, 0, 1), &[1; 2048]))?;
    write_mod(&mods, "a-first", "first", "1207#0.0", &[5; 100])?;
    write_mod(&mods, "b-second", "second", "1207#0.0", &[6; 3000])?;
    write_mod(&mods, "c-broken", "broken", "1207#0.0/3", &[0; 4])?;
    write_mod(&mods, "d-off", "off", "1207#7.0", &[8; 16])?;
    // "off" is not switched on, so it stays off (a new mod starts off).
    let enabled = BTreeSet::from(["first".to_owned(), "second".to_owned(), "broken".to_owned()]);

    let loaded = session::load(&game, &mods, &enabled, 64 << 20);
    let report = &loaded.report;
    let states: Vec<(&str, &ModState)> = report
        .mods
        .iter()
        .map(|entry| (entry.key.as_str(), &entry.state))
        .collect();
    assert_eq!(states.len(), 4, "{states:?}");
    assert_eq!(states[1], ("second", &ModState::Applied { pieces: 1 }));
    assert!(matches!(states[2].1, ModState::Skipped(_)), "{states:?}");
    assert_eq!(states[3], ("off", &ModState::Disabled));
    assert_eq!(report.clashes.len(), 1, "{:?}", report.clashes);
    assert!(report.clashes[0].contains("b-second"));
    assert!(!report.problems.is_empty(), "the broken piece is reported");
    assert!(report.fingerprint.is_some());
    assert_eq!(report.active_mods().len(), 2);
    let layer = loaded.layer.ok_or_else(|| io::Error::other("no layer"))?;

    let previous = source::install_layer(Some(Arc::clone(&layer) as Arc<dyn source::SourceLayer>));
    let result = (|| -> io::Result<()> {
        let modded = source::open_source(&game, 64 << 20)?;
        assert!(matches!(
            modded.revision()?,
            lycoris_formats::revision::SourceRevision::Modded { .. }
        ));
        let mut vfs = Vfs::new(modded.as_ref(), 64 << 20);
        let entry = vfs.read(&"1207#0.0".parse()?)?;
        let mut expected = vec![6u8; 3000];
        expected.resize(4096, 0);
        assert_eq!(entry, expected, "the later mod wins");
        assert_eq!(vfs.read(&"1207#0.1".parse()?)?, vec![2u8; 2048]);
        assert_eq!(
            vfs.read(&"1207#7.0".parse()?)?,
            vec![7u8; 2048],
            "switched off"
        );
        // The packed copy follows the entry.
        let pack_size = modded.size(DiskIndex(2426))?;
        let pack_bytes = modded.read_range(DiskIndex(2426), 0, pack_size)?;
        let member = packing::find(&pack_bytes, packing::alias(0, 0, 1))?
            .ok_or_else(|| io::Error::other("no packed copy"))?;
        assert_eq!(&pack_bytes[member.start..member.end], expected.as_slice());
        // The base disc is untouched.
        let base = source::open_base_source(&game, 64 << 20)?;
        assert_eq!(base.read_range(DiskIndex(1207), 0, 4)?, [1, 1, 1, 1]);
        Ok(())
    })();
    source::install_layer(previous);
    result?;

    // Nothing to apply: no layer, and the report says so.
    let empty = fixture.root.join("no-mods");
    let nothing = session::load(&game, &empty, &BTreeSet::new(), 64 << 20);
    assert!(nothing.layer.is_none());
    assert!(nothing.report.mods.is_empty());
    // The on/off list round-trips.
    let list = fixture.root.join("config").join("mods-enabled.txt");
    session::set_enabled(&list, "second", true)?;
    session::set_enabled(&list, "third", true)?;
    session::set_enabled(&list, "second", false)?;
    assert_eq!(
        session::read_enabled(&list),
        BTreeSet::from(["third".to_owned()])
    );
    Ok(())
}
