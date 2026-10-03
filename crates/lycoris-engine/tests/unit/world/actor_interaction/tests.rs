use super::*;
use crate::pad::CROSS;
use crate::{
    actors::{CreateOutcome, InteractionBounds},
    character_display::CharacterWalk,
    world::PlaybackPolicy,
};
use lycoris_core::GameBuild;
use std::sync::Arc;

#[derive(Default)]
struct Assets {
    requested: Vec<(u16, u16, u16, u8)>,
    extra_talk: Option<(u16, u16, u16)>,
}

impl EventAssets for Assets {
    fn person_act_script_for_action(
        &mut self,
        character: u16,
        variant: u16,
        action: u16,
        member: u8,
        script: Option<u32>,
    ) -> io::Result<Option<Arc<[u8]>>> {
        assert_eq!(script, None);
        self.requested.push((character, variant, action, member));
        Ok(
            ((character == 264 && variant == 100 && action == 1 && matches!(member, 4 | 5))
                || (self.extra_talk == Some((character, variant, action)) && member == 4))
                .then(|| Arc::from(&b"EVD\x01"[..])),
        )
    }
}

fn blackjack_world(distance: f32) -> io::Result<(World, ActorId)> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let CreateOutcome::Created(hero) = world.actors.create(1, 0, None, 0)? else {
        return Err(io::Error::other("hero creation refused"));
    };
    let CreateOutcome::Created(blackjack) = world.actors.create(264, 100, None, 0)? else {
        return Err(io::Error::other("Blackjack creation refused"));
    };
    if let Some(actor) = world.actors.get_mut(hero) {
        actor.placement.position.z = 1435.0 - distance;
        actor.placement.position.x = -542.0;
        actor.placement.position.y = -2.0;
        actor.placement.posture.yaw = 0.0;
        actor.data_attached = true;
    }
    if let Some(actor) = world.actors.get_mut(blackjack) {
        actor.placement.position.x = -542.0;
        actor.placement.position.y = -2.0;
        actor.placement.position.z = 1435.0;
        actor.data_attached = true;
        actor.action = Some(1);
        actor.interaction_bounds = Some(InteractionBounds {
            radius: 300.0,
            min_y: -120.0,
            max_y: 120.0,
            offset_x: 0.0,
            offset_z: 0.0,
        });
        actor.floor.attribute = 0x0041_01ff;
        actor.camera_walk = Some(CharacterWalk {
            height: 120.0,
            radius: 30.0,
            half_x: 0.0,
            half_z: 0.0,
            kind: 1,
            centre_x: 0.0,
            centre_z: 0.0,
        });
    }
    Ok((world, hero))
}

#[test]
fn circle_selects_source_backed_blackjack_talk_member() -> io::Result<()> {
    let (mut world, hero) = blackjack_world(135.0)?;
    let mut assets = Assets::default();
    let started = world.run_actor_interaction(
        &mut assets,
        hero,
        Ps2PadState {
            connected: true,
            pressed: CIRCLE,
            ..Ps2PadState::default()
        },
        None,
    )?;
    assert!(started);
    assert_eq!(assets.requested, vec![(264, 100, 1, 4)]);
    assert_eq!(
        world.pending_script_starts,
        vec![PendingScriptStart {
            mode: 0x0d,
            script: 0,
            character: 264,
            variant: 100,
        }]
    );
    Ok(())
}

#[test]
fn interaction_offset_changes_reach_but_not_facing_direction() -> io::Result<()> {
    let (mut world, hero) = blackjack_world(100.0)?;
    let target = world.actors.find(264, 100).unwrap();
    let bounds = world
        .actors
        .get_mut(target)
        .unwrap()
        .interaction_bounds
        .as_mut()
        .unwrap();
    // The volume lies to the side, while the character itself is directly
    // ahead. Facing the character remains valid even across a counter.
    bounds.offset_x = 160.0;
    assert!(world.start_talk_interaction(&mut Assets::default(), hero, None)?);
    Ok(())
}

