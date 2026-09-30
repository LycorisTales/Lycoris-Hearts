use lycoris_engine::{
    message::item_window::{CAPTION_MESSAGE_DATA, CAPTION_PACKET},
    world::EventAssets,
};
use lycoris_session_assets::SourceAssets;
use std::{io, path::PathBuf};

#[test]
fn fixed_message_metadata_is_prepared_then_packet_uses_same_file() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH").map(PathBuf::from) else {
        return Ok(());
    };
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    assert!(assets.fixed_message_source_owned());
    assert_eq!(
        assets
            .fixed_message_span(CAPTION_MESSAGE_DATA)
            .unwrap_err()
            .kind(),
        io::ErrorKind::Unsupported,
        "Run-time lookup must not read the disc-5 index"
    );
    assets.prepare_script_resource_metadata()?;
    let span = assets
        .fixed_message_span(CAPTION_MESSAGE_DATA)?
        .ok_or_else(|| io::Error::other("caption message span missing"))?;
    assert_eq!(span.disk, 204);
    assert!(span.length > 0);
    let bytes = assets
        .prepare_fixed_message_data(CAPTION_MESSAGE_DATA)?
        .ok_or_else(|| io::Error::other("caption message data missing"))?;
    assert!(bytes.starts_with(b"RMF1"));
    let asset = assets
        .fixed_message_asset_from_bytes(&bytes, CAPTION_PACKET)?
        .ok_or_else(|| io::Error::other("caption packet missing"))?;
    assert!(!asset.packet.is_empty());
    assert_eq!(asset.resource_bytes.as_deref(), Some(bytes.as_ref()));
    Ok(())
}
