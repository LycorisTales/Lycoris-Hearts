//! Disk-file category tests: the loader formulas, the structural proofs a
//! package's own bytes carry, and the conflicts a disagreement produces.
use lycoris_core::{DiskIndex, GameBuild};
use lycoris_formats::catalog::{
    self, Category, PackageFacts, Strength, StructuralProof, chara_attr_data, classify, confirm,
    equipment_model_ids, particle_emitters,
};
use std::io;

const BUILDS: [GameBuild; 4] = [
    GameBuild::Usa,
    GameBuild::Japan,
    GameBuild::Debug,
    GameBuild::Unknown,
];

fn category_of(disk: u32, build: GameBuild) -> Category {
    classify(DiskIndex(disk), build).category
}

#[test]
fn map_files_invert_get_map_file_number() -> io::Result<()> {
    for build in BUILDS {
        let first = classify(DiskIndex(206), build);
        assert_eq!(first.category, Category::Map);
        assert_eq!(first.id_in_category, Some(0));
        assert_eq!(classify(DiskIndex(207), build).id_in_category, Some(1));
        let last = classify(DiskIndex(1205), build);
        assert_eq!(last.category, Category::Map);
        assert_eq!(last.id_in_category, Some(999));
        // 1206 is the next file number and is not a map: it is a group base.
        assert_eq!(category_of(1206, build), Category::Other);
        assert_eq!(category_of(205, build), Category::Other);
    }
    Ok(())
}

#[test]
fn every_entity_group_inverts_get_character_file_index() -> io::Result<()> {
    // (first disk, last disk, category, first id-in-category, last)
    let expected = [
        (1207u32, 1510u32, Category::Character, 1u32, 304u32),
        (1512, 1687, Category::Character, 1, 176),
        (1689, 1938, Category::Object, 1, 250),
        (1940, 2125, Category::Weapon, 1, 186),
        (2127, 2425, Category::Effect, 1, 299),
    ];
    for build in BUILDS {
        let bands = catalog::bands(build);
        assert_eq!(bands.len(), expected.len());
        for (group, (first, last, category, low, high)) in expected.into_iter().enumerate() {
            let band = bands.get(group).ok_or_else(|| io::Error::other("group"))?;
            assert_eq!(band.first_disk(), first);
            assert_eq!(band.last_disk(), last);
            assert_eq!(band.category, category);
            let start = classify(DiskIndex(first), build);
            assert_eq!(start.category, category);
            assert_eq!(start.id_in_category, Some(low));
            let end = classify(DiskIndex(last), build);
            assert_eq!(end.category, category);
            assert_eq!(end.id_in_category, Some(high));
            // The entity id the loader would have started from.
            assert_eq!(band.entity_of(first), Some(band.first_id));
            assert_eq!(band.entity_of(last), Some(band.last_id));
            assert_eq!(band.entity_of(first - 1), None);
            assert_eq!(band.entity_of(last + 1), None);
        }
    }
    Ok(())
}

#[test]
fn group_bases_and_unaddressed_numbers_are_other_and_never_guessed() -> io::Result<()> {
    for build in BUILDS {
        // The five bases are formula constants, absent from both discs.
        for base in [1206u32, 1511, 1688, 1939, 2126] {
            let found = classify(DiskIndex(base), build);
            assert_eq!(found.category, Category::Other);
            assert_eq!(found.id_in_category, None);
            assert!(found.evidence.contains("group base"));
        }
        // The datacenter index, the parameter files and the packing files are
        // addressed by their own formulas but are not model packages.
        assert_eq!(category_of(5, build), Category::Other);
        assert!(classify(DiskIndex(5), build).evidence.contains("index"));
        assert_eq!(classify(DiskIndex(18), build).id_in_category, Some(0));
        assert_eq!(classify(DiskIndex(23), build).id_in_category, Some(5));
        assert_eq!(classify(DiskIndex(25), build).id_in_category, Some(7));
        assert_eq!(classify(DiskIndex(26), build).id_in_category, None);
        assert_eq!(classify(DiskIndex(2426), build).id_in_category, Some(1));
        assert!(
            classify(DiskIndex(2426), build)
                .evidence
                .contains("packing number")
        );
        // Nothing in the gap between the last group and the packing band is
        // claimed for a category.
        let unknown = classify(DiskIndex(0), build);
        assert_eq!(unknown.category, Category::Other);
        assert!(unknown.evidence.contains("No loader formula"));
    }
    Ok(())
}

#[test]
fn all_shipped_builds_share_one_group_layout() -> io::Result<()> {
    for build in BUILDS {
        assert_eq!(catalog::bands(build), catalog::bands(GameBuild::Usa));
    }
    Ok(())
}

fn chara_attr_block(flags: u8, eye: u8, expressions: u16) -> Vec<u8> {
    let mut block = vec![0u8; 0x9c];
    block[..4].copy_from_slice(&catalog::CHARA_ATTR_MAGIC);
    block[catalog::CHARA_ATTR_FLAGS] = flags;
    block[catalog::CHARA_ATTR_EYE_FLAGS] = eye;
    let offset = 0x9cu32;
    block[catalog::CHRFM_OFFSET_FIELD..catalog::CHRFM_OFFSET_FIELD + 4]
        .copy_from_slice(&offset.to_le_bytes());
    block.extend_from_slice(&120u16.to_le_bytes());
    block.extend_from_slice(&121u16.to_le_bytes());
    block.extend_from_slice(&expressions.to_le_bytes());
    block
}

