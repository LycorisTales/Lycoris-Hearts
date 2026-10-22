//! CheckCondition_07 through the shared parameter getters (playtest item 24).
use super::*;
use crate::world::{EventAssets, PlaybackPolicy};
use lycoris_core::GameBuild;
use std::io;

struct NoAssets;
impl EventAssets for NoAssets {}

fn ask(world: &mut World, word0: u32, word1: u32) -> Option<BaseResult> {
    ask_with(world, &mut NoAssets, word0, word1)
}

fn ask_with(
    world: &mut World,
    assets: &mut dyn EventAssets,
    word0: u32,
    word1: u32,
) -> Option<BaseResult> {
    WorldHost { world, assets }.condition_base(0x07, word0, word1, &ConditionSlots::new(&[], 0))
}

#[test]
fn getter56_reads_and_stores_personal_data_bit0() -> io::Result<()> {
    // Action data of entities 49/103: 0x00380000 tests the caller's bit.
    use crate::game_state::{ITEM_PARAMETER_BYTES, SessionSeed};
    use std::sync::Arc;
    let mut seed = SessionSeed::blank(
        GameBuild::Usa,
        "condition56-test".to_owned(),
        Arc::<[u8]>::from(vec![0; ITEM_PARAMETER_BYTES]),
    )?;
    seed.ready_mut()
        .ok_or_else(|| io::Error::other("blank seed not ready"))?
        .state
        .people
        .get_mut(30)
        .ok_or_else(|| io::Error::other("personal record missing"))?
        .prefix_mut()[0x10] = 0x10;
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.session_seed = seed.ready().cloned();
    world.slot_defaults = (30, 7);
    let equal = |left| Some(BaseResult::compared(pack_control(0, 0), left, 1));
    // Code 13's bit 4 is set; 56 reads bit 0 only and ignores the variant.
    assert_eq!(ask(&mut world, 0x000d_0000, 1), equal(1));
    assert_eq!(ask(&mut world, 0x0038_0000, 1), equal(0));
    let mut host = WorldHost {
        world: &mut world,
        assets: &mut NoAssets,
    };
    assert_eq!(host.character_parameter(30, 7, 56, Some(3)), Some(0));
    assert_eq!(ask(&mut world, 0x0038_0000, 1), equal(1));
    assert_eq!(ask(&mut world, 0x000d_0000, 1), equal(1));
    // A literal number past the person table reads zero.
    assert_eq!(ask(&mut world, 0x0038_0131, 1), equal(0));
    Ok(())
}
