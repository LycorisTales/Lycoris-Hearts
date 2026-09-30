use super::*;

pub(super) fn character_parameter(world: &World, word0: u32, word1: u32) -> Option<BaseResult> {
    let (number, variant) = resolve(world, word0 & 0xffff, 0)?;
    character_parameter_resolved(world, number, variant, word0, word1)
}

pub(super) fn facing_orientation(
    world: &mut World,
    assets: &mut dyn crate::world::EventAssets,
    word0: u32,
    word1: u32,
) -> Option<BaseResult> {
    let selector = (word1 >> 28) & 7;
    let subject = resolve(world, word0 & 0xffff, (word0 >> 16) & 0xff)?;
    let target_code = (word0 >> 24) | ((word1 & 0xff) << 8);
    let target = if selector == 1 {
        Some(resolve(world, target_code, (word1 >> 8) & 0xff)?)
    } else {
        None
    };
    let stand = if selector == 2 {
        if target_code >= 1000 {
            return None;
        }
        let map = world.map.data_map()?;
        match assets.map_stand_position(map, target_code) {
            Ok(Some(pose)) if !pose.empty => Some(StandLookup::Pose(pose)),
            Ok(Some(_)) => Some(StandLookup::Missing),
            Ok(None) | Err(_) => return None,
        }
    } else {
        None
    };
    facing_orientation_resolved(world, word1, subject, target, stand)
}

pub(super) fn schedule_list(world: &World, word0: u32, word1: u32) -> Option<BaseResult> {
    let (number, _) = resolve(world, word0 & 0xffff, 0)?;
    schedule_list_resolved(world, number, word1)
}

pub(super) fn map_number(world: &mut World, word0: u32, word1: u32) -> Option<BaseResult> {
    let number = if word1 >> 29 == 0 {
        Some(resolve(world, word0 & 0xffff, 0)?.0)
    } else {
        None
    };
    map_number_resolved(world, number, word1)
}

pub(super) fn character_present(world: &mut World, word0: u32) -> Option<BaseResult> {
    let (number, variant) = resolve(world, word0 & 0xffff, (word0 >> 16) & 0xff)?;
    character_present_resolved(world, number, variant)
}
