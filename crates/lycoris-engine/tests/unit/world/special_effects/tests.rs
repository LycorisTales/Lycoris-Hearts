use super::*;
#[test]
fn native_queries_share_owner_but_apply_distinct_effect_masks() {
    let manager = SpecialEffectCollection {
        equipment_owned: false,
        run_halt: 0,
        hunter_count: 0,
        kick_count: 0,
        avoid_count: 0,
        skill_parameters: Vec::new(),
        owners: vec![CharacterEffects {
            character: 1,
            variant: 7,
            elements: vec![
                SpecialEffectElement {
                    id: 0x2071,
                    value: 0,
                    runtime: [0; 2],
                },
                SpecialEffectElement {
                    id: 0x2072,
                    value: 20,
                    runtime: [0; 2],
                },
                SpecialEffectElement {
                    id: 0x2072,
                    value: 5,
                    runtime: [0; 2],
                },
                SpecialEffectElement {
                    id: 0x3072,
                    value: 99,
                    runtime: [0; 2],
                },
            ],
        }],
    };
    let effects = manager.for_character(1, 0).unwrap();
    assert!(effects.contains(0x2071, 0xffff));
    assert_eq!(effects.shop_discount_percent(), 75);
    assert!(manager.for_character(2, 0).is_none());
}
