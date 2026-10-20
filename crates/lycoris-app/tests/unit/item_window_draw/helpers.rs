/// Lay a card using the standard 4:3 source layout in reference tests.
pub fn lay_camp_card(
    page: &CampCardPage,
    font: &Font,
    card: &lycoris_engine::message::camp_windows::CampCardState,
) -> io::Result<CampCardLayout> {
    lay_camp_card_for_display(page, font, card, false, &Default::default())
}
