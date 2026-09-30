//! Ordered writes to the shared SAF / programmable colour index-zero owner.
use crate::actors::Actor;
use std::io;

pub(super) fn publish(
    actor: &mut Actor,
    node: u32,
    rgb: bool,
    alpha: bool,
    tick: u64,
) -> io::Result<()> {
    let Some(slot) = actor
        .auto_rate
        .named_rate(node)
        .and_then(|rates| rates.colour_rates().iter().find(|slot| slot.index == 0))
        .copied()
    else {
        return Ok(());
    };
    publish_colour_value(
        actor,
        node,
        rgb.then_some(slot.value),
        alpha.then_some(slot.alpha),
        tick,
    )
}

fn publish_colour_value(
    actor: &mut Actor,
    node: u32,
    rgb: Option<[f32; 3]>,
    alpha: Option<f32>,
    tick: u64,
) -> io::Result<()> {
    let Some(state) = actor.animation.colours.as_mut() else {
        return Err(crate::accuracy::UnsupportedBehavior::new(
            "AM04",
            "AutoRate lost its live renderer colour owner",
            tick,
        )
        .into_error());
    };
    let mut rgba = state
        .colour_value_for_node(node as usize)
        .map_err(|reason| {
            crate::accuracy::UnsupportedBehavior::new("AM04", reason, tick).into_error()
        })?;
    if let Some(rgb) = rgb {
        rgba[..3].copy_from_slice(&rgb);
    }
    if let Some(alpha) = alpha {
        rgba[3] = alpha;
    }
    state
        .write_colour_value_for_node(node as usize, rgba)
        .map_err(|reason| {
            crate::accuracy::UnsupportedBehavior::new("AM04", reason, tick).into_error()
        })?;
    Ok(())
}

fn palette_mesh(
    actor: &Actor,
    node: u32,
    tick: u64,
) -> io::Result<crate::animation_colour::ColourObjectId> {
    actor
        .animation
        .colours
        .as_ref()
        .and_then(|state| state.layout.nodes.get(node as usize))
        .map(|node| node.object)
        .ok_or_else(|| {
            crate::accuracy::UnsupportedBehavior::new(
                "AM04",
                "palette rate lost its selected model object",
                tick,
            )
            .into_error()
        })
}

pub(super) fn palette_value(actor: &Actor, node: u32, index: u32, tick: u64) -> io::Result<f32> {
    let mesh = palette_mesh(actor, node, tick)?;
    if !actor.animation.texture_modifiers.installed() {
        return Err(crate::accuracy::UnsupportedBehavior::new(
            "AM04",
            "palette modifier owner unavailable",
            tick,
        )
        .into_error());
    }
    Ok(actor
        .animation
        .texture_modifiers
        .palette_values_for_mesh(mesh)
        .find(|row| row.id == index)
        .map_or(0.0, |row| row.value))
}

pub(super) fn publish_palette(
    actor: &mut Actor,
    node: u32,
    index: u32,
    value: f32,
    tick: u64,
) -> io::Result<()> {
    let mesh = palette_mesh(actor, node, tick)?;
    actor
        .animation
        .texture_modifiers
        .set_palette_value(mesh, index, value)
        .map_err(|reason| {
            crate::accuracy::UnsupportedBehavior::new("AM04", reason, tick).into_error()
        })?;
    Ok(())
}

pub(super) fn visibility_value(actor: &Actor, node: u32, tick: u64) -> io::Result<f32> {
    let model = actor.animation.colours.as_ref().ok_or_else(|| {
        crate::accuracy::UnsupportedBehavior::new(
            "AM10",
            "visibility rate lost its selected model owner",
            tick,
        )
        .into_error()
    })?;
    actor
        .animation
        .applied
        .object_visibility(model, node)?
        .ok_or_else(|| {
            crate::accuracy::UnsupportedBehavior::new(
                "AM10",
                "visibility rate lacks its selected object's current +0x200 value",
                tick,
            )
            .into_error()
        })
}

pub(super) fn publish_visibility(
    actor: &mut Actor,
    node: u32,
    value: f32,
    tick: u64,
) -> io::Result<()> {
    let model = actor.animation.colours.as_ref().ok_or_else(|| {
        crate::accuracy::UnsupportedBehavior::new(
            "AM10",
            "visibility rate lost its selected model owner",
            tick,
        )
        .into_error()
    })?;
    actor
        .animation
        .applied
        .write_visibility_for_node(model, node, value)
}

pub(super) fn run(actor: &mut Actor, sync: f32, tick: u64) -> io::Result<()> {
    for write in actor.auto_rate.run_named_writes(sync) {
        match write {
            crate::auto_rate::NamedRateWrite::Colour {
                node,
                index: 0,
                rgb,
                alpha,
            } => publish_colour_value(actor, node, rgb, alpha, tick)?,
            crate::auto_rate::NamedRateWrite::Palette { node, index, value } => {
                publish_palette(actor, node, index, value, tick)?
            }
            crate::auto_rate::NamedRateWrite::Visibility { node, value } => {
                publish_visibility(actor, node, value, tick)?
            }
            crate::auto_rate::NamedRateWrite::Scale { node, value } => {
                super::auto_rate_scale::publish(actor, node, value, tick)?
            }
            // Other programmable colour slots retain their own renderer cache.
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/unit/world/auto_rate_colour/tests.rs"]
mod tests;
