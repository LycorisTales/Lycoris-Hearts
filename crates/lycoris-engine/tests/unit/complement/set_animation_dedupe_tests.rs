use super::*;

fn block(index: u32, behaviour: u16) -> AnimationRequest {
    AnimationRequest {
        index,
        slot: 3,
        behaviour,
        ..Default::default()
    }
}

#[test]
fn behaviour_bit_3_rejects_a_block_already_queued_behind_the_read_cursor() {
    let mut anim = CharacterAnim::new();
    assert_eq!(anim.set_animation(block(5, 0)), Ok(0));
    assert_eq!(anim.set_animation(block(6, 0)), Ok(1));
    // SetAnimation 28E118..28E134: word 0 of a queued block matches.
    assert_eq!(
        anim.set_animation(block(5, behaviour::DEDUPE)),
        Err(ParkError::Duplicate)
    );
    // The word carries the slot byte, so the same number in another slot
    // is a different block.
    let other_slot = AnimationRequest {
        slot: 1,
        ..block(5, behaviour::DEDUPE)
    };
    assert_eq!(anim.set_animation(other_slot), Ok(2));
    // Without bit 3 nothing is compared.
    assert_eq!(anim.set_animation(block(6, 0)), Ok(3));
    assert_eq!(anim.parked(), 4);
}

#[test]
fn a_wrapped_ring_is_not_walked_for_duplicates() {
    let mut anim = CharacterAnim::new();
    for index in 1..=7 {
        anim.set_animation(block(index, 0)).unwrap();
    }
    for _ in 0..7 {
        assert!(anim.refuse_parked().is_some());
    }
    assert_eq!(anim.set_animation(block(10, 0)), Ok(7));
    assert_eq!(anim.set_animation(block(11, 0)), Ok(0));
    assert_eq!(anim.cursors(), (7, 1));
    // 28E104..28E108: the read cursor is not below the write cursor, so the
    // queued block 10 at entry 7 is never compared and the request parks.
    assert_eq!(anim.set_animation(block(10, behaviour::DEDUPE)), Ok(1));
    assert_eq!(anim.parked(), 3);
}
