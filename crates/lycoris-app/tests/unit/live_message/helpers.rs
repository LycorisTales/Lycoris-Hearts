pub fn compose_presented(
    assets: &OverlayAssets,
    snapshot: &lycoris_engine::message::MessageSnapshot,
    page: Option<&LaidPage>,
    name_character: Option<u32>,
    fade: &[Option<[u32; 4]>; 3],
    mode: lycoris_render::view::DisplayMode,
) -> io::Result<PresentedOverlay> {
    compose_presented_with_name_asset(
        assets,
        snapshot,
        page,
        PublishedNameAsset {
            character: name_character,
            ..PublishedNameAsset::default()
        },
        fade,
        mode,
        true,
    )
}
