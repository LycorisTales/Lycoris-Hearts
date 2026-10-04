//! USA global shadow insertion and grouped-volume paint ownership.
use crate::{scene_pass::RetainedShadow, shadow_pass::SceneShadowPlan};
use lycoris_engine::animation_shadow::ShadowClass;
use std::{cmp::Reverse, io};

fn primary_key(object: &RetainedShadow) -> (u32, usize, usize) {
    (
        object.model_index,
        object.native.tree_offset,
        object.native.primary,
    )
}

/// The primary returns before preparing children when its own selection has
/// no rows/rate (22F8DC..8F0). Children independently sort their own LIGHTSTATE,
/// then their actual projection receives this one primary f20.
pub(crate) fn child_shared_rate(
    child: &RetainedShadow,
    casters: &[RetainedShadow],
    lights: &crate::materials::LightBindings,
    global_limit: u8,
    base_rate: f32,
) -> io::Result<Option<f32>> {
    let Some(owner) = casters.iter().find(|owner| {
        primary_key(owner) == primary_key(child) && owner.native.node == owner.native.primary
    }) else {
        return Ok(None);
    };
    let Some(parameters) = owner.parameters else {
        return Ok(None);
    };
    let object = lights.object_state(owner.caster_light_mask, owner.caster_position)?;
    let candidates = lights.shadow_candidates(&object.rows)?;
    let selection = lycoris_assets::shadow::prepare_lights(
        &candidates,
        owner.shadow_position[1],
        parameters.max_shadows,
        global_limit,
        base_rate,
    )?;
    Ok((!selection.indices.is_empty() && selection.rate != 0.0).then_some(selection.rate))
}

/// Sort280A60 inserts after a fixed marker, reversing slot/node iteration.
/// New projected objects insert after the background marker. New volume
/// objects instead insert after StencilClear.prev (281E54..78), so each new
/// handler follows the already sorted volume handlers.
fn global_key(object: &RetainedShadow) -> (u8, u8, u64, Reverse<usize>, Reverse<usize>) {
    match object.native.class {
        ShadowClass::Projected => (
            0,
            0,
            u64::MAX - object.registration,
            Reverse(object.native.tree_offset),
            Reverse(object.native.node),
        ),
        ShadowClass::Volume if object.sorted_at_map_attach => (
            1,
            0,
            u64::MAX - u64::from(object.model_index),
            Reverse(object.native.tree_offset),
            Reverse(object.native.node),
        ),
        ShadowClass::Volume => (
            1,
            1,
            object.registration,
            Reverse(object.native.tree_offset),
            Reverse(object.native.node),
        ),
        ShadowClass::Ordinary => (2, 0, 0, Reverse(0), Reverse(0)),
    }
}

/// Every child retains constructor+83A=1 and therefore emits its own prime7.
/// Tree completion23F7B4 clears the primary+83A;23F7B8 marks the first child+839.
/// Paint children in Add order then the primary (22EB70..22EC40). Thus a third
/// object resets the earlier child's counter instead of accumulating it.
pub(crate) fn arrange(casters: &[RetainedShadow], plan: &mut SceneShadowPlan) -> io::Result<()> {
    let mut objects: Vec<_> = (0..casters.len())
        .filter(|&index| casters[index].native.node == casters[index].native.primary)
        .collect();
    objects.sort_by_key(|&index| global_key(&casters[index]));
    let mut source = std::mem::take(&mut plan.draws)
        .into_iter()
        .map(Some)
        .collect::<Vec<_>>();
    let mut projected = std::mem::take(&mut plan.projected)
        .into_iter()
        .map(Some)
        .collect::<Vec<_>>();
    for index in objects {
        let owner = &casters[index];
        if owner.native.class == ShadowClass::Projected {
            let mut phases: Vec<_> = projected
                .iter()
                .enumerate()
                .filter_map(|(at, draw)| {
                    draw.as_ref()
                        .filter(|draw| draw.caster == index)
                        .map(|draw| (Reverse(draw.light_rank), at))
                })
                .collect();
            phases.sort_unstable();
            for (_, at) in phases {
                plan.projected.push(projected[at].take().unwrap());
            }
            continue;
        }
        if owner.native.class != ShadowClass::Volume {
            continue;
        }
        let count = plan
            .selected_slots
            .iter()
            .find(|(caster, _)| *caster == index)
            .map_or(0, |(_, count)| *count);
        let has_children = casters.iter().any(|child| {
            child.native.node != child.native.primary && primary_key(child) == primary_key(owner)
        });
        for rank in (0..count).rev() {
            let mut children: Vec<_> = source
                .iter()
                .enumerate()
                .filter_map(|(at, draw)| {
                    let draw = draw.as_ref()?;
                    let child = casters.get(draw.caster)?;
                    (draw.caster != index
                        && primary_key(child) == primary_key(owner)
                        && draw.light_rank == rank)
                        .then_some((child.native.node, at))
                })
                .collect();
            children.sort_unstable();
            for (_, at) in children {
                let mut child = source[at].take().unwrap();
                child.setup.prime_seven = true;
                child.phase.resolve_colour = false;
                plan.draws.push(child);
            }
            if let Some(at) = source.iter().position(|draw| {
                draw.as_ref()
                    .is_some_and(|draw| draw.caster == index && draw.light_rank == rank)
            }) {
                let mut primary = source[at].take().unwrap();
                primary.setup.prime_seven = !has_children;
                primary.phase.resolve_colour = true;
                primary.phase.framebuffer_alpha_msb = owner.framebuffer_alpha_msb;
                plan.draws.push(primary);
            }
        }
    }
    // No own row/rate skips the entire primary; a missing secondary slot skips
    // its children (22EB58). Suppressed colour still leaves child alpha writes.
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/shadow_native/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/shadow_native/gpu_tests.rs"]
mod gpu_tests;
