use super::*;
fn name(s: &[u8]) -> [u8; TRACK_NAME_BYTES] {
    let mut n = [0; TRACK_NAME_BYTES];
    n[..s.len()].copy_from_slice(s);
    n
}
fn pose(rows: &[(&[u8], [f32; 4], u8)]) -> ActorPose {
    let mut p = ActorPose::default();
    p.prepare(rows.len()).unwrap();
    for (i, (n, v, m)) in rows.iter().enumerate() {
        p.set_name(i, n);
        let r = p.row_mut(i).unwrap();
        r.colour_rate = *v;
        r.colour_rate_lanes = *m;
        r.colour_rate_written = *m != 0;
    }
    p
}
fn apply(c: &mut AnimationColours, p: &ActorPose, redirected: impl Fn(usize) -> bool) {
    let targets = c.bind_controller(p, &mut 0);
    c.apply_bound(p, &targets, redirected);
}
fn owner() -> AnimationColours {
    AnimationColours::new(
        vec![
            ColourBinding {
                name: name(b"same"),
                renderer: Some(0),
            },
            ColourBinding {
                name: name(b"marker"),
                renderer: None,
            },
            ColourBinding {
                name: name(b"same"),
                renderer: Some(1),
            },
            ColourBinding {
                name: name(b"redirect"),
                renderer: Some(0),
            },
        ]
        .into(),
        2,
    )
    .unwrap()
}
#[test]
fn inclusive_cursor_aliases_and_unwritten_tracks_select_native_objects() {
    let mut c = owner();
    apply(
        &mut c,
        &pose(&[
            (b"same", [0.2, 0.3, 0.4, 99.0], 7),
            (b"same", [99.0, 99.0, 99.0, 0.5], 8),
            (b"marker", [99.0; 4], 0),
            (b"same", [0.6, 0.7, 0.8, 99.0], 7),
        ]),
        |_| false,
    );
    assert_eq!(c.renderers[0].value, [0.2, 0.3, 0.4, 0.5]);
    assert_eq!(c.renderers[1].value, [0.6, 0.7, 0.8, 1.0]);
    // Explicitly bind this test controller at cursor0; no runtime reset is inferred.
    apply(
        &mut c,
        &pose(&[(b"same", [99.0, 99.0, 99.0, 0.25], 8)]),
        |_| false,
    );
    assert_eq!(c.renderers[0].value, [0.2, 0.3, 0.4, 0.25]);
    assert_eq!(c.renderers[1].value, [0.6, 0.7, 0.8, 1.0]);
}
#[test]
fn frame_gap_restore_and_new_attachment_have_distinct_lifetimes() {
    let mut c = owner();
    apply(
        &mut c,
        &pose(&[(b"same", [0.2, 0.3, 0.4, 99.0], 7)]),
        |_| false,
    );
    let saved = c.clone();
    apply(&mut c, &ActorPose::default(), |_| false);
    assert_eq!(c, saved);
    apply(
        &mut c,
        &pose(&[(b"redirect", [99.0, 99.0, 99.0, 0.2], 8)]),
        |_| false,
    );
    assert_eq!(c.renderers[0].value, [0.2, 0.3, 0.4, 0.2]);
    assert_eq!(saved.renderers[0].value, [0.2, 0.3, 0.4, 1.0]);
    let mut words = Vec::new();
    c.fold_digest(&mut |v| words.push(v));
    let mut old = Vec::new();
    saved.fold_digest(&mut |v| old.push(v));
    assert_ne!(words, old);
    assert_eq!(owner().renderers[0], RendererColour::default());
}
#[test]
fn private_proxy_and_absent_renderer_do_not_write() {
    let mut c = owner();
    apply(
        &mut c,
        &pose(&[(b"same", [0.0; 4], 15), (b"marker", [0.0; 4], 15)]),
        |i| i == 0,
    );
    assert!(c.renderers.iter().all(|r| *r == RendererColour::default()));
    assert!(
        AnimationColours::new(
            vec![ColourBinding {
                name: name(b"bad"),
                renderer: Some(3)
            }]
            .into(),
            2
        )
        .is_err()
    );
}
