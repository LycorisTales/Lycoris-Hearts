//! Shipped USA actor-action RMF witness for WG04.
use super::*;
use std::path::PathBuf;

#[test]
fn original_usa_actor_action_proper_records_reach_provider() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH").map(PathBuf::from) else {
        return Ok(());
    };
    if !path.exists() {
        return Ok(());
    }
    let (mut assets, build, _) = SourceAssets::open(&path)?;
    assert_eq!(build, GameBuild::Usa);

    let raw = assets
        .character_action_message_bytes((136, 0), 1)?
        .ok_or_else(|| io::Error::other("actor 136 action 1 RMF missing"))?;
    assert!(raw.starts_with(b"RMF1"));
    let asset = assets
        .character_action_message_asset((136, 0), 1, 31)?
        .ok_or_else(|| io::Error::other("actor 136 action 1 packet 31 missing"))?;
    assert_eq!(asset.resource_bytes.as_deref(), Some(raw.as_ref()));
    assert_eq!(
        asset.packet.get(378..384),
        Some(&[0x0f, 0x26, 0x02, 0x01, 0x22, 0x00][..])
    );
    assert_eq!(
        asset.packet.get(540..546),
        Some(&[0x0f, 0x26, 0x01, 0x00, 0x22, 0x00][..])
    );
    let parsed = lycoris_engine::message::MessagePacket::parse(
        31,
        &asset.packet,
        lycoris_engine::message::PageStyle::default(),
        lycoris_engine::world::talk::MAX_PACKET_TOKENS,
    )?;
    assert_eq!(parsed.proper_tokens()?.len(), 2);
    Ok(())
}
