//! The Scale event command writes the selected hierarchy object's local scale.
use crate::{
    actors::{Actor, ActorId, ActorStore},
    world::EventAssets,
};
use std::io;

pub(super) fn prepare(
    actors: &mut ActorStore,
    assets: &mut dyn EventAssets,
    id: ActorId,
    tick: u64,
    nodes: &[u32],
) -> io::Result<()> {
    let Some(actor) = actors.get(id) else {
        return Ok(());
    };
    let Some(file) = actor.file else {
        return Err(crate::accuracy::UnsupportedBehavior::new(
            "AM20",
            "Scale rate has no selected model file",
            tick,
        )
        .into_error());
    };
    // A model change invalidates the applied hierarchy. Reuse a retained full
    // tree when this request already addresses its live object slots.
    if nodes
        .iter()
        .all(|&node| actor.animation.node_scale(node).is_some())
    {
        return Ok(());
    }
    let selector = actor.modelling_selector;
    let tree = assets
        .actor_node_tree(file.disk, selector)?
        .ok_or_else(|| {
            crate::accuracy::UnsupportedBehavior::new(
                "AM20",
                "Scale rate has no selected hierarchy source",
                tick,
            )
            .into_error()
        })?;
    let Some(actor) = actors.get_mut(id) else {
        return Ok(());
    };
    actor.animation.applied.prepare_nodes(&tree.0, &tree.1)?;
    Ok(())
}

pub(super) fn current(actor: &Actor, node: u32, tick: u64) -> io::Result<[f32; 3]> {
    actor.animation.node_scale(node).ok_or_else(|| {
        crate::accuracy::UnsupportedBehavior::new(
            "AM20",
            format!("Scale rate node {node} has no live hierarchy scale"),
            tick,
        )
        .into_error()
    })
}

pub(super) fn publish(actor: &mut Actor, node: u32, value: [f32; 3], tick: u64) -> io::Result<()> {
    if actor.animation.set_node_scale(node, value) {
        return Ok(());
    }
    Err(crate::accuracy::UnsupportedBehavior::new(
        "AM20",
        format!("Scale rate node {node} lost its live hierarchy owner"),
        tick,
    )
    .into_error())
}

#[cfg(test)]
#[path = "../../tests/unit/world/auto_rate_scale/tests.rs"]
mod tests;