#[test]
fn chara_attr_data_reports_only_the_face_data_the_engine_gates_on() -> io::Result<()> {
    let faced = chara_attr_data(&chara_attr_block(0xb0, 0x47, 26))
        .ok_or_else(|| io::Error::other("expected a CharaAttrData header"))?;
    assert!(faced.face_morph);
    assert!(faced.attach_flag);
    assert!(faced.eye_control);
    assert!(faced.is_face());
    let table = faced
        .chrfm
        .ok_or_else(|| io::Error::other("expected a CHRFM table"))?;
    assert_eq!(table.offset, 0x9c);
    assert_eq!(table.blink_interval_base, 120);
    assert_eq!(table.blink_interval_range, 121);
    assert_eq!(table.expressions, 26);

    // Every entity package carries the block; without the flags it proves
    // nothing, which is why presence alone is never the character test.
    let plain = chara_attr_data(&chara_attr_block(0x00, 0x00, 0))
        .ok_or_else(|| io::Error::other("expected a CharaAttrData header"))?;
    assert!(!plain.face_morph);
    assert!(plain.chrfm.is_none());
    assert!(!plain.is_face());

    // Eye control alone still builds a face.
    let eyes = chara_attr_data(&chara_attr_block(0x00, 0x01, 0))
        .ok_or_else(|| io::Error::other("expected a CharaAttrData header"))?;
    assert!(eyes.is_face());

    // The flag set but the offset outside the block: reported as no table
    // rather than read out of range.
    let mut broken = chara_attr_block(0x80, 0x00, 0);
    broken[catalog::CHRFM_OFFSET_FIELD..catalog::CHRFM_OFFSET_FIELD + 4]
        .copy_from_slice(&0xffff_0000u32.to_le_bytes());
    let broken = chara_attr_data(&broken)
        .ok_or_else(|| io::Error::other("expected a CharaAttrData header"))?;
    assert!(broken.face_morph);
    assert!(broken.chrfm.is_none());

    // Not a CharaAttrData block at all.
    assert!(chara_attr_data(b"FPS\0").is_none());
    assert!(chara_attr_data(&[]).is_none());
    Ok(())
}

/// A 16-byte-header segment chain out of the given tags.
fn package(tags: &[&[u8; 4]]) -> Vec<u8> {
    let mut data = Vec::new();
    for (index, tag) in tags.iter().enumerate() {
        data.extend_from_slice(tag.as_slice());
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(&0u32.to_le_bytes());
        let next = if index + 1 == tags.len() { 0u32 } else { 16 };
        data.extend_from_slice(&next.to_le_bytes());
    }
    data
}

#[test]
fn particle_emitters_are_counted_from_the_segment_chain() -> io::Result<()> {
    assert_eq!(particle_emitters(&package(&[b"FPS\0", b"FSS\0"]), 64)?, 0);
    assert_eq!(
        particle_emitters(&package(&[b"FPS\0", b"LCTP", b"LCTP", b"FSS\0"]), 64)?,
        2
    );
    // A chain that does not walk is a refusal, never a silent zero.
    assert!(particle_emitters(&[0x01, 0x02], 64).is_err());
    Ok(())
}

/// One 28-byte item record with the two element model numbers set.
fn item_record(first: u16, second: u16) -> Vec<u8> {
    let mut record = vec![0u8; 28];
    record[0..2].copy_from_slice(&first.to_le_bytes());
    record[2..4].copy_from_slice(&second.to_le_bytes());
    record
}

#[test]
fn equipment_model_ids_apply_the_engine_range_gate() -> io::Result<()> {
    let mut table = item_record(0, 0);
    // Inside the gate: both element slots are collected.
    table.extend_from_slice(&item_record(3001, 3186));

    table.extend_from_slice(&item_record(3000, 3187));
    table.extend_from_slice(&item_record(1, 4014));
    let parsed = lycoris_formats::item_parameters::ItemParameters::parse(&table, 16)?;
    let ids = equipment_model_ids(&parsed, 64);
    assert_eq!(ids.into_iter().collect::<Vec<_>>(), vec![3001, 3186]);
    // Every collected id is inside the weapon group, by construction.
    assert_eq!(
        category_of(
            catalog::bands(GameBuild::Usa)[3].base + 3001 - 3000,
            GameBuild::Usa
        ),
        Category::Weapon
    );
    Ok(())
}

