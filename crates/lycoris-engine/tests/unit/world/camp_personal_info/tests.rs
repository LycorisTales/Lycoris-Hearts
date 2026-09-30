use super::*;
#[test]
fn changing_messages_retains_panel_and_exit_keeps_previous_message() {
    let mut info = PersonalInfo::default();
    info.tick(Some(PersonalInfoMessage::Skill(39)), 1.0);
    for _ in 0..23 {
        info.tick(Some(PersonalInfoMessage::Skill(39)), 1.0);
    }
    assert_eq!(info.active.unwrap().alpha, 128);
    info.tick(Some(PersonalInfoMessage::Equipment(108)), 1.0);
    assert_eq!(info.active.unwrap().entry_clock(), 9.0);
    assert_eq!(info.active.unwrap().alpha, 0);
    info.tick(None, 1.0);
    assert_eq!(
        info.departing.unwrap().message,
        PersonalInfoMessage::Equipment(108)
    );
    info.tick(Some(PersonalInfoMessage::Skill(31)), 1.0);
    assert_eq!(info.active.unwrap().entry_clock(), 0.0);
    assert_eq!(info.departing.unwrap().exit_clock(), Some(1.0));
    for _ in 0..8 {
        info.tick(Some(PersonalInfoMessage::Skill(31)), 1.0);
    }
    assert!(info.departing.is_none());
}
