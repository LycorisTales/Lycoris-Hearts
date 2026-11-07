use super::*;

fn packet(widescreen: bool) -> FramePacket {
    let mut packet = FramePacket::default();
    packet.camera.widescreen = widescreen;
    packet
}

#[test]
fn four_three_packet_is_laid_out_four_three_under_a_wide_setting() -> Result<(), String> {
    let presenter = Presenter {
        display: DisplayMode::SixteenNine,
        ..Default::default()
    };
    let flat = packet(false);
    assert_eq!(presenter.display, DisplayMode::SixteenNine);
    assert_eq!(packet_display(&flat), DisplayMode::FourThree);
    // A 16:9 work target pillarboxes the 4:3 picture.
    assert_eq!(packet_viewport(&flat, [1280, 720])?, [160, 0, 960, 720]);
    let wide = packet(true);
    assert_eq!(packet_display(&wide), DisplayMode::SixteenNine);
    assert_eq!(packet_viewport(&wide, [1280, 720])?, [0, 0, 1280, 720]);
    Ok(())
}

#[test]
fn the_shown_picture_keeps_its_packets_aspect_and_host_ui_falls_back_to_the_setting() {
    let mut presenter = Presenter {
        display: DisplayMode::SixteenNine,
        ..Default::default()
    };
    // The title before its first packet: only the setting exists.
    assert_eq!(presenter.picture_display(), DisplayMode::SixteenNine);

    // A committed 4:3 picture stays 4:3 when the setting moves either way.
    presenter.uploaded_display = Some(packet_display(&packet(false)));
    assert_eq!(presenter.picture_display(), DisplayMode::FourThree);
    presenter.display = DisplayMode::FourThree;
    presenter.uploaded_display = Some(packet_display(&packet(true)));
    assert_eq!(presenter.picture_display(), DisplayMode::SixteenNine);

    // No picture is shown after a retirement or a new runtime's reset.
    presenter.retire(None);
    assert_eq!(presenter.picture_display(), DisplayMode::FourThree);
    presenter.uploaded_display = Some(DisplayMode::SixteenNine);
    presenter.reset_measurements();
    assert_eq!(presenter.picture_display(), DisplayMode::FourThree);
}
