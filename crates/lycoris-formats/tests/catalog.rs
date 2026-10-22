//! Disk-file category tests: the structural proofs a package's own bytes
//! carry, and the conflicts a disagreement produces.
use lycoris_core::{DiskIndex, GameBuild};
use lycoris_formats::catalog::{
    self, Category, PackageFacts, Strength, StructuralProof, chara_attr_data, classify, confirm,
};
use std::io;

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
