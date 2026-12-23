use super::*;
use crate::live_message::{MAX_PAGE_BYTES, MAX_PAGE_TEXELS};
use lycoris_engine::combat::window_frame::BattleWindowTexture;

fn frame_with(page: &Arc<paf::TexturePageImage>) -> BattleWindowFrame {
    BattleWindowFrame {
        huds: Vec::new(),
        fence: None,
        primitives: Vec::new(),
        menus: Vec::new(),
        results: Vec::new(),
        textures: vec![BattleWindowTexture {
            slot: 0,
            identity: 0xffff_0000,
            image: page.clone(),
        }],
        kh2_menu: None,
        fence_right: false,
    }
}

fn decode(
    page: &paf::TexturePageImage,
    binding: paf::PageBinding,
    key: TextureKey,
) -> io::Result<OverlayImage> {
    let rgba = page.rgba(&binding, MAX_PAGE_BYTES, MAX_PAGE_TEXELS, MAX_PAGE_BYTES)?;
    OverlayImage::new(key, &rgba)
}

/// The next picture's battle-window pass, with nothing of its own to draw.
fn next_picture(frame: &BattleWindowFrame) -> io::Result<Vec<OverlayImage>> {
    let mut images = Vec::new();
    draw(&mut Vec::new(), &mut images, frame, DisplayMode::FourThree)?;
    Ok(images)
}

fn system_page() -> io::Result<Arc<paf::TexturePageImage>> {
    Ok(Arc::new(paf::read_system_page(
        lycoris_core::GameBuild::Usa,
        MAX_PAGE_BYTES,
    )?))
}

#[test]
fn hud_pages_decode_once_per_page_and_binding() -> io::Result<()> {
    release_decoded_pages();
    let page = system_page()?;
    let frame = frame_with(&page);
    let low = paf::TexturePage::from_word(0x0033_2400).binding(paf::PSMT8H);
    let high = paf::TexturePage::from_word(0x0001_2CFF).binding(paf::PSMT8H);

    let mut first = next_picture(&frame)?;
    let low_ref = super::page(&mut first, &frame, 0, low)?;
    let high_ref = super::page(&mut first, &frame, 0, high)?;
    assert_ne!(low_ref.key, high_ref.key);

    let mut second = next_picture(&frame)?;
    assert_eq!(super::page(&mut second, &frame, 0, low)?, low_ref);
    assert_eq!(super::page(&mut second, &frame, 0, high)?, high_ref);
    assert_eq!(second, first);
    assert_eq!(second[0], decode(&page, low, low_ref.key)?);
    assert_eq!(second[1], decode(&page, high, high_ref.key)?);
    for (now, before) in second.iter().zip(&first) {
        assert!(
            Arc::ptr_eq(&now.pixels, &before.pixels),
            "the second picture decodes nothing"
        );
    }
    release_decoded_pages();
    Ok(())
}

#[test]
fn a_replaced_page_under_the_same_key_is_decoded_again() -> io::Result<()> {
    release_decoded_pages();
    let page = system_page()?;
    // Same slot and identity, so the same texture key, but every CLUT entry differs.
    let mut bytes = page.bytes().to_vec();
    let storage = page.image(MAX_PAGE_BYTES)?.palette_storage;
    let start = storage.as_ptr().addr() - page.bytes().as_ptr().addr();
    for byte in &mut bytes[start..start + storage.len()] {
        *byte ^= 0xff;
    }
    let replaced = Arc::new(paf::TexturePageImage::new(
        bytes,
        page.offset(),
        MAX_PAGE_BYTES,
    )?);
    let binding = paf::TexturePage::from_word(0x0033_2400).binding(paf::PSMT8H);

    let old = frame_with(&page);
    let mut first = next_picture(&old)?;
    let before = super::page(&mut first, &old, 0, binding)?;

    let new = frame_with(&replaced);
    let mut second = next_picture(&new)?;
    let after = super::page(&mut second, &new, 0, binding)?;
    assert_eq!(
        after, before,
        "the texture key alone cannot tell the pages apart"
    );
    assert_eq!(second[0], decode(&replaced, binding, after.key)?);
    assert_ne!(second[0].pixels, first[0].pixels);
    DECODED_PAGES.with_borrow(|pages| {
        assert_eq!(pages.len(), 1, "the page that left the frame is dropped");
        assert!(Arc::ptr_eq(&pages[0].page, &replaced));
    });
    release_decoded_pages();
    assert!(DECODED_PAGES.with_borrow(Vec::is_empty));
    Ok(())
}
