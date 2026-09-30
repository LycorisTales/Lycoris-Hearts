use super::*;
#[test]
fn actual_native_window_clock_assets() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_GAME_SOURCE") else {
        return Ok(());
    };
    let source = lycoris_formats::source::open_source(
        std::path::Path::new(&path),
        lycoris_formats::source::DEFAULT_READ_LIMIT,
    )?;
    let page = ClockWindowPage::load(source.as_ref())?;
    assert_eq!(
        (
            page.entry.duration,
            page.exit.duration,
            page.to_day.duration,
            page.to_night.duration
        ),
        (9, 9, 17, 17)
    );
    let mut setup = page.setup.clone();
    replay_paf_animation(&mut setup, &page.entry, 9.0);
    let entered = setup.evaluate(0.0, [0, 0]);
    assert_eq!(entered.primitives.len(), 6);
    assert_eq!(entered.primitives[0].position, Some([-309, -230]));
    let day = page.to_day.evaluate(16.0, [0, 0]);
    assert_eq!(day.primitives[4].colours.unwrap()[0] >> 24, 128);
    assert_eq!(day.primitives[5].colours.unwrap()[0] >> 24, 0);
    let hand = &entered.primitives[3];
    let (_, source) = page
        .images
        .iter()
        .find(|(word, _)| Some(*word) == hand.texture_page)
        .unwrap();
    let mut top = sprites::paf_item(hand, 0, None, 46, 0)?.unwrap();
    let mut bottom = top.clone();
    let mut images = Vec::new();
    rotate_hand(&mut top, &mut images, source, hand, 0.0)?;
    rotate_hand(&mut bottom, &mut images, source, hand, std::f32::consts::PI)?;
    assert_ne!(
        top.rect, bottom.rect,
        "hand rotates about authored origin, not rectangle center"
    );
    assert_eq!(images.len(), 2);
    assert!(
        images
            .iter()
            .all(|image| image.pixels.iter().any(|pixel| pixel[3] > 0))
    );
    replay_paf_animation(&mut setup, &page.exit, 9.0);
    assert_eq!(
        setup.evaluate(0.0, [0, 0]).primitives[0].position,
        Some([-309, -350])
    );
    Ok(())
}
