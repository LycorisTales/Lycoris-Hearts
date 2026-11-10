use super::*;

#[test]
fn usa_manager_append_order_interleaves_retained_mosaics_with_later_bucket8_objects() {
    use crate::wave_filter_pass::{Command, Order, registered_order};
    let mut frame = MyopiaFrame::single(0.5);
    frame.registration = 5;
    frame.extra_count = 1;
    frame.extra_intensities[0] = 1.0;
    frame.extra_registrations[0] = 9;
    let objects = [(0, 1, 0), (8, 3, 2), (8, 3, 2), (8, 7, 0), (9, 2, 0)];
    let filters = [(4, 5), (8, 1)];
    assert_eq!(
        registered_order(
            &objects,
            &filters,
            &frame.registrations().collect::<Vec<_>>()
        ),
        Order {
            capture_at: 1,
            after: vec![
                Command::Scene(1..3),
                Command::Filter(0),
                Command::Myopia(0),
                Command::Scene(3..4),
                Command::Filter(1),
                Command::Myopia(1),
                Command::Scene(4..5)
            ]
        }
    );
}

#[test]
fn fit_canvas_mask_keeps_block_bits_and_stops_the_512_texel_wrap() {
    assert_eq!(canvas_mask(MYOPIA_MASK), 0xfff8);
    assert_eq!(canvas_mask(0x1fd), 0xfffd);
    assert_eq!(canvas_mask(0x3f0), 0xfff0);
}
