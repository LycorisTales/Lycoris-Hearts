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

/// The installed layer is process-wide: tests that install one take turns.
static LAYER_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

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

    let loaded = session::load(
        &game,
        &mods,
        &enabled,
        &session::VoiceDiscs::unknown(),
        64 << 20,
    );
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

    let _turn = LAYER_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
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
    let nothing = session::load(
        &game,
        &empty,
        &BTreeSet::new(),
        &session::VoiceDiscs::unknown(),
        64 << 20,
    );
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

/// Disc 5 with a root Kods of 32 entries; entry 26 indexes sound kind 4
/// (disc 179): alias 100 is sector 0, 200 sector 1, 400 sector 2.
fn voice_disc5() -> Vec<u8> {
    let mut members: Vec<Vec<u8>> = (0..32u8).map(|entry| vec![entry; 8]).collect();
    let offsets = [0u32, 1, 2, 3];
    let aliases = [100u32, 200, 400, 0];
    let mut values = offsets.to_vec();
    values.extend_from_slice(&aliases);
    let mut sound = table(0x200b_0000, &values);
    sound[4..8].copy_from_slice(&(0x200b_0000u32 | offsets.len() as u32).to_le_bytes());
    members[26] = sound;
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
    out
}

fn write_manifest(
    mods: &Path,
    folder: &str,
    body: &str,
    files: &[(&str, &[u8])],
) -> io::Result<()> {
    let dir = mods.join(folder);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join("mod.toml"),
        format!("id = \"{folder}\"\nname = \"{folder}\"\nversion = \"1.0\"\n\n{body}"),
    )?;
    for (name, bytes) in files {
        std::fs::write(dir.join(name), bytes)?;
    }
    Ok(())
}