#[test]
fn structure_confirms_a_band_and_reports_a_disagreement_as_a_conflict() -> io::Result<()> {
    let character = classify(DiskIndex(1207), GameBuild::Usa);
    let faced = PackageFacts {
        chara_attr_data: chara_attr_data(&chara_attr_block(0xb0, 0x47, 26)),
        particle_emitters: 0,
        named_by_item_table: false,
    };
    let agreed = confirm(&character, &faced);
    assert_eq!(agreed.len(), 1);
    assert_eq!(agreed[0].proof, StructuralProof::FaceData);
    assert_eq!(agreed[0].proves, Category::Character);
    assert_eq!(agreed[0].strength, Strength::Exclusive);
    assert!(agreed[0].agrees);
    assert!(!agreed[0].is_conflict());

    // The same face data on a file the Object group addresses: a conflict, and
    // the classification is unchanged.
    let object = classify(DiskIndex(1691), GameBuild::Usa);
    assert_eq!(object.category, Category::Object);
    let conflicting = confirm(&object, &faced);
    assert_eq!(conflicting.len(), 1);
    assert!(!conflicting[0].agrees);
    assert!(conflicting[0].is_conflict());
    assert_eq!(conflicting[0].proves, Category::Character);
    assert_eq!(
        classify(DiskIndex(1691), GameBuild::Usa).category,
        object.category
    );

    // A weapon that carries an emitter is corroborated as a weapon and never
    // re-filed: an emitter is not exclusive.
    let weapon = classify(DiskIndex(1985), GameBuild::Usa);
    assert_eq!(weapon.category, Category::Weapon);
    let mixed = confirm(
        &weapon,
        &PackageFacts {
            chara_attr_data: chara_attr_data(&chara_attr_block(0, 0, 0)),
            particle_emitters: 3,
            named_by_item_table: true,
        },
    );
    assert_eq!(mixed.len(), 2);
    assert!(
        mixed
            .iter()
            .any(|found| found.proof == StructuralProof::EquipmentModel && found.agrees)
    );
    let emitter = mixed
        .iter()
        .find(|found| found.proof == StructuralProof::ParticleEmitter)
        .ok_or_else(|| io::Error::other("expected the emitter finding"))?;
    assert!(!emitter.agrees);
    assert_eq!(emitter.strength, Strength::Corroborating);
    assert!(!emitter.is_conflict());

    // No structure, no finding: an unconfirmed row is not a conflict.
    assert!(confirm(&weapon, &PackageFacts::default()).is_empty());
    Ok(())
}

/// Real-asset coverage. Skips with a printed reason when `LYCORIS_GAME_PATH`
/// is unset; no game bytes are copied into the repository.
#[test]
fn shipped_files_classify_as_the_engine_addresses_them() -> io::Result<()> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs::Vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let path = std::path::PathBuf::from(path);
    if !path.exists() {
        println!(
            "skipped: LYCORIS_GAME_PATH {} does not exist",
            path.display()
        );
        return Ok(());
    }
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let build = lycoris_formats::build::identify(source.as_ref())?.build;

    // Jack is the first file of the first group: Character 1.
    let jack = classify(DiskIndex(1207), build);
    assert_eq!(jack.category, Category::Character);
    assert_eq!(jack.id_in_category, Some(1));
    let mut reader = Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    let address = "1207#0.1/0~0".parse().map_err(|error: io::Error| error)?;
    let attributes = chara_attr_data(&reader.read(&address)?)
        .ok_or_else(|| io::Error::other("Jack carries no CharaAttrData block"))?;
    assert!(attributes.is_face());
    assert!(
        confirm(
            &jack,
            &PackageFacts {
                chara_attr_data: Some(attributes),
                ..PackageFacts::default()
            }
        )
        .iter()
        .any(|found| found.agrees && found.proof == StructuralProof::FaceData)
    );

    // The title-card effect files the render baseline names.
    for disk in 2279..=2293u32 {
        let found = classify(DiskIndex(disk), build);
        assert_eq!(found.category, Category::Effect, "disk {disk}");
        assert_eq!(found.id_in_category, Some(disk - 2126));
    }

    // A known weapon file, and the shipped item table naming its entity.
    let weapon = classify(DiskIndex(1985), build);
    assert_eq!(weapon.category, Category::Weapon);
    assert_eq!(weapon.id_in_category, Some(46));
    let item_disk = DiskIndex(catalog::PARAMETER_BASE + 5);
    let raw = source.read_range(item_disk, 0, source.size(item_disk)?)?;
    let header = lycoris_formats::slz::Header::parse(&raw)?;
    let payload = raw
        .get(16..16 + header.compressed_size as usize)
        .ok_or_else(|| io::Error::other("item table payload truncated"))?;
    let bytes = lycoris_formats::slz::decode_payload(
        payload,
        header.mode,
        header.raw_size as usize,
        DEFAULT_READ_LIMIT as usize,
    )?;
    let table = lycoris_formats::item_parameters::ItemParameters::parse(&bytes, bytes.len() / 28)?;
    let ids = equipment_model_ids(&table, 65536);
    assert!(!ids.is_empty());
    // 1985 is entity 3046, and every id the gate accepts is inside the group.
    assert!(ids.contains(&3046), "the item table names entity 3046");
    for id in &ids {
        assert_eq!(
            classify(DiskIndex(catalog::bands(build)[3].base + id - 3000), build).category,
            Category::Weapon
        );
    }
    source.validate_revision(&source.revision()?)?;
    Ok(())
}
