use super::*;
#[test]
fn stored_controller_targets_ignore_later_handler_cursor_changes() {
    let mut name = [0; TRACK_NAME_BYTES];
    name[..4].copy_from_slice(b"same");
    let mut c = AnimationColours::new(
        vec![
            ColourBinding {
                name,
                renderer: Some(0),
            },
            ColourBinding {
                name,
                renderer: Some(1),
            },
        ]
        .into(),
        2,
    )
    .unwrap();
    let mut p = ActorPose::default();
    p.prepare(1).unwrap();
    p.set_name(0, b"same");
    let row = p.row_mut(0).unwrap();
    row.colour_rate_written = true;
    row.colour_rate_lanes = 8;
    row.colour_rate[3] = 0.2;
    let mut cursor = 1;
    let targets = c.bind_controller(&p, &mut cursor);
    assert_eq!(targets, vec![Some(1)]);
    cursor = 0;
    let other = c.bind_controller(&p, &mut cursor);
    assert_eq!(other, vec![Some(0)]);
    c.apply_bound(&p, &targets, |_| false);
    assert_eq!(c.renderers()[0].value, [1.0; 4]);
    assert_eq!(c.renderers()[1].value, [1.0, 1.0, 1.0, 0.2]);
}
