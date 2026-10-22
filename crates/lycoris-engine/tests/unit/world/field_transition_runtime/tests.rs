use super::*;
use crate::{actors::CreateOutcome, world::PlaybackPolicy};
use lycoris_core::GameBuild;

#[test]
fn exit_facing_prefers_plus250_then_falls_back_to_authored_exit() -> io::Result<()> {
    struct Stands {
        first_empty: bool,
        reads: Vec<u32>,
    }
    impl EventAssets for Stands {
        fn map_stand_position(
            &mut self,
            _: u32,
            index: u32,
        ) -> io::Result<Option<crate::trigger_entry::StandPose>> {
            self.reads.push(index);
            Ok(Some(crate::trigger_entry::StandPose {
                authored: [0.0; 3],
                rotation: [0.0, if index == 251 { 0.5 } else { 1.0 }, 0.0],
                empty: index == 251 && self.first_empty,
            }))
        }
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.map.displayed = Some(5);
    let CreateOutcome::Created(player) = world.actors.create(1, 0, None, 0)? else {
        return Err(io::Error::other("player was not created"));
    };
    let mut assets = Stands {
        first_empty: false,
        reads: Vec::new(),
    };
    world.prepare_walked_exit(&mut assets, player, 1)?;
    assert_eq!(assets.reads, vec![251]);
    assert_eq!(
        world
            .actors
            .get(player)
            .map(|actor| actor.rotate.target.yaw),
        Some(0.5 + f32::from_bits(0x4049_0fdb))
    );
    assets.first_empty = true;
    assets.reads.clear();
    world.prepare_walked_exit(&mut assets, player, 1)?;
    assert_eq!(assets.reads, vec![251, 1]);
    assert_eq!(
        world
            .actors
            .get(player)
            .map(|actor| actor.rotate.target.yaw),
        Some(1.0 + f32::from_bits(0x4049_0fdb))
    );
    Ok(())
}

#[test]
fn party_preloads_own_each_slot_and_restore_counted_references() -> io::Result<()> {
    use crate::{checkpoint::WorldState, model_resources::Key};
    struct Files;
    impl EventAssets for Files {
        fn character_file_source_owned(&self) -> bool {
            true
        }
        fn character_file_span(
            &mut self,
            character: u16,
            _: u8,
            _: u16,
        ) -> io::Result<Option<crate::character_files::SourceSpan>> {
            Ok(Some(crate::character_files::SourceSpan {
                disk: character.into(),
                offset: 0,
                length: 64,
            }))
        }
    }
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    let mut wanted = [PartyWeaponPreload::default(); 5];
    wanted[0] = PartyWeaponPreload {
        character: 1,
        weapons: [3001, 3001],
    };
    wanted[1] = PartyWeaponPreload {
        character: 22,
        weapons: [3001, 0],
    };
    let key = Key {
        character: 3001,
        selector: 1,
    };
    let linked = Key {
        selector: 0x1801,
        ..key
    };
    world.replace_field_party_weapon_preloads(&mut Files, wanted)?;
    assert_eq!(world.model_resources.model(key).unwrap().references, 3);
    assert_eq!(
        world.model_resources.animation(linked).unwrap().references,
        3
    );
    let saved = WorldState::capture(&world);
    let digest = world.seeded_digest("preloads".into());
    // Unchanged slot identities add no references; another party member
    // with the same weapon owns an independent reference.
    world.replace_field_party_weapon_preloads(&mut Files, wanted)?;
    assert_eq!(world.model_resources.model(key).unwrap().references, 3);
    wanted[0].character = 23;
    wanted[0].weapons = [3001, 0];
    world.replace_field_party_weapon_preloads(&mut Files, wanted)?;
    assert_eq!(world.model_resources.model(key).unwrap().references, 2);
    assert_eq!(
        world.model_resources.animation(linked).unwrap().references,
        2
    );
    world.clear_field_party_weapon_slot(1);
    assert_eq!(world.model_resources.model(key).unwrap().references, 1);
    assert_eq!(
        world.model_resources.animation(linked).unwrap().references,
        1
    );
    saved.restore(&mut world)?;
    assert_eq!(world.seeded_digest("preloads".into()), digest);
    assert_eq!(world.model_resources.model(key).unwrap().references, 3);
    assert_eq!(
        world.model_resources.animation(linked).unwrap().references,
        3
    );
    for slot in 0..5 {
        world.clear_field_party_weapon_slot(slot);
    }
    assert_eq!(
        world.model_resources.model(key).map_or(0, |m| m.references),
        0
    );
    assert_eq!(
        world
            .model_resources
            .animation(linked)
            .map_or(0, |m| m.references),
        0
    );
    Ok(())
}
