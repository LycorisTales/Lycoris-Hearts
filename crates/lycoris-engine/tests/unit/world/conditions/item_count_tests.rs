//! USA CheckCondition_16 (2C8310): the item number passes through
//! GetAbstractionItemNumber (2C74E0) after the personal record is found.
use super::*;
use crate::{
    game_state::{ITEM_PARAMETER_BYTES, SessionSeed},
    interpreter::ScriptSlot,
    inventory::ItemInfo,
    world::{EventAssets, PlaybackPolicy},
};
use lycoris_core::GameBuild;
use std::io;

struct NoAssets;
impl EventAssets for NoAssets {}

fn ask(
    world: &mut World,
    word0: u32,
    word1: u32,
    caller: Option<&ScriptSlot>,
) -> Option<BaseResult> {
    let slots: Vec<ScriptSlot> = caller.cloned().into_iter().collect();
    let mut host = WorldHost {
        world,
        assets: &mut NoAssets,
    };
    condition_base_with_values(
        &mut host,
        0x10,
        word0,
        word1,
        &ConditionSlots::new(&slots, 0),
        &mut |_| None,
    )
}

#[test]
fn item_numbers_9900_to_9909_read_the_caller_locals() -> io::Result<()> {
    let seed = SessionSeed::blank(
        GameBuild::Usa,
        "condition-item-fixture".into(),
        vec![0; ITEM_PARAMETER_BYTES].into(),
    )?;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.install_session_seed(seed.ready().unwrap().clone());
    let record = world
        .session_seed
        .as_mut()
        .and_then(|seed| seed.state.people.get_mut(1))
        .ok_or_else(|| io::Error::other("person 1 missing"))?;
    record.inventory.second[0] = ItemInfo([0x49, 0x01, 3, 0]);
    record.inventory.second[1] = ItemInfo([0x50, 0x01, 1, 0]);
    let mut caller = ScriptSlot::empty(0);
    caller.values.local[3] = 0x149;
    // Character 1 in bits 0..13, item 9903 (local 3) in bits 14..27.
    let local = 1 | (9903 << 14);
    assert_eq!(
        ask(&mut world, local, 3, Some(&caller)),
        Some(BaseResult::compared(0x80, 3, 3))
    );
    // A local holding zero counts every occupied entry, as literal 0 does.
    caller.values.local[3] = 0;
    assert_eq!(
        ask(&mut world, local, 2, Some(&caller)),
        Some(BaseResult::compared(0x80, 2, 2))
    );
    assert_eq!(
        ask(&mut world, 1 | (0x150 << 14), 1, Some(&caller)),
        Some(BaseResult::compared(0x80, 1, 1)),
        "literal items are not abstracted"
    );
    // Without a caller SCR_DATA there are no locals to read.
    assert_eq!(ask(&mut world, local, 3, None), None);
    Ok(())
}
