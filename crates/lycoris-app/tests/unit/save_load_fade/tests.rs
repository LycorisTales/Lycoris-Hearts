use super::*;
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
