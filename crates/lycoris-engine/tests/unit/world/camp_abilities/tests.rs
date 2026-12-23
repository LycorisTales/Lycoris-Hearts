use super::*;

/// Everything owned at its top value, with room for all of it.
fn all() -> Abilities {
    let mut limits = Abilities::empty();
    for ability in Ability::ALL {
        for _ in 0..ability.max() {
            limits.raise(ability);
        }
    }
    limits
}

/// The kit the screen tests start from: Dodge Roll, Aerial Dodge and Glide
/// LV1, and Guard.
fn kit() -> Abilities {
    let mut abilities = Abilities::empty();
    for ability in [
        Ability::DodgeRoll,
        Ability::AerialDodge,
        Ability::Glide,
        Ability::Guard,
    ] {
        abilities.raise(ability);
    }
    abilities
}

#[test]
fn pages_list_their_abilities_and_each_copy() {
    let action = group_rows(Group::Action, &all());
    assert_eq!(action[0], (Ability::Guard, 0));
    assert_eq!(action.len(), 19);
    assert_eq!(group_rows(Group::Growth, &all()).len(), 5);
    let support = group_rows(Group::Support, &all());
    // KH2's order: Scan first, Aerial Recovery, then Combo Plus's copies.
    assert_eq!(support[0], (Ability::Scan, 0));
    assert_eq!(support[1], (Ability::AerialRecovery, 0));
    assert_eq!(support[4], (Ability::ComboPlus, 2));
    assert_eq!(support[5], (Ability::AirComboPlus, 0));
    // Each copy of Combo Plus, Air Combo Plus and Lucky Lucky (three), MP
    // Hastera and Finishing Plus (two).
    assert_eq!(support.len(), 37);
}

#[test]
fn only_owned_abilities_are_listed_and_steps_stop_at_the_owned_level() {
    let mut limits = Abilities::empty();
    limits.raise(Ability::Guard);
    limits.raise(Ability::DodgeRoll);
    limits.raise(Ability::DodgeRoll);
    limits.raise(Ability::ComboPlus);
    assert_eq!(
        group_rows(Group::Action, &limits),
        vec![(Ability::Guard, 0)]
    );
    assert_eq!(
        group_rows(Group::Support, &limits),
        vec![(Ability::ComboPlus, 0)]
    );
    let mut screen = CampAbilities::new(&Abilities::empty(), &limits, 4);
    assert_eq!(screen.capacity(), 4);
    assert_eq!(screen.toggle(), Some(AbilityChange::Accepted), "Guard on");
    screen.change_page(true);
    assert_eq!(screen.rows(), 1);
    assert_eq!(
        screen.toggle(),
        Some(AbilityChange::Refused),
        "3 AP more than 4"
    );
    screen.change_page(false);
    screen.toggle();
    screen.change_page(true);
    screen.toggle();
    assert_eq!(screen.step_level(true), Some(AbilityChange::Accepted));
    assert_eq!(screen.step_level(true), None, "LV2 is all Jack owns");
    assert_eq!(screen.values.value(Ability::DodgeRoll), 2);
}

#[test]
fn l1_r1_wrap_through_the_pages_and_l2_r2_page_the_rows() {
    let mut screen = CampAbilities::new(&kit(), &all(), 999);
    assert_eq!(screen.page(), Group::Action);
    screen.change_page(false);
    assert_eq!(screen.page(), Group::Support);
    assert!(screen.move_page(true));
    assert_eq!((screen.row, screen.top), (10, 10));
    while screen.move_page(true) {}
    assert_eq!((screen.row, screen.top), (36, 27), "the last row");
    while screen.move_page(false) {}
    assert_eq!((screen.row, screen.top), (0, 0));
    screen.change_page(true);
    assert_eq!(screen.page(), Group::Action);
    assert!(!screen.move_row(false), "Guard is the first action");
}

#[test]
fn toggles_keep_levels_and_copies_follow_the_count() {
    let mut screen = CampAbilities::new(&kit(), &all(), 999);
    screen.change_page(true);
    // Dodge Roll (the fifth growth row) LV1 up to LV3, off, then on at LV3.
    for _ in 0..4 {
        screen.move_row(true);
    }
    assert_eq!(screen.step_level(true), Some(AbilityChange::Accepted));
    screen.step_level(true);
    assert_eq!(screen.values.value(Ability::DodgeRoll), 3);
    let used = screen.values.ap_used();
    assert_eq!(screen.toggle(), Some(AbilityChange::Accepted));
    assert_eq!(screen.values.value(Ability::DodgeRoll), 0);
    assert_eq!(screen.values.ap_used(), used - Ability::DodgeRoll.cost());
    assert_eq!(screen.shown_level(Ability::DodgeRoll), 1);
    assert_eq!(screen.step_level(true), None, "off");
    screen.toggle();
    assert_eq!(screen.values.value(Ability::DodgeRoll), 3);
    // The third Combo Plus row (rows 2 to 4, after Scan and Aerial
    // Recovery) adds a copy; the first takes one away.
    screen.change_page(true);
    for _ in 0..4 {
        screen.move_row(true);
    }
    assert!(!screen.row_on(screen.row));
    screen.toggle();
    assert_eq!(screen.values.value(Ability::ComboPlus), 1);
    assert!(screen.row_on(2) && !screen.row_on(4));
    screen.move_row(false);
    screen.move_row(false);
    screen.toggle();
    assert_eq!(screen.values.value(Ability::ComboPlus), 0);
    assert_eq!(screen.step_level(true), None, "no levels");
}
