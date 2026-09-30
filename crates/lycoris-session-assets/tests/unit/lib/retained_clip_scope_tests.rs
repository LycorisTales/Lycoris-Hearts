use super::*;
#[test]
#[ignore = "requires original USA source"]
fn retained_scope_restores_after_consumer_error() -> io::Result<()> {
    let path = std::path::PathBuf::from(
        std::env::var_os("LYCORIS_GAME_PATH")
            .ok_or_else(|| io::Error::other("LYCORIS_GAME_PATH required"))?,
    );
    let (mut assets, _, _) = SourceAssets::open(&path)?;
    let address = ClipAddress {
        disk: DiskIndex(1207),
        set: 1025,
        index: 1,
        slot: 0,
    };
    let source = assets
        .animation_set_source(address.disk, address.set)?
        .unwrap();
    let original = assets.clip_facts_at(address, 0.0, false)?.unwrap();
    let error = assets
        .with_retained_clip(address, source.clone(), |provider| {
            assert!(provider.active_retained_clip.is_some());
            assert!(provider.clip(address)?.is_some());
            Err::<(), _>(io::Error::other("injected consumer failure"))
        })
        .unwrap_err();
    assert_eq!(error.to_string(), "injected consumer failure");
    assert!(assets.active_retained_clip.is_none());
    assert_eq!(assets.retained_clips.len(), 1);
    assert_eq!(
        assets.clip_facts_at(address, 0.0, false)?.unwrap(),
        original
    );
    assert_eq!(
        assets
            .retained_clip_facts(address, source, 0.0, false)?
            .unwrap(),
        original
    );
    assert!(assets.active_retained_clip.is_none());
    Ok(())
}
