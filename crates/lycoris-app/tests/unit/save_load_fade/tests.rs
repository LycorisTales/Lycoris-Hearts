use super::*;
#[test]
fn the_screen_fades_in_from_black_over_twelve_frames() -> io::Result<()> {
    let mut fade = OpenFade::new()?;
    assert_eq!(fade.corners(), Some([0x8000_0000; 4]), "first frame black");
    fade.advance(0.0)?;
    assert_eq!(fade.corners(), Some([0x8000_0000; 4]));
    fade.advance(1.0)?;
    assert_eq!(fade.corners(), Some([0x7500_0000; 4]));
    fade.advance(10.0)?;
    assert!(!fade.finished());
    fade.advance(1.0)?;
    assert!(fade.finished(), "clear on the twelfth frame");
    assert_eq!(fade.corners(), None);
    Ok(())
}
#[test]
fn native_held_endpoint_must_be_drawn_and_painted_before_transition() -> io::Result<()> {
    let mut fade = CloseFade::new()?;
    assert_eq!(fade.corners, Some([0x0a000000; 4]));
    fade.advance(10.0)?;
    assert_eq!(fade.corners, Some([0x75000000; 4]));
    assert!(!fade.awaiting_paint());
    fade.rendered();
    fade.painted();
    assert!(!fade.ready());
    fade.advance(1.0)?;
    assert_eq!(fade.corners, Some([0x80000000; 4]));
    assert!(fade.awaiting_paint());
    fade.painted();
    assert!(!fade.ready(), "an earlier surface is not the endpoint");
    fade.advance(5.0)?;
    assert!(!fade.ready(), "elapsed host time is not presentation");
    fade.rendered();
    fade.painted();
    assert!(fade.ready());
    Ok(())
}
