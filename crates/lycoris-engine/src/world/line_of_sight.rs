use crate::movement::GroundQuery;
use std::io;

pub fn between_characters(
    ground: &mut impl GroundQuery,
    source_position: [f32; 3],
    source_group: u8,
    target_position: [f32; 3],
    target_group: u8,
) -> io::Result<bool> {
    if !ground.has_landscape() {
        return Ok(false);
    }
    if ground
        .cross_line(source_group, source_position, target_position)?
        .is_some()
    {
        return Ok(true);
    }

    if source_group != target_group {
        return Ok(ground
            .cross_line(target_group, source_position, target_position)?
            .is_some());
    }
    Ok(false)
}

pub fn between_character_and_point(
    ground: &mut impl GroundQuery,
    source_position: [f32; 3],
    source_group: u8,
    target_position: [f32; 3],
) -> io::Result<bool> {
    if !ground.has_landscape() {
        return Ok(false);
    }
    if ground
        .cross_line(source_group, source_position, target_position)?
        .is_some()
    {
        return Ok(true);
    }
    let target_ground = ground.height(target_position)?;
    if target_ground.accepted && target_ground.group != source_group {
        return Ok(ground
            .cross_line(target_ground.group, source_position, target_position)?
            .is_some());
    }
    Ok(false)
}
