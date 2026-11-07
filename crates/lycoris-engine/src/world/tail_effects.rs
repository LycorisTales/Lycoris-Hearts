//! CChrEffectManager / CTailEffectObjectRadi production owner (USA).
use super::{EventAssets, World};
use crate::{
    actors::ActorId,
    commands::{
        actor_requests::{ChrEffect, ChrEffectKind},
        actor_semantics::NodeName,
    },
    tail_effects::{
        TailAnchor, TailDraw, TailFrame, TailLimits, TailParameters, TailSettings, TailStore,
        TextureRegistry,
    },
};
use std::collections::BTreeMap;
use std::io;

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TailRuntime {
    pub effects: TailStore,
    pub textures: TextureRegistry,
    /// Tail task identity -> the shared native object-manager admission key.
    pub registrations: BTreeMap<u64, u64>,
    pub draws: Vec<TailDraw>,
    /// CMosaicEffectRadi objects in creation order, and their drawables.
    pub mosaics: Vec<crate::tail_effects::CharacterMosaic>,
    pub mosaic_draws: Vec<crate::tail_effects::MosaicDraw>,
}
impl TailRuntime {
    pub fn retained_bytes(&self) -> usize {
        self.mosaics.capacity() * std::mem::size_of::<crate::tail_effects::CharacterMosaic>()
            + self.mosaic_draws.capacity() * std::mem::size_of::<crate::tail_effects::MosaicDraw>()
            + self.effects.retained_bytes()
            + self.textures.retained_bytes()
            + self.registrations.len() * (std::mem::size_of::<(u64, u64)>() + 32)
            + self.draws.capacity() * std::mem::size_of::<TailDraw>()
            + self
                .draws
                .iter()
                .map(TailDraw::retained_bytes)
                .sum::<usize>()
    }
    pub fn is_pristine(&self) -> bool {
        self.effects.effects().is_empty()
            && self.textures.is_empty()
            && self.registrations.is_empty()
            && self.draws.is_empty()
            && self.mosaics.is_empty()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        self.effects.fold_digest(fold);
        self.textures.fold_digest(fold);
        fold(self.registrations.len() as u32);
        for (effect, registration) in &self.registrations {
            fold(*effect as u32);
            fold((*effect >> 32) as u32);
            fold(*registration as u32);
            fold((*registration >> 32) as u32);
        }
        fold(self.draws.len() as u32);
        for draw in &self.draws {
            draw.fold_digest(fold);
        }
        fold(self.mosaics.len() as u32);
        for mosaic in &self.mosaics {
            mosaic.fold_digest(fold);
        }
    }
}
fn unsupported(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, reason)
}

