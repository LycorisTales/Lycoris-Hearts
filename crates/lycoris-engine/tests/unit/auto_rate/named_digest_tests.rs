use super::*;
#[test]
fn pending_curves_are_digest_visible_before_the_first_run() {
    let mut short = CharaAutoRate::default();
    let mut long = CharaAutoRate::default();
    short.play_transparency_nodes(&[4], 0, 1, 5.0, None, 0.2);
    long.play_transparency_nodes(&[4], 0, 1, 10.0, None, 0.2);
    assert_eq!(short.named_rate(4).unwrap().transparency(1), 1.0);
    assert_eq!(long.named_rate(4).unwrap().transparency(1), 1.0);
    let mut first = Vec::new();
    short.fold_named_digest(|word| first.push(word));
    let mut second = Vec::new();
    long.fold_named_digest(|word| second.push(word));
    assert_ne!(first, second);
    assert_eq!(first, {
        let mut restored = Vec::new();
        short.clone().fold_named_digest(|word| restored.push(word));
        restored
    });
}
