use super::*;

#[test]
fn a_foot_sounds_once_when_an_authored_node_returns_to_the_landscape() {
    let foot = [Some([0.0, 10.0, 0.0]), None, None, None];
    let missed = contact_transitions(0, foot, [None; 4]);
    assert_eq!(
        missed,
        ContactResult {
            airborne: 1,
            landed: 0
        }
    );
    let approaching = contact_transitions(missed.airborne, foot, [Some(3.0), None, None, None]);
    assert_eq!(
        approaching,
        ContactResult {
            airborne: 1,
            landed: 0
        }
    );
    let landed = contact_transitions(approaching.airborne, foot, [Some(11.0), None, None, None]);
    assert_eq!(
        landed,
        ContactResult {
            airborne: 0,
            landed: 1
        }
    );
    let held = contact_transitions(landed.airborne, foot, [Some(11.0), None, None, None]);
    assert_eq!(
        held,
        ContactResult {
            airborne: 0,
            landed: 0
        }
    );
}

#[test]
fn retail_surface_gait_and_speed_choose_the_bank_eight_sequence_id() {
    assert_eq!(footstep_id(1, 3, 7.99), Some(3));
    assert_eq!(footstep_id(2, 3, 8.0), Some(21));
    assert_eq!(footstep_id(0, 3, 99.0), None);
}