#[test]
fn near_facing_cone_uses_root_distance_not_offset_distance() -> io::Result<()> {
    let (mut world, hero) = blackjack_world(140.0)?;
    let target = world.actors.find(264, 100).unwrap();
    world
        .actors
        .get_mut(target)
        .unwrap()
        .interaction_bounds
        .as_mut()
        .unwrap()
        .offset_z = 100.0;
    world.actors.get_mut(hero).unwrap().placement.posture.yaw = 40.0f32.to_radians();
    assert!(world.start_talk_interaction(&mut Assets::default(), hero, None)?);
    Ok(())
}

#[test]
fn circle_rejects_an_actor_behind_the_hero() -> io::Result<()> {
    let (mut world, hero) = blackjack_world(135.0)?;
    world
        .actors
        .get_mut(hero)
        .ok_or_else(|| io::Error::other("test hero missing"))?
        .placement
        .posture
        .yaw = std::f32::consts::PI;
    let mut assets = Assets::default();
    let started = world.run_actor_interaction(
        &mut assets,
        hero,
        Ps2PadState {
            connected: true,
            pressed: CIRCLE,
            ..Ps2PadState::default()
        },
        None,
    )?;
    assert!(!started);
    assert!(assets.requested.is_empty());
    assert!(world.pending_script_starts.is_empty());
    Ok(())
}

#[test]
fn variant_zero_person_waits_for_person_manager_reaction_gates() -> io::Result<()> {
    let (mut world, hero) = blackjack_world(135.0)?;
    let person = world
        .actors
        .find(264, 100)
        .ok_or_else(|| io::Error::other("test person missing"))?;
    world
        .actors
        .get_mut(person)
        .ok_or_else(|| io::Error::other("test person slot missing"))?
        .packed = 0;
    world.persons.get_mut(264).unwrap().flags[0] = 3;
    let mut assets = Assets::default();
    let started = world.run_actor_interaction(
        &mut assets,
        hero,
        Ps2PadState {
            connected: true,
            pressed: CIRCLE,
            ..Ps2PadState::default()
        },
        None,
    )?;
    assert!(!started);
    assert!(assets.requested.is_empty());
    assert!(world.pending_script_starts.is_empty());
    Ok(())
}

#[test]
fn cross_does_not_dispatch_a_reaction_without_kick_contact() -> io::Result<()> {
    let (mut world, hero) = blackjack_world(55.0)?;
    let mut assets = Assets::default();
    let started = world.run_actor_interaction(
        &mut assets,
        hero,
        Ps2PadState {
            connected: true,
            pressed: CROSS,
            ..Ps2PadState::default()
        },
        None,
    )?;
    assert!(!started);
    assert!(assets.requested.is_empty());
    assert!(world.pending_script_starts.is_empty());
    Ok(())
}

#[test]
fn circle_dispatches_a_loaded_talk_member_above_the_old_entity_bound() -> io::Result<()> {
    let (mut world, hero) = blackjack_world(135.0)?;
    let target = world.actors.find(264, 100).unwrap();
    world.actors.get_mut(target).unwrap().number = 4296;
    let mut assets = Assets {
        extra_talk: Some((4296, 100, 1)),
        ..Assets::default()
    };
    assert!(world.start_talk_interaction(&mut assets, hero, None)?);
    assert_eq!(assets.requested, vec![(4296, 100, 1, 4)]);
    assert_eq!(
        world.pending_script_starts,
        vec![PendingScriptStart {
            mode: TALK_MODE,
            script: 0,
            character: 4296,
            variant: 100,
        }]
    );
    Ok(())
}

#[test]
fn high_entity_without_a_loaded_talk_member_remains_noninteractive() -> io::Result<()> {
    let (mut world, hero) = blackjack_world(135.0)?;
    let target = world.actors.find(264, 100).unwrap();
    world.actors.get_mut(target).unwrap().number = 4296;
    let mut assets = Assets::default();
    assert!(!world.start_talk_interaction(&mut assets, hero, None)?);
    assert_eq!(assets.requested, vec![(4296, 100, 1, 4)]);
    assert!(world.pending_script_starts.is_empty());
    Ok(())
}
