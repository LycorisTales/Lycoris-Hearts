//! USA296DD0/297280/297460/297590 equipment manager bridge.
use super::equipment_run::EquipmentRunContext;
use super::*;
use crate::equipment_element::{
    EquipmentModelOwner, EquipmentRemovalOwner, EquipmentResourceOwner,
};
use crate::equipment_list::EquipmentDisplay;
use crate::model_resources::{Key, SourceLocator};

struct ReleaseContext<'a> {
    world: &'a mut World,
    assets: &'a mut dyn EventAssets,
    interpreter: Option<&'a mut crate::interpreter::Interpreter>,
    released: Vec<ActorId>,
}
impl EquipmentRemovalOwner<ActorId> for ReleaseContext<'_> {
    type FadeContext = ActorId;
    fn take_released_characters(&mut self) -> Vec<ActorId> {
        std::mem::take(&mut self.released)
    }
    fn prepare_fade(&mut self, id: &ActorId) -> io::Result<Option<ActorId>> {
        self.world.equipment_fade_prepare(*id)
    }
    fn play_fade(&mut self, id: &ActorId, duration: f32) -> io::Result<()> {
        self.world.equipment_fade_play(*id, duration, 1.0, 0.0)
    }
    fn queue_delete(&mut self, id: &ActorId, _: &ActorId) -> io::Result<()> {
        self.world.equipment_fade_append_delete(*id)
    }
    fn delete_immediately(&mut self, id: &ActorId) -> io::Result<()> {
        self.released
            .extend(self.world.actors.clone_deletion_order(*id));
        if self.world.remove_actor_with_scripts(
            self.assets,
            self.interpreter.as_deref_mut(),
            *id,
        )? {
            self.world.stats.actors_removed = self.world.stats.actors_removed.saturating_add(1);
        }
        Ok(())
    }
}
impl EquipmentResourceOwner<ActorId> for ReleaseContext<'_> {
    fn release_model(&mut self, number: u16) -> io::Result<()> {
        self.world.model_resources.release_model(
            Key {
                character: number,
                selector: 1,
            },
            1,
        );
        Ok(())
    }
    fn release_animation(&mut self, number: u16) -> io::Result<()> {
        self.world.model_resources.release_animation(
            Key {
                character: number,
                selector: 0x1801,
            },
            1,
        );
        Ok(())
    }
}
impl EquipmentRemovalOwner<ActorId> for EquipmentRunContext<'_> {
    type FadeContext = ActorId;
    fn take_released_characters(&mut self) -> Vec<ActorId> {
        std::mem::take(&mut self.released)
    }
    fn prepare_fade(&mut self, id: &ActorId) -> io::Result<Option<ActorId>> {
        self.world.equipment_fade_prepare(*id)
    }
    fn play_fade(&mut self, id: &ActorId, duration: f32) -> io::Result<()> {
        self.world.equipment_fade_play(*id, duration, 1.0, 0.0)
    }
    fn queue_delete(&mut self, id: &ActorId, _: &ActorId) -> io::Result<()> {
        self.world.equipment_fade_append_delete(*id)
    }
    fn delete_immediately(&mut self, id: &ActorId) -> io::Result<()> {
        self.released
            .extend(self.world.actors.clone_deletion_order(*id));
        if self.world.remove_actor_with_scripts(
            self.assets,
            self.interpreter.as_deref_mut(),
            *id,
        )? {
            self.world.stats.actors_removed = self.world.stats.actors_removed.saturating_add(1);
        }
        Ok(())
    }
}
impl EquipmentResourceOwner<ActorId> for EquipmentRunContext<'_> {
    fn release_model(&mut self, number: u16) -> io::Result<()> {
        self.world.model_resources.release_model(
            Key {
                character: number,
                selector: 1,
            },
            1,
        );
        Ok(())
    }
    fn release_animation(&mut self, number: u16) -> io::Result<()> {
        self.world.model_resources.release_animation(
            Key {
                character: number,
                selector: 0x1801,
            },
            1,
        );
        Ok(())
    }
}
impl EquipmentModelOwner<ActorId> for EquipmentRunContext<'_> {
    fn request_data(&mut self, number: u16) -> io::Result<()> {
        if !self.assets.character_file_source_owned() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "equipment shared model source is unowned",
            ));
        }
        let mut locator = SourceLocator {
            assets: self.assets,
            packing: &self.world.packing_files,
        };
        self.world.model_resources.load_model(
            Key {
                character: number,
                selector: 1,
            },
            0,
            1,
            &mut locator,
        )?;
        Ok(())
    }
    fn empty_variant(&mut self, number: u16) -> io::Result<u32> {
        self.world.actors.empty_variant(u32::from(number), 0, 255)
    }
    fn create_character(&mut self, number: u16, packed: u32) -> io::Result<Option<ActorId>> {
        let entity = u32::from(number);
        let file = placement::character_file(entity, self.world.build);
        match self
            .world
            .actors
            .create(entity, packed, file, self.world.tick)?
        {
            CreateOutcome::Created(id) => {
                self.world.equipment_character_created(id)?;
                self.world.stats.actors_created = self.world.stats.actors_created.saturating_add(1);
                self.world.emit(SessionEvent::PackageNeeded {
                    tick: self.world.tick,
                    actor: id,
                    entity,
                    disk: file.map(|f| f.disk),
                });
                Ok(Some(id))
            }
            CreateOutcome::Existing(id) => Ok(Some(id)),
            CreateOutcome::InvalidNumber | CreateOutcome::Full => Ok(None),
        }
    }
    fn load_character(&mut self, id: &ActorId) -> io::Result<()> {
        self.world.load_shared_actor_model_with_scripts(
            self.assets,
            self.interpreter.as_deref_mut(),
            *id,
            1,
            0,
            false,
        )?;
        Ok(())
    }
}
impl World {
    pub(super) fn equipment_character_created(&mut self, id: ActorId) -> io::Result<()> {
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| io::Error::other("equipment creation has no actor"))?;
        self.equipment_lists
            .character_created(usize::from(id.index), actor.number)
    }
    fn equipment_selection(&self, id: ActorId) -> io::Result<Vec<u16>> {
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| io::Error::other("equipment owner disappeared"))?;
        if actor.number >= 305 || actor.packed != 0 {
            return Ok(Vec::new());
        }
        let person = self
            .session_seed
            .as_ref()
            .and_then(|s| s.state.people.get(actor.number));
        Ok(person
            .map(|p| {
                p.inventory
                    .entries()
                    .filter(|e| e.equipped())
                    .map(crate::inventory::ItemInfo::item)
                    .collect()
            })
            .unwrap_or_default())
    }
    fn equipment_detach_owned(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
        mode: u32,
    ) -> io::Result<()> {
        if mode & 1 == 0 {
            return Ok(());
        }
        let Some(actor) = self.actors.get(id) else {
            return Ok(());
        };
        let ordinary = actor.number < 305 && actor.packed == 0;
        let equipped = self.equipment_selection(id)?;
        let index = usize::from(id.index);
        let fade = f32::from_bits(self.equipment_lists.delete_fade_bits);
        if let Some(mut list) = self.equipment_lists.take(index)? {
            let mut owner = ReleaseContext {
                world: self,
                assets,
                interpreter: interpreter.as_deref_mut(),
                released: Vec::new(),
            };
            let result: io::Result<()> = (|| {
                if ordinary {
                    for item in equipped {
                        list.remove_matching(Some(item), fade, &mut owner)?;
                    }
                } else {
                    list.remove_matching(None, fade, &mut owner)?;
                }
                Ok(())
            })();
            self.equipment_lists.put(index, list);
            result?;
        }
        self.equipment_lists.release_external(&id);
        Ok(())
    }
    pub(super) fn equipment_character_detached(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        mode: u32,
    ) -> io::Result<()> {
        self.equipment_character_detached_with_scripts(assets, None, id, mode)
    }
    pub(super) fn equipment_character_detached_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
        mode: u32,
    ) -> io::Result<()> {
        self.equipment_detach_owned(assets, interpreter, id, mode)?;
        if mode & 1 != 0 {
            self.equipment_fade_detach(id)?;
        }
        self.battle_visual_character_detached(id, mode);
        Ok(())
    }
    pub(super) fn equipment_character_released(&mut self, id: ActorId) -> io::Result<()> {
        self.equipment_character_released_with_scripts(&mut NoAssets, None, id)
    }
    pub(super) fn equipment_character_released_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
    ) -> io::Result<()> {
        self.equipment_detach_owned(assets, interpreter.as_deref_mut(), id, u32::MAX)?;
        // Detach callbacks2800/3000 precede release callbacks2000/2800/3000.
        self.equipment_fade_detach(id)?;
        self.equipment_fades.life.release(id)?;
        let index = usize::from(id.index);
        let fade = f32::from_bits(self.equipment_lists.delete_fade_bits);
        if let Some(mut list) = self.equipment_lists.take(index)? {
            let result = list.release(
                fade,
                &mut ReleaseContext {
                    world: self,
                    assets,
                    interpreter: interpreter.as_deref_mut(),
                    released: Vec::new(),
                },
            );
            if result.is_err() {
                self.equipment_lists.put(index, list);
            } else {
                self.equipment_lists.finish_release(index);
            }
            result?;
        }
        Ok(())
    }
    pub(super) fn equipment_character_attached(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        mode: u32,
    ) -> io::Result<()> {
        self.equipment_character_attached_with_scripts(assets, None, id, mode)
    }

    pub(super) fn equipment_character_attached_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
        mode: u32,
    ) -> io::Result<()> {
        if mode & 1 != 0 {
            self.run_equipment_list_with_scripts(assets, interpreter.as_deref_mut(), id)?;
        }
        Ok(())
    }
    pub(super) fn run_equipment_list(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        self.run_equipment_list_with_scripts(assets, None, id)
    }

    pub(super) fn run_equipment_list_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
    ) -> io::Result<()> {
        let Some(actor) = self.actors.get(id) else {
            return Ok(());
        };
        let identity = crate::character_lookup::CharacterIdentity {
            number: actor.number,
            packed: actor.packed,
        };
        let equipped = self.equipment_selection(id)?;
        let index = usize::from(id.index);
        let fade = f32::from_bits(self.equipment_lists.attach_fade_bits);
        let delete_fade = f32::from_bits(self.equipment_lists.delete_fade_bits);
        if let Some(mut list) = self.equipment_lists.take(index)? {
            let result = list.run_with_fades(
                &id,
                identity,
                delete_fade,
                fade,
                |item| Ok(equipped.contains(&item)),
                &mut EquipmentRunContext {
                    world: self,
                    assets,
                    interpreter: interpreter.as_deref_mut(),
                    released: Vec::new(),
                },
            );
            self.equipment_lists.put(index, list);
            result?;
        }
        Ok(())
    }
    pub(super) fn display_equipment_owned(
        &mut self,
        assets: &mut dyn EventAssets,
        parent: ActorId,
        items: &[u16],
        kind: u8,
        mode: u8,
    ) -> io::Result<()> {
        self.display_equipment_owned_with_scripts(assets, None, parent, items, kind, mode)
    }

    pub(super) fn display_equipment_owned_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        parent: ActorId,
        items: &[u16],
        kind: u8,
        mode: u8,
    ) -> io::Result<()> {
        let Some(seed) = &self.session_seed else {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "equipment parameter table is unowned",
            ));
        };
        let bytes = seed.resources.item_parameters.clone();
        let table = lycoris_formats::item_parameters::ItemParameters::parse(&bytes, 1024)?;
        let number = self
            .actors
            .get(parent)
            .ok_or_else(|| io::Error::other("equipment display parent missing"))?
            .number;
        let index = usize::from(parent.index);
        let fade = f32::from_bits(self.equipment_lists.delete_fade_bits);
        let Some(mut list) = self.equipment_lists.take(index)? else {
            return Ok(());
        };
        let result: io::Result<()> = (|| {
            let mut owner = EquipmentRunContext {
                world: self,
                assets,
                interpreter: interpreter.as_deref_mut(),
                released: Vec::new(),
            };
            for &item in items {
                list.display(
                    EquipmentDisplay {
                        item: i32::from(item),
                        kind: i32::from(kind),
                        mode: u32::from(mode),
                        parent: number,
                        fade_duration: fade,
                    },
                    &table,
                    &mut owner,
                )?;
            }
            // Diagnostics only: authoritative ownership stays in both element slots.
            for e in list.elements() {
                for slot in &e.models {
                    if let Some(id) = slot.character {
                        if let Some(a) = owner.world.actors.get_mut(id) {
                            a.equipment_item = Some(e.item);
                        }
                    }
                }
            }
            Ok(())
        })();
        self.equipment_lists.put(index, list);
        result
    }
}
