//! Persistent CChrGroundEffect+EC water ripple, distinct from shared smoke0.
use super::*;
use crate::actors::GroundWaterEffectState;

const WATER_CHARACTER: u32 = 4014;

impl World {
    /// The resident LoadAlwaysData row372638 owns MODEL2/animation1402.
    /// Initial field entry admits it outside Run with the other rows
    /// (load_always_data); live effects add ordinary counted references
    /// through PlayCharacterEffect293550.
    pub(super) fn initialize_ground_water_resources(
        &mut self,
        assets: &mut dyn EventAssets,
    ) -> io::Result<()> {
        if !assets.character_file_source_owned() {
            return Ok(());
        }
        use crate::model_resources::{Key, SourceLocator};
        assets.prepare_script_resource_metadata()?;
        assets.prepare_battle_character_models(&[(WATER_CHARACTER as u16, 2)])?;
        let mut locator = SourceLocator {
            assets,
            packing: &self.packing_files,
        };
        if self.model_resources.load_model(
            Key {
                character: WATER_CHARACTER as u16,
                selector: 2,
            },
            0,
            0x8000_0000,
            &mut locator,
        )? < 0
            || self.model_resources.load_animation(
                Key {
                    character: WATER_CHARACTER as u16,
                    selector: 0x1402,
                },
                0x8000_0000,
                false,
                None,
                &mut locator,
            )? < 0
        {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "resident water effect source is absent",
            ));
        }
        Ok(())
    }

    /// Disabled294538 and destructor295D90 both delete the current native
    /// instance and only then restore EC=-1. Failed teardown retains EC.
    pub(super) fn release_ground_water_effect(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        owner: ActorId,
    ) -> io::Result<()> {
        let instance = self
            .actors
            .get(owner)
            .and_then(|actor| actor.ground_water)
            .and_then(|water| water.instance);
        if let Some(instance) = instance {
            if let Some(effect) = self.actors.find(WATER_CHARACTER, u32::from(instance)) {
                self.remove_actor_with_scripts(assets, interpreter, effect)?;
            }
            if let Some(water) = self
                .actors
                .get_mut(owner)
                .and_then(|actor| actor.ground_water.as_mut())
            {
                water.instance = None;
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn ground_water_effects_stage(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<()> {
        self.ground_water_effects_stage_selected(assets, interpreter, None, None)
    }

    /// CharacterRun293C00 follows the native per-actor manager order.
    /// Disabled cleanup precedes the inner slot0/collision/warmup gates.
    /// The outer manager's mode gate and shared warmup belong to its caller.
    pub(super) fn ground_water_effects_stage_selected(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
        only: Option<ActorId>,
        origin: Option<super::ground_effect_audio::GroundEffectOrigin>,
    ) -> io::Result<()> {
        self.collect_stage_actors(only);
        let owners = self.stage_ids.clone();
        for owner in owners {
            let Some(actor) = self.actors.get(owner) else {
                continue;
            };
            let Some(water) = actor.ground_water else {
                continue;
            };
            if !actor.ground_effect_enabled {
                self.release_ground_water_effect(assets, interpreter.as_deref_mut(), owner)?;
                continue;
            }
            if self.map.slots.slots()[0].status == 0x2000
                || self.map.data_map().is_none()
                || !actor.collision_present
                || actor.ground_effect_warmup != 0
            {
                continue;
            }
            let kind = actor.floor.land_normal & 15;
            let group = actor.floor.group;
            let walk = actor.camera_walk;
            let number = actor.number;
            let variant = actor.packed;
            let origin = match origin {
                Some(origin) => origin,
                None => self.ground_effect_origin(assets, owner)?,
            };
            let root_y = origin.position.y;
            let local_yaw = origin.posture.yaw;
            // GroundTypeData372380's only bit3+bit4 rows are14(D9)/15(39).
            let surface = if matches!(kind, 14 | 15) {
                let mut ground = super::fall_ground::PreparedFallGround::new(self, assets)?;
                let height = ground.water_surface_height(group)?;
                ground.commit(self, owner)?;
                height
            } else {
                None
            };
            let Some(surface) = surface.filter(|surface| root_y > *surface) else {
                self.release_ground_water_effect(assets, interpreter.as_deref_mut(), owner)?;
                continue;
            };
            self.update_ground_water_effect(
                assets,
                interpreter.as_deref_mut(),
                owner,
                water,
                [number, variant],
                walk,
                root_y,
                surface,
                local_yaw,
            )?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn update_ground_water_effect(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        owner: ActorId,
        water: GroundWaterEffectState,
        identity: [u32; 2],
        walk: Option<crate::character_display::CharacterWalk>,
        root_y: f32,
        surface: f32,
        yaw: f32,
    ) -> io::Result<()> {
        let (effect, created) = if let Some(instance) = water.instance {
            // A missing instance remains latched until the qualifying
            // condition ends, exactly295724..2C; it is not recreated here.
            let Some(effect) = self.actors.find(WATER_CHARACTER, u32::from(instance)) else {
                return Ok(());
            };
            (effect, false)
        } else {
            let Some(effect) = self.battle_play_character_effect_with_scripts(
                assets,
                interpreter,
                [WATER_CHARACTER, 2, 2, 1],
                [0.0; 3],
                placement::Posture::default(),
                Some([water.scale[0], 1.0, water.scale[2]]),
                -1,
            )?
            else {
                return Ok(());
            };
            let instance = self
                .actors
                .get(effect)
                .ok_or_else(|| io::Error::other("water effect vanished during creation"))?
                .packed as u8;
            if let Some(state) = self
                .actors
                .get_mut(owner)
                .and_then(|actor| actor.ground_water.as_mut())
            {
                state.instance = Some(instance);
            }
            (effect, true)
        };
        if created {
            self.movement_connect_character(effect, 1, identity[0], identity[1]);
            if let Some(actor) = self
                .actors
                .get_mut(effect)
                .filter(|actor| actor.fall.is_some())
            {
                let params = &mut actor.movement.connection_mut().params;
                params.field_152 = 0;
                params.angle_x = 0.0;
                params.angle_y = 0.0;
                params.offset = walk.map_or([0.0, 0.0, 0.0, 1.0], |walk| {
                    [walk.centre_x, (surface - root_y) - 1.0, walk.centre_z, 1.0]
                });
            }
        } else if let Some(actor) = self
            .actors
            .get_mut(effect)
            .filter(|actor| actor.fall.is_some())
        {
            let params = &mut actor.movement.connection_mut().params;
            params.offset[1] = (surface - root_y) - 1.0;
            params.offset[3] = 1.0;
        }
        if let Some(actor) = self.actors.get_mut(effect) {
            let posture = placement::Posture {
                pitch: 0.0,
                yaw,
                roll: 0.0,
            };
            actor.rotate.set_chara_posture(posture);
            //2956CC..E0 writes yaw into both controller quaternions, then
            // applies the existing Rotate+80 offset to the actual root.
            let offset = actor.rotate.offset;
            let quaternion = crate::dynamics::normalize(crate::dynamics::quaternion_multiply(
                crate::dynamics::root_quaternion([0.0, yaw, 0.0]),
                crate::dynamics::root_quaternion([offset.pitch, offset.yaw, offset.roll]),
            ));
            actor.set_local_posture(
                placement::Placement::from_matrix(&crate::dynamics::quaternion_rows(
                    quaternion, [0.0; 3],
                ))
                .posture,
            );
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/ground_water_effects.rs"]
mod tests;
