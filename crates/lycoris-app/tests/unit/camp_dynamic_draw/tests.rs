use super::*;

#[test]
fn reflect_number_colour_keeps_template_alpha_like_322330() {
    assert_eq!(reflect_number_colour(0x4080_8080, 0x8005_0F69), 0x4005_0F69);
    assert_eq!(reflect_number_colour(0x4080_8080, 0x8000_0000), 0x4000_0000);
    assert_eq!(reflect_number_colour(0x4080_8080, 0), 0x4080_8080);
    assert_eq!(reflect_number_colour(0x4080_8080, u32::MAX), 0x4080_8080);
}