impl World {
    /// Source layouts do not register textures until CreateTree attaches the
    /// model's actual SPF/particle handlers (230174 / 2026B8).
    pub(super) fn tail_model_attached(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
    ) -> io::Result<()> {
        let Some(actor) = self.actors.get(id) else {
            return Ok(());
        };
        let layout = if let Some(disk) = actor.file {
            assets.actor_texture_database_layout(disk.disk, actor.modelling_selector)?
        } else {
            None
        };
        self.tails.textures.attach(id, layout.as_deref())?;
        // SettingCharacter281990..2819D4 creates the qualified ground class
        // and enables its F0 bit0 after source model admission. The separate
        // clone callback leaves its ground-class slot empty.
        if let Some(actor) = self.actors.get_mut(id).filter(|actor| {
            actor.data_attached
                && actor.clone_of.is_none()
                && actor.attributes.is_some_and(|facts| facts.ground_effect)
        }) {
            actor.ground_effect_enabled = true;
            actor.ground_water.get_or_insert_with(|| {
                crate::actors::GroundWaterEffectState::new(
                    actor
                        .collision_present
                        .then_some(actor.camera_walk)
                        .flatten(),
                )
            });
        }
        Ok(())
    }
    /// CharacterDetach293CE0 mask1 and CharacterRelease293C60 both destroy
    /// every ordinary effect in the character's group.
    pub(super) fn release_tail_effects(&mut self, id: ActorId) {
        self.tails.effects.release(id);
        self.reconcile_tail_registrations();
        self.tails.textures.release(id);
        self.tails.draws.retain(|draw| draw.owner != id);
        self.tails.mosaics.retain(|mosaic| mosaic.owner != id);
        self.tails.mosaic_draws.retain(|draw| draw.owner != id);
    }
    fn reconcile_tail_registrations(&mut self) {
        let serials = self
            .tails
            .effects
            .effects()
            .iter()
            .map(|effect| effect.serial)
            .collect::<Vec<_>>();
        self.tails
            .registrations
            .retain(|serial, _| serials.contains(serial));
        self.tails.textures.retain_tails(&serials);
    }
    fn tail_anchor(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        name: &NodeName,
    ) -> io::Result<Option<TailAnchor>> {
        let Some(actor) = self.actors.get(id) else {
            return Ok(None);
        };
        // Command37 2CF058..2CF080: a NULL name is CCharacter+5C, which
        // exists before AttachData as a lone object; a name needs the
        // handler (+0x58) for SearchName.
        if !actor.data_attached {
            return Ok(matches!(name, NodeName::None).then_some(TailAnchor::LONE_ROOT));
        }
        crate::animation_driver::AnimationDriver::prepare_colour_model(
            &mut self.actors,
            assets,
            id,
        )?;
        let Some(model) = self
            .actors
            .get(id)
            .and_then(|actor| actor.animation.colours.as_ref())
        else {
            return Err(unsupported(
                "tail anchor model has no prepared hierarchy identity",
            ));
        };
        // A NULL name selects CCharacter+5C (2CF064). CreateObject312F38
        // binds that pointer to the first category3/type0 hierarchy object.
        // Named SearchName preserves the first match and never falls back.
        let source = model
            .layout
            .nodes
            .iter()
            .enumerate()
            .find(|(_, node)| match name {
                NodeName::None => matches!(
                    node.destination,
                    crate::animation_colour::ColourDestination::Unqualified {
                        category: 3,
                        node_type: 0
                    }
                ),
                NodeName::Inline(name) | NodeName::Default(name) => {
                    crate::movement::connect::native_name(node.name)
                        == crate::movement::connect::native_name(*name)
                }
            });
        let Some((node, source)) = source else {
            // CCharacter+5C (2CF064) is never NULL: with no category3/type0
            // node, CreateObject 312F38 never took handler+0xB0, so +5C is
            // the lone object outside the model.
            return Ok(matches!(name, NodeName::None).then_some(TailAnchor::LONE_ROOT));
        };
        let anchor = TailAnchor {
            object: source.object,
            node: node as u32,
            name: source.name,
        };
        Ok(Some(anchor))
    }
    fn tail_frame(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        anchors: [TailAnchor; 2],
    ) -> io::Result<TailFrame> {
        let actor = self
            .actors
            .get(id)
            .ok_or_else(|| io::Error::other("tail owner was retired before its group"))?;
        // Tail Run reads the retained hierarchy matrix (+5C/+20), including
        // its unchanged value while the display manager is halted/hidden.
        let root_matrix = actor.hierarchy_root();
        let root = [root_matrix[0][3], root_matrix[1][3], root_matrix[2][3]];
        let halted = actor.halt_mask != 0;
        let model_present = actor.data_attached;
        let owner_no_render = actor.render.no_render;
        let model = actor
            .animation
            .colours
            .as_ref()
            .ok_or_else(|| unsupported("tail live hierarchy owner is unavailable"))?;
        for anchor in anchors {
            if !anchor.is_lone_root()
                && model
                    .layout
                    .nodes
                    .get(anchor.node as usize)
                    .is_none_or(|node| node.object != anchor.object)
            {
                return Err(unsupported(
                    "tail hierarchy was replaced without group teardown",
                ));
            }
        }
        // LoadSpf/Hierarchy map SSF attributes8 to object+6C bit20. The
        // similarly numbered raw attribute20 maps to object100, not this gate.
        // Run 2EA3DC..2EA3F8 reads the lone +5C's own +6C/+200 the same way.
        let visibility = if anchors[0].is_lone_root() {
            if actor.root_draw_flags_6c & 0x20 != 0 {
                actor.root_visibility_200
            } else {
                0.0
            }
        } else if model.layout.nodes[anchors[0].node as usize].render_flags & 8 != 0 {
            actor
                .animation
                .applied
                .object_visibility(model, anchors[0].node)?
                .ok_or_else(|| unsupported("tail anchor visibility field is unqualified"))?
        } else {
            0.0
        };
        let graph = self
            .attach_graph(assets, id)?
            .ok_or_else(|| unsupported("tail anchor hierarchy has no qualified posed matrix"))?;
        // Other character readers may have posed this graph from current
        // placement earlier in Run. Tail binds object pointers/ordinals and
        // observes the actual retained display root at its own level9 stage.
        self.attach_graphs[graph].posed_this_run = false;
        self.pose_attach_graph(graph, root_matrix)?;
        let skeleton = self.attach_graphs[graph]
            .skeleton
            .as_mut()
            .ok_or_else(|| unsupported("tail bound hierarchy is no longer present"))?;
        let mut points = [[0.0; 3]; 2];
        for (point, anchor) in points.iter_mut().zip(anchors) {
            // AddNextPoint 314D10..314D78: MakeMatrix, then +9C/+AC/+BC. The
            // lone +5C has no parent, so that is its own +20.
            if anchor.is_lone_root() {
                *point = root;
                continue;
            }
            let node = usize::try_from(anchor.node).map_err(io::Error::other)?;
            if node >= skeleton.nodes() {
                return Err(unsupported(
                    "tail bound hierarchy node is no longer present",
                ));
            }
            let matrix = skeleton.render_world(node);
            *point = [matrix[0][3], matrix[1][3], matrix[2][3]];
        }
        if !root
            .iter()
            .chain(points.iter().flatten())
            .chain(std::iter::once(&visibility))
            .all(|value| value.is_finite())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "tail source pose is nonfinite",
            ));
        }
        Ok(TailFrame {
            root,
            points,
            visibility,
            halted,
            model_present,
            owner_no_render,
        })
    }
    pub(super) fn apply_character_effects(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        actions: &[ChrEffect],
    ) -> io::Result<bool> {
        if self.actors.get(id).is_none() {
            return Ok(false);
        }
        for action in actions {
            match action {
                ChrEffect::CreateTail {
                    id: effect_id,
                    nodes,
                    param,
                } => {
                    // Command37 checks each NULL result immediately (2CF090),
                    // before the equal-pointer allocation refusal at2EA6F0.
                    // A named node SearchName misses returns -1 (2CF09C), and a
                    // NULL CreateTailObject returns 0 (2CF1A0); neither applies
                    // the settings that follow.
                    // CCharacter+5C (2CF064) is never NULL: before AttachData,
                    // or with no category3/type0 node, it is the lone object
                    // TailAnchor::LONE_ROOT. Only a name can miss.
                    let mut anchors = [None; 2];
                    for (anchor, name) in anchors.iter_mut().zip(nodes) {
                        *anchor = self.tail_anchor(assets, id, name)?;
                        if anchor.is_none() {
                            return Ok(false);
                        }
                    }
                    let [Some(first), Some(second)] = anchors else {
                        return Ok(false);
                    };
                    // One object at both ends (the lone +5C twice included):
                    // CreateTailObject 2EA6E4 returns NULL, so Command37
                    // returns 0 (2CF1A0) without the settings.
                    if first.object == second.object {
                        return Ok(false);
                    }
                    let anchors = [first, second];
                    let frame = self.tail_frame(assets, id, anchors)?;
                    let texture = param
                        .extra
                        .map(|name| self.tails.textures.search([name.0, name.1]))
                        .transpose()?
                        .flatten();
                    // Preflight both native admission owners before publishing
                    // the new ring. A failed texture/registration allocation
                    // must not leave a half-created character effect.
                    let serial = self.tails.effects.next_creation_serial();
                    let mut textures = self.tails.textures.clone();
                    textures.attach_tail(serial, texture.as_ref())?;
                    let mut registrations = self.object_registration.clone();
                    let registration = registrations.allocate()?;
                    let created = self.tails.effects.create(
                        id,
                        *effect_id,
                        anchors,
                        TailParameters {
                            width: u8::try_from(param.width).map_err(io::Error::other)?,
                            subdivisions: u8::try_from(param.length).map_err(io::Error::other)?,
                            colour: [param.colour_a, param.colour_b],
                            transparent_mode: param.kind,
                        },
                        texture,
                        frame,
                        TailLimits::default(),
                    )?;
                    if !created {
                        return Ok(false);
                    }
                    // MakeSpf314B88 admits its real SPF object after the
                    // direct packet's texture handler has been attached.
                    self.tails.textures = textures;
                    self.object_registration = registrations;
                    self.tails.registrations.insert(serial, registration);
                }
                ChrEffect::Delete {
                    kind: ChrEffectKind::Tail,
                    id: effect_id,
                } => {
                    self.tails.effects.delete(id, *effect_id);
                    self.reconcile_tail_registrations();
                    self.tails
                        .draws
                        .retain(|draw| draw.owner != id || draw.id != *effect_id);
                }
                ChrEffect::ClearTailPoints { id: effect_id } => {
                    let effects = self
                        .tails
                        .effects
                        .effects()
                        .iter()
                        .filter(|effect| effect.owner == id && effect.id == *effect_id)
                        .map(|effect| (effect.serial, effect.anchors))
                        .collect::<Vec<_>>();
                    for (serial, anchors) in effects {
                        let frame = self.tail_frame(assets, id, anchors)?;
                        if let Some(effect) = self
                            .tails
                            .effects
                            .effects_mut()
                            .iter_mut()
                            .find(|effect| effect.serial == serial)
                        {
                            effect.clear(frame);
                        }
                    }
                }
                ChrEffect::TailSettings {
                    id: effect_id,
                    settings,
                } => self.tails.effects.set_settings(
                    id,
                    *effect_id,
                    TailSettings {
                        delete_when_invisible: settings.enabled,
                        fog: settings.virtual_9c,
                        forced_transparent: settings.no_draw,
                    },
                ),
                ChrEffect::SetSecondRecordFlag { value } => {
                    // Command37/FF does not allocate a ground record.
                    if let Some(actor) = self.actors.get_mut(id).filter(|actor| {
                        actor.data_attached
                            && actor.clone_of.is_none()
                            && actor.attributes.is_some_and(|facts| facts.ground_effect)
                    }) {
                        actor.ground_effect_enabled = *value;
                    }
                }
                // Command37 2CF4D0..2CF560: SearchName (CCharacter+5C for a
                // NULL name); a missing node returns -1 before allocation.
                ChrEffect::CreateMosaic {
                    id: effect_id,
                    name,
                    level: shape,
                } => {
                    // Both refusals return before the settings (2CF510 / 2CF550).
                    let Some(anchor) = self.tail_anchor(assets, id, name)? else {
                        return Ok(false);
                    };
                    // InitObject 306610 refuses any shape but 0 and 1.
                    if *shape > 1 {
                        return Ok(false);
                    }
                    let registration = self.object_registration.allocate()?;
                    let mut mosaic = crate::tail_effects::CharacterMosaic::new(
                        id,
                        *effect_id,
                        anchor.name,
                        *shape,
                        registration,
                    );
                    mosaic.lone_root = anchor.is_lone_root();
                    self.tails.mosaics.push(mosaic);
                }
                // 2CF618..2CF758: every mosaic of this id in the group.
                ChrEffect::MosaicSettings {
                    id: effect_id,
                    settings,
                } => {
                    for mosaic in self
                        .tails
                        .mosaics
                        .iter_mut()
                        .filter(|mosaic| mosaic.owner == id && mosaic.id == *effect_id)
                    {
                        if let Some(distance) = settings.field_27c {
                            mosaic.distance = distance;
                        }
                        if let Some(width) = settings.field_26c {
                            mosaic.half[0] = width;
                        }
                        if let Some(height) = settings.field_270 {
                            mosaic.half[1] = height;
                        }
                        if let Some(level) = settings.level {
                            mosaic.set_level(level);
                        }
                    }
                }
                ChrEffect::Delete {
                    kind: ChrEffectKind::Mosaic,
                    id: effect_id,
                } => {
                    self.tails
                        .mosaics
                        .retain(|mosaic| mosaic.owner != id || mosaic.id != *effect_id);
                    self.tails
                        .mosaic_draws
                        .retain(|draw| draw.owner != id || draw.id != *effect_id);
                }
            }
        }
        Ok(true)
    }
    /// Independent CTailEffectObjectRadi task, default level9 (2EA0D0).
    /// App pause leaves both ring and draw admission untouched.
    pub(crate) fn run_character_tails(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        let paused = self.in_game_pause.last_mask != 0;
        if !paused {
            let requests = self
                .tails
                .effects
                .effects()
                .iter()
                .map(|effect| (effect.serial, effect.owner, effect.anchors))
                .collect::<Vec<_>>();
            let mut frames = Vec::with_capacity(requests.len());
            for (serial, owner, anchors) in requests {
                frames.push((serial, self.tail_frame(assets, owner, anchors)?));
            }
            for (serial, frame) in frames {
                if let Some(effect) = self
                    .tails
                    .effects
                    .effects_mut()
                    .iter_mut()
                    .find(|effect| effect.serial == serial)
                    && effect.run(frame, false)
                {
                    self.tails.effects.remove_serial(serial);
                }
            }
        }
        self.run_character_mosaics(assets)?;
        // ApplyModifier is a Draw-preparation owner, independent of the
        // camera. Freeze keeps the last point ring and native mesh intact.
        self.reconcile_tail_registrations();
        let mut draws = self
            .tails
            .effects
            .effects_mut()
            .iter_mut()
            .filter_map(|effect| effect.draw())
            .collect::<Vec<_>>();
        for draw in &mut draws {
            draw.serial = *self.tails.registrations.get(&draw.serial).ok_or_else(|| {
                io::Error::other("native tail draw has no retained object admission")
            })?;
        }
        self.tails.draws = draws;
        Ok(())
    }
}

