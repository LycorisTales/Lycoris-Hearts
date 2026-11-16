use super::RetainedClips;
use std::sync::Arc;

fn bytes(content: &[u8]) -> Arc<[u8]> {
    Arc::from(content)
}

#[test]
fn copies_with_equal_bytes_share_one_decode() {
    let mut clips = RetainedClips::<u32>::default();
    let first = bytes(b"kods-a");
    let copy = bytes(b"kods-a");
    assert!(!Arc::ptr_eq(&first, &copy));
    let source = clips.intern(&first);
    assert_eq!(clips.take(source, (1, 2, 3)), None);
    clips.put(source, (1, 2, 3), Some(7));
    assert_eq!(clips.intern(&copy), source);
    assert_eq!(clips.intern(&first), source);
    assert_eq!(clips.take(source, (1, 2, 3)), Some(Some(7)));
    assert_eq!(clips.take(source, (1, 2, 4)), None);
}

#[test]
fn different_bytes_of_equal_length_are_separate() {
    let mut clips = RetainedClips::<u32>::default();
    let first = clips.intern(&bytes(b"kods-a"));
    clips.put(first, (1, 2, 3), Some(7));
    let second = clips.intern(&bytes(b"kods-b"));
    assert_ne!(first, second);
    assert_eq!(clips.take(second, (1, 2, 3)), None);
}

#[test]
fn a_source_without_a_clip_is_remembered() {
    let mut clips = RetainedClips::<u32>::default();
    let source = clips.intern(&bytes(b"kods-a"));
    clips.put(source, (1, 2, 3), None);
    assert_eq!(clips.take(source, (1, 2, 3)), Some(None));
}

#[test]
fn unshared_copies_are_released_but_one_remains() {
    let mut clips = RetainedClips::<u32>::default();
    let first = bytes(b"kods-a");
    let copy = bytes(b"kods-a");
    let source = clips.intern(&first);
    clips.put(source, (1, 2, 3), Some(7));
    assert_eq!(clips.intern(&copy), source);
    let first_weak = Arc::downgrade(&first);
    let copy_weak = Arc::downgrade(&copy);
    drop(first);
    drop(copy);
    clips.intern(&bytes(b"kods-z"));
    let alive =
        usize::from(first_weak.upgrade().is_some()) + usize::from(copy_weak.upgrade().is_some());
    assert_eq!(alive, 1);
    assert_eq!(clips.intern(&bytes(b"kods-a")), source);
    assert_eq!(clips.take(source, (1, 2, 3)), Some(Some(7)));
}

#[test]
fn clear_forgets_every_source() {
    let mut clips = RetainedClips::<u32>::default();
    let held = bytes(b"kods-a");
    let source = clips.intern(&held);
    clips.put(source, (1, 2, 3), Some(7));
    clips.clear();
    let source = clips.intern(&held);
    assert_eq!(clips.take(source, (1, 2, 3)), None);
}
