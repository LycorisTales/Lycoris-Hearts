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
        ArtRequest::parse("back.png", record),
        Some(ArtRequest::Back)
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
    ] {
        assert_eq!(ArtRequest::parse(refused, record), None, "{refused}");
    }
}