impl World {
    /// CMosaicFilter::Run 3063C0: with an anchor object, place the filter at
    /// `node + normalize(eye - node) * distance`; then count +0x275 down and
    /// clear the hide flag at zero. The base Run follows (CFrameFilter).
    fn run_character_mosaics(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        let eye = self.camera_system.frame.as_ref().map(|frame| frame.eye);
        for index in 0..self.tails.mosaics.len() {
            let mosaic = self.tails.mosaics[index];
            // The lone CCharacter+5C has no parent: its world translation is
            // its own +20, the retained hierarchy root the tail Run reads.
            // Without a model SetCharaPosition 28AE28 still sets +5C to the
            // character position.
            let node = if mosaic.lone_root {
                self.actors.get(mosaic.owner).map(|actor| {
                    if actor.data_attached {
                        actor.hierarchy_root()
                    } else {
                        let mut matrix = crate::dynamics::IDENTITY;
                        matrix[0][3] = actor.placement.position.x;
                        matrix[1][3] = actor.placement.position.y;
                        matrix[2][3] = actor.placement.position.z;
                        matrix
                    }
                })
            } else {
                self.actor_node_matrix(assets, mosaic.owner, &mosaic.node)?
            };
            if let (Some(node), Some(eye)) = (node, eye) {
                let origin = [node[0][3], node[1][3], node[2][3]];
                let delta: [f32; 3] = std::array::from_fn(|axis| eye[axis] - origin[axis]);
                let length =
                    (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
                let direction = if length == 0.0 {
                    [0.0; 3]
                } else {
                    delta.map(|value| value / length)
                };
                self.tails.mosaics[index].position = Some(std::array::from_fn(|axis| {
                    origin[axis] + direction[axis] * mosaic.distance
                }));
            }
            let mosaic = &mut self.tails.mosaics[index];
            mosaic.warmup = mosaic.warmup.saturating_sub(1);
        }
        self.tails.mosaic_draws = self
            .tails
            .mosaics
            .iter()
            .filter_map(crate::tail_effects::CharacterMosaic::draw)
            .collect();
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/tail_effects.rs"]
mod tests;