#[test]
fn form_names_are_validated_per_disc_and_follow_the_loaded_source() -> io::Result<()> {
    use lycoris_formats::{item_names, message_text::GlyphCodec, source::SourceLayer};

    let fixture = Fixture {
        root: std::env::temp_dir().join(format!("lycoris-mods-forms-{}", std::process::id())),
    };
    let game = fixture.root.join("game");
    let mods = fixture.root.join("mods");
    std::fs::create_dir_all(&game)?;
    let namespace = b"BASLUS-21262-*";
    std::fs::write(game.join("27"), namespace)?;
    write_manifest(
        &mods,
        "faithful-names",
        "[[replace]]\ntarget = \"builtin/names/rachel\"\nfile = \"night.txt\"\nrelease = \"usa\"\n\n\
         [[replace]]\ntarget = \"builtin/names/cornelia\"\nfile = \"day.txt\"\nrelease = \"japan\"\n",
        &[
            ("night.txt", b"\xef\xbb\xbfNami\r\n"),
            ("day.txt", b"Other"),
        ],
    )?;
    let load = |enabled: &BTreeSet<String>| {
        session::load(
            &game,
            &mods,
            enabled,
            &session::VoiceDiscs::unknown(),
            1 << 20,
        )
    };
    let mut enabled = BTreeSet::from(["faithful-names".to_owned()]);
    let loaded = load(&enabled);
    assert_eq!(loaded.report.mods[0].state, ModState::Applied { pieces: 1 });
    assert!(
        loaded.report.problems.is_empty(),
        "{:?}",
        loaded.report.problems
    );
    let layer = loaded
        .layer
        .ok_or_else(|| io::Error::other("no form layer"))?;
    assert!(layer.disc().files().is_empty());
    assert_eq!(loaded.report.fingerprint, Some(layer.disc().fingerprint()));
    let base = || source::open_base_source(&game, 1 << 20);
    let first = layer.wrap(&game, base()?)?;
    assert_eq!(first.read_range(DiskIndex(27), 0, 14)?, namespace);
    assert_eq!(first.person_form_name(1), None);
    assert_eq!(first.person_form_name(0), None);
    let codec = GlyphCodec::english()?;
    let name = |source: &dyn AssetSource, form| {
        source
            .person_form_name(form)
            .map(|bytes| item_names::decode_name(&bytes, &codec))
    };
    let expected = |text: &str| {
        Some(item_names::NameText {
            name: text.into(),
            tail: Vec::new(),
        })
    };
    assert_eq!(name(first.as_ref(), 2), expected("Nami"));

    // Two valid independent replacements, followed by invalid attempts at
    // the same night name. Only a valid replacement wins a clash.
    write_manifest(
        &mods,
        "later",
        "[[replace]]\ntarget = \"builtin/names/cornelia\"\nfile = \"day.txt\"\n\n\
         [[replace]]\ntarget = \"builtin/names/rachel\"\nfile = \"night.txt\"\n",
        &[
            ("day.txt", b"ABCDEFGHIJKLMNOP\n"),
            ("night.txt", b"Moon Light"),
        ],
    )?;
    enabled.insert("later".to_owned());
    let invalid: &[&[u8]] = &[
        b"",
        b"   ",
        b"ABC\nDEF",
        b"\xff",
        b"ABCDEFGHIJKLMNOPQ",
        b"{glyph:1234}",
        "😀".as_bytes(),
    ];
    for (index, bytes) in invalid.iter().enumerate() {
        let id = format!("wrong-{index}");
        write_mod(&mods, &id, &id, "builtin/names/rachel", bytes)?;
        enabled.insert(id);
    }
    let loaded = load(&enabled);
    assert_eq!(
        loaded.report.problems.len(),
        invalid.len(),
        "{:?}",
        loaded.report.problems
    );
    assert_eq!(loaded.report.clashes.len(), 1);
    assert!(loaded.report.clashes[0].contains("later wins over faithful-names"));
    assert_ne!(loaded.report.fingerprint, Some(layer.disc().fingerprint()));
    let current = loaded
        .layer
        .ok_or_else(|| io::Error::other("no second layer"))?
        .wrap(&game, base()?)?;
    assert_eq!(name(current.as_ref(), 1), expected("ABCDEFGHIJKLMNOP"));
    assert_eq!(name(current.as_ref(), 2), expected("Moon Light"));
    assert_eq!(name(first.as_ref(), 2), expected("Nami"));

    let invalid_only = load(&BTreeSet::from(["wrong-0".to_owned()]));
    assert!(invalid_only.layer.is_none());
    assert!(invalid_only.report.fingerprint.is_none());
    assert!(load(&BTreeSet::new()).layer.is_none());
    assert_eq!(base()?.person_form_name(2), None);
    Ok(())
}

/// The bytes of kind 4's clip `alias`, as `GetSoundDatas` reads them.
fn clip(source: &dyn AssetSource, alias: u32) -> io::Result<Vec<u8>> {
    let index = lycoris_formats::seqw::SoundIndex::load(source, 1 << 20)?;
    let kind = lycoris_formats::seqw::SOUND_KINDS
        .iter()
        .find(|kind| kind.kind == 4)
        .ok_or_else(|| io::Error::other("no kind 4"))?;
    let table = index.table(kind)?;
    let size = source.size(table.disk())?;
    let span = table
        .span(table.slot_of(alias)?, size)?
        .ok_or_else(|| io::Error::other("empty clip"))?;
    source.read_range(table.disk(), span.start, span.end - span.start)
}

fn padded(fill: u8, len: usize) -> Vec<u8> {
    let mut out = vec![fill; len];
    out.resize(len.next_multiple_of(2048), 0);
    out
}

