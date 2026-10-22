use super::*;
use lycoris_core::sha256::Sha256;

fn hex(value: [u8; 32]) -> String {
    value.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
fn embedded_catalog_and_room_table_match_the_retail_boot_spans() {
    assert_eq!(
        Sha256::digest_hex(CATALOG),
        "165dbc25dfb94348516dd58eda41513c293f71ad09b19b9a55ff708259e256fe"
    );
    assert_eq!(CATALOG_ENTRIES, 134);
    assert_eq!(crate::embedded::BGM_ROOM_TABLE.len(), 128);
}

#[test]
fn constant_binding_and_init_identities_fold_the_former_boot_hashes() {
    // SHA-256(binding 0x124c08 ‖ setter 0x1312b0) and SHA-256(Init 0x131308),
    // exactly as the former boot-read qualification derived them.
    assert_eq!(
        hex(BGM_BINDING_SHA256),
        "b27c66609371cbec81ab8ac36f9f00985b892a1504128358715c8970570cb020"
    );
    assert_eq!(
        hex(BGM_NATIVE_INIT_SHA256),
        "9f2b882e81fc689d730bc91f02a766a10aa1b2fd6173b7267759f585695f52e8"
    );
}

#[test]
fn both_retail_releases_own_a_bgm_factory() {
    for build in [GameBuild::Usa, GameBuild::Japan] {
        let mut factory = BgmSourceFactory::for_game(build).expect("retail BGM factory");
        assert_eq!(factory.build, build);
        factory.qualify().unwrap();
    }
    assert!(BgmSourceFactory::for_game(GameBuild::Debug).is_none());
    assert!(BgmSourceFactory::for_game(GameBuild::Unknown).is_none());
}
