use super::*;

#[test]
fn art_paths_name_their_pictures() {
    let record = |character: u16| (character == 46).then_some([7u8; 0x84]);
    assert_eq!(
        ArtRequest::parse("names.json", record),
        Some(ArtRequest::Names)
    );
    assert_eq!(
        ArtRequest::parse("font.png", record),
        Some(ArtRequest::GlyphAtlas)
    );
    assert_eq!(
        ArtRequest::parse("font.json", record),
        Some(ArtRequest::GlyphMetrics)
    );
    assert_eq!(
        ArtRequest::parse("index.json", record),
        Some(ArtRequest::Index)
    );
    assert_eq!(
        ArtRequest::parse("paf/5/18/hide-2,3/join/common/opaque.png", record),
        Some(ArtRequest::Paf(crate::data_feed_paf::PafRequest {
            archive: 5,
            member: 18,
            hide: vec![2, 3],
            join: true,
            common: true,
            opaque: true,
            ..Default::default()
        }))
    );
    assert_eq!(
        ArtRequest::parse("paf/5/746/at-750-12/area--16,-16,16,16.png", record),
        Some(ArtRequest::Paf(crate::data_feed_paf::PafRequest {
            archive: 5,
            member: 746,
            at: Some((750, 12)),
            area: Some([-16, -16, 16, 16]),
            ..Default::default()
        }))
    );
    assert_eq!(
        ArtRequest::parse("window/13/9/plates-2.png", record),
        Some(ArtRequest::Window(13, 9, Some(2)))
    );
    assert_eq!(
        ArtRequest::parse("map/412.png", record),
        Some(ArtRequest::MapName(412))
    );
    assert_eq!(
        ArtRequest::parse("portrait/46.png", record),
        Some(ArtRequest::Portrait(46, Box::new([7u8; 0x84])))
    );
    for refused in [
        "portrait/47.png",
        "portrait/x.png",
        "face/46.png",
        "map/412",
        "quill.png",
        "back.png",
        "paf/7/1.png",
        "paf/5/18/sideways.png",
        "paf/5/18/area-4,4,2,8.png",
        "window/13/9/frame-2.png",
    ] {
        assert_eq!(ArtRequest::parse(refused, record), None, "{refused}");
    }
}