#[test]
fn voices_follow_each_discs_language_and_builtins_and_streams_load() -> io::Result<()> {
    let fixture = Fixture {
        root: std::env::temp_dir().join(format!("lycoris-mods-voices-{}", std::process::id())),
    };
    let game = fixture.root.join("game");
    let other = fixture.root.join("other");
    let mods = fixture.root.join("mods");
    let sounds: Vec<u8> = [0xa0u8, 0xb0, 0xc0]
        .iter()
        .flat_map(|&fill| std::iter::repeat_n(fill, 2048))
        .collect();
    for (folder, marker) in [(&game, true), (&other, false)] {
        std::fs::create_dir_all(folder)?;
        std::fs::write(folder.join("5"), voice_disc5())?;
        std::fs::write(folder.join("179"), &sounds)?;
        std::fs::write(folder.join("45"), vec![0x45u8; 4096])?;
        if marker {
            // The game disc speaks English, the other disc Japanese.
            std::fs::write(folder.join("999"), b"en")?;
        }
    }
    let replace = |target: &str, language: Option<&str>| {
        let language = language.map_or_else(String::new, |language| {
            format!("language = \"{language}\"\n")
        });
        format!("[[replace]]\ntarget = \"{target}\"\nfile = \"piece.bin\"\n{language}\n")
    };
    write_manifest(
        &mods,
        "a-en",
        &replace("sound:4/200", Some("english")),
        &[("piece.bin", &[0x11; 100])],
    )?;
    write_manifest(
        &mods,
        "b-ja",
        &replace("sound:4/400", Some("japanese")),
        &[("piece.bin", &[0x22; 100])],
    )?;
    write_manifest(
        &mods,
        "c-both",
        &replace("sound:4/100", Some("both")),
        &[("piece.bin", &[0x33; 3000])],
    )?;
    write_manifest(
        &mods,
        "d-untagged",
        &replace("sound:4/100", None),
        &[("piece.bin", &[0x44; 10])],
    )?;
    write_manifest(
        &mods,
        "e-whole-voice-disc",
        &replace("179", None),
        &[("piece.bin", &[0x55; 10])],
    )?;
    write_manifest(
        &mods,
        "f-music",
        &replace("45", None),
        &[("piece.bin", &[0x66; 10_000])],
    )?;
    write_manifest(
        &mods,
        "g-text",
        "[[replace]]\ntarget = \"builtin/ui/settings-text\"\nfile = \"text.toml\"\n",
        &[(
            "text.toml",
            b"[menu]\ntitle = \"Mod title\"\nquit = \"Leave\"\n",
        )],
    )?;
    write_manifest(
        &mods,
        "h-text",
        "[[replace]]\ntarget = \"builtin/ui/settings-text\"\nfile = \"text.toml\"\n\n[[replace]]\ntarget = \"builtin/boot/enix-logo\"\nfile = \"logo.png\"\n",
        &[
            ("text.toml", b"[menu]\nquit = \"Exit\"\n"),
            ("logo.png", b"not checked here"),
        ],
    )?;
    let enabled: BTreeSet<String> = [
        "a-en",
        "b-ja",
        "c-both",
        "d-untagged",
        "e-whole-voice-disc",
        "f-music",
        "g-text",
        "h-text",
    ]
    .iter()
    .map(|key| (*key).to_owned())
    .collect();
    let log = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&log);
    let voices = session::VoiceDiscs {
        language_of: Arc::new(|source: &dyn AssetSource| {
            Some(if source.size(DiskIndex(999)).is_ok() {
                lycoris_mods::manifest::Language::English
            } else {
                lycoris_mods::manifest::Language::Japanese
            })
        }),
        log: Arc::new(move |line: &str| sink.lock().unwrap().push(line.to_owned())),
    };

    let loaded = session::load(&game, &mods, &enabled, &voices, 64 << 20);
    let report = &loaded.report;
    let problems = report.problems.join("\n");
    assert!(
        problems.contains("d-untagged") && problems.contains("needs language"),
        "{problems}"
    );
    assert!(
        problems.contains("e-whole-voice-disc") && problems.contains("disc 5"),
        "{problems}"
    );
    assert_eq!(report.problems.len(), 2, "{problems}");
    assert_eq!(
        loaded.settings_text.get("menu.title").map(String::as_str),
        Some("Mod title")
    );
    assert_eq!(
        loaded.settings_text.get("menu.quit").map(String::as_str),
        Some("Exit")
    );
    assert!(
        report
            .clashes
            .iter()
            .any(|line| line.contains("menu.quit") && line.contains("h-text")),
        "{:?}",
        report.clashes
    );
    assert_eq!(loaded.logo_png.as_deref(), Some(&b"not checked here"[..]));
    let layer = loaded.layer.ok_or_else(|| io::Error::other("no layer"))?;
    // The music is read from the mod's file, not held.
    assert!(layer.disc().owned_bytes() < 10_000);

    let _turn = LAYER_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let previous = source::install_layer(Some(Arc::clone(&layer) as Arc<dyn source::SourceLayer>));
    let result = (|| -> io::Result<()> {
        let english = source::open_source(&game, 64 << 20)?;
        assert_eq!(clip(english.as_ref(), 200)?, padded(0x11, 100));
        assert_eq!(clip(english.as_ref(), 400)?, vec![0xc0; 2048]);
        assert_eq!(clip(english.as_ref(), 100)?, padded(0x33, 3000));
        assert_eq!(english.size(DiskIndex(45))?, 10_000);
        assert_eq!(
            english.read_range(DiskIndex(45), 9_990, 10)?,
            vec![0x66; 10]
        );
        let japanese = source::open_source(&other, 64 << 20)?;
        assert_eq!(clip(japanese.as_ref(), 400)?, padded(0x22, 100));
        assert_eq!(clip(japanese.as_ref(), 200)?, vec![0xb0; 2048]);
        assert_eq!(clip(japanese.as_ref(), 100)?, padded(0x33, 3000));
        // Only sound clips reach the other disc.
        assert_eq!(japanese.size(DiskIndex(45))?, 4096);
        // Opened again: the same edits, built once.
        let again = source::open_source(&other, 64 << 20)?;
        assert_eq!(clip(again.as_ref(), 400)?, padded(0x22, 100));
        Ok(())
    })();
    source::install_layer(previous);
    result?;
    let lines = log.lock().unwrap().clone();
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.contains("Japanese voice disc"))
            .count(),
        1,
        "{lines:?}"
    );
    Ok(())
}

