use super::*;
#[test]
fn controller_class_table_covers_every_engine_branch() {
    assert_eq!(CONTROLLER_CLASS.len(), 0x151);
    assert_eq!(
        ControllerClass::for_type(0),
        Some(ControllerClass::VectorHermite)
    );
    assert_eq!(
        ControllerClass::for_type(84),
        Some(ControllerClass::NoController)
    );
    assert_eq!(
        ControllerClass::for_type(309),
        Some(ControllerClass::CompRot)
    );
    assert_eq!(
        ControllerClass::for_type(336),
        Some(ControllerClass::LowCompRot)
    );
    assert_eq!(ControllerClass::for_type(0x151), None);
    assert_eq!(ControllerClass::for_type(-1), None);
    for letter in *CONTROLLER_CLASS {
        let class = ControllerClass::from_letter(letter);
        assert!(class.is_some(), "unmapped class letter {letter}");
        assert_eq!(class.map(ControllerClass::letter), Some(letter));
    }
}
#[test]
fn out_of_range_keeps_only_the_low_nibble() {
    assert_eq!(OutOfRange::from_byte(0x50), OutOfRange::Clamp);
    assert_eq!(OutOfRange::from_byte(0x13), OutOfRange::PingPong);
    assert_eq!(OutOfRange::from_byte(0xf4), OutOfRange::HoldLastSegment);
    assert_eq!(OutOfRange::from_byte(0x05), OutOfRange::Wrap(5));
    assert_eq!(OutOfRange::from_byte(0x05).nibble(), 5);
}
#[test]
fn parameter_block_follows_the_engine_dispatch() {
    for id in [30, 32, 33, 36, 62, 64, 76, 78] {
        assert_eq!(parameter_bytes(2, 0, id), 16, "{id}");
    }
    for id in [29, 37, 61, 65, 67, 68, 75, 79] {
        assert_eq!(parameter_bytes(2, 0, id), 0, "{id}");
    }
    assert_eq!(parameter_bytes(0, 0xf0, 3), 16);
    assert_eq!(parameter_bytes(1, 0xf3, 26), 16);
    assert_eq!(parameter_bytes(0, 0xef, 3), 0);
    assert_eq!(parameter_bytes(2, 0xf0, 3), 0);
}
