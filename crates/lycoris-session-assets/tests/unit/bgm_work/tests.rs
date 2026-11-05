use super::*;
use lycoris_core::digest::Digest;

fn hex(value: [u8; 32]) -> String {
    value.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
fn embedded_catalog_and_room_table_match_the_retail_boot_spans() {
    assert_eq!(
        Digest::digest_hex(CATALOG),
        "5723cf20ce44a491000000000000000000000000000000000000000000000000"
    );
    assert_eq!(CATALOG_ENTRIES, 134);
    assert_eq!(crate::embedded::BGM_ROOM_TABLE.len(), 128);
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