/// Disc 5 with a root Kods of 32 entries; entry 0 indexes the event file
/// (disc 186): member 0 is sector 0, and the table ends there.
fn event_disc5() -> Vec<u8> {
    let mut members: Vec<Vec<u8>> = (0..32u8).map(|entry| vec![entry; 8]).collect();
    let mut events = table(0x000b_0000, &[0, 1]);
    events[4..8].copy_from_slice(&(0x000b_0000u32 | 2).to_le_bytes());
    members[0] = events;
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
    out
}

/// An event (outer Kods, width 4, shift 2): slot 0 a sentinel, then one
/// member per script.
fn outer_event(scripts: &[&[u8]]) -> Vec<u8> {
    let mut values = vec![0xffff_ffffu32];
    let mut payload = Vec::new();
    for script in scripts {
        values.push((payload.len() / 4) as u32);
        payload.extend_from_slice(script);
        payload.resize(payload.len().next_multiple_of(4), 0);
    }
    let mut out = table(0x0002_0000, &values);
    out.extend(payload);
    out
}

#[test]
fn new_members_settings_and_release_through_a_game_load() -> io::Result<()> {
    let fixture = Fixture {
        root: std::env::temp_dir().join(format!("lycoris-mods-sources-{}", std::process::id())),
    };
    let game = fixture.root.join("game");
    let mods = fixture.root.join("mods");
    std::fs::create_dir_all(&game)?;
    std::fs::write(game.join("5"), event_disc5())?;
    let mut first_event = outer_event(&[b"EVENT0-1"]);
    first_event.resize(2048, 0);
    std::fs::write(game.join("186"), &first_event)?;
    let new_event = outer_event(&[b"ABCD"]);
    write_manifest(
        &mods,
        "a-adds",
        "features = [\"global-friend-exp\"]\n\n[global-friend-exp]\npercent = 30\n\n\
         [[replace]]\ntarget = \"186@2/1\"\nfile = \"one.bin\"\n\n\
         [[add]]\ntarget = \"186@2\"\nfile = \"event.bin\"\n\n\
         [[add]]\ntarget = \"186@2/2\"\nfile = \"script.bin\"\n",
        &[
            ("event.bin", &new_event),
            ("script.bin", b"SCRIPT2!"),
            ("one.bin", b"ONE!"),
        ],
    )?;
    write_manifest(
        &mods,
        "b-settings",
        "[global-friend-exp]\npercent = 70\n",
        &[],
    )?;
    write_manifest(
        &mods,
        "c-japan",
        "release = \"japan\"\n\n[[replace]]\ntarget = \"186@0\"\nfile = \"x.bin\"\n",
        &[("x.bin", b"japanese event")],
    )?;
    write_manifest(&mods, "d-needs-japan", "requires = [\"c-japan\"]\n", &[])?;
    let enabled: BTreeSet<String> = ["a-adds", "b-settings", "c-japan", "d-needs-japan"]
        .iter()
        .map(|id| (*id).to_owned())
        .collect();
    let loaded = session::load(
        &game,
        &mods,
        &enabled,
        &session::VoiceDiscs::unknown(),
        64 << 20,
    );
    let report = &loaded.report;
    let states: Vec<(&str, &ModState)> = report
        .mods
        .iter()
        .map(|entry| (entry.key.as_str(), &entry.state))
        .collect();
    assert_eq!(states[0], ("a-adds", &ModState::Applied { pieces: 3 }));
    assert_eq!(states[1], ("b-settings", &ModState::Applied { pieces: 0 }));
    // The folder game is neither release: the Japanese mod is not used, and
    // that is not a problem; the mod needing it is.
    assert_eq!(
        states[2],
        (
            "c-japan",
            &ModState::Skipped("for the Japanese release".to_owned())
        )
    );
    assert!(matches!(states[3].1, ModState::Skipped(_)), "{states:?}");
    assert!(
        report
            .problems
            .iter()
            .all(|line| !line.starts_with("c-japan")),
        "{:?}",
        report.problems
    );
    assert_eq!(report.problems.len(), 1, "{:?}", report.problems);
    // Settings: the later mod wins; the feature is on.
    assert_eq!(report.setting("global-friend-exp", "percent"), Some(70));
    assert!(report.features.contains("global-friend-exp"));
    assert!(
        report
            .summary()
            .iter()
            .any(|line| line.contains("[global-friend-exp] percent = 70"))
    );
    let layer = loaded.layer.ok_or_else(|| io::Error::other("no layer"))?;

    let _turn = LAYER_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let previous = source::install_layer(Some(Arc::clone(&layer) as Arc<dyn source::SourceLayer>));
    let result = (|| -> io::Result<()> {
        let modded = source::open_source(&game, 64 << 20)?;
        let base = source::open_base_source(&game, 64 << 20)?;
        let read = |source: &dyn AssetSource, target: &str| -> io::Result<Vec<u8>> {
            lycoris_formats::rebuild::read_target(source, &target.parse()?, 64 << 20)
        };
        assert_eq!(
            read(modded.as_ref(), "186@0")?,
            read(base.as_ref(), "186@0")?
        );
        assert!(read(modded.as_ref(), "186@1").is_err(), "member 1 is empty");
        // The replacement inside the new event applied after the event.
        assert_eq!(read(modded.as_ref(), "186@2/1")?, b"ONE!");
        assert_eq!(&read(modded.as_ref(), "186@2/2")?[..8], b"SCRIPT2!");
        assert!(read(base.as_ref(), "186@2").is_err());
        Ok(())
    })();
    source::install_layer(previous);
    result
}
