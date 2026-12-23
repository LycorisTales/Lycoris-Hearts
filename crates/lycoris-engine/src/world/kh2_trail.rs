//! Mod feature `kh2-combo`'s weapon trail while Jack's KH2 attacks play.
//!
//! An effect starts when the playing motion's trail window opens and is asked
//! to end when it closes; an ended effect keeps its two points and runs until
//! its parts die. One field per Run, after the Run's poses; the effect steps
//! every second field.
//!
//! The running effects are purely visual: clones keep them, snapshots and
//! digests leave them out, so a restored state starts without trails.
use super::super::{EventAssets, World};
use crate::{
    actors::ActorId,
    animation_driver::TRACK_NAME_BYTES,
    combat::kh2_trail::{Effect, TrailUse, kh2_effects},
    tail_effects::{TailDraw, TailVertex},
};
use kh2_effects::{DrawRequest, Instance, Scene, TextureRef};
use std::io;

/// Registration of the first trail draw: above every object the game admits.
const DRAW_SERIAL: u64 = 0x7fff_ff00;

#[derive(Debug, Clone)]
struct Running {
    instance: Instance,
    /// The effect it runs, whose textures it draws with.
    effect: Effect,
    /// Asked to end; the next open window starts another effect.
    ended: bool,
}

/// The trail effects running for Jack and their draws.
#[derive(Debug, Clone, Default)]
pub struct Kh2Trails {
    running: Vec<Running>,
    /// The owner and the displayed map the running effects belong to.
    owner: Option<(ActorId, Option<u32>)>,
    draws: Vec<TailDraw>,
}

/// Visual only: never part of the game state's equality.
impl PartialEq for Kh2Trails {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Kh2Trails {
    pub fn draws(&self) -> &[TailDraw] {
        &self.draws
    }

    pub fn retained_bytes(&self) -> usize {
        self.draws
            .iter()
            .map(|draw| std::mem::size_of::<TailDraw>() + draw.retained_bytes())
            .sum()
    }

    fn clear(&mut self) {
        self.running.clear();
        self.owner = None;
        self.draws.clear();
    }
}

/// The node name `Weapon<nn>`, NUL padded.
fn weapon_node(attach: u8) -> [u8; TRACK_NAME_BYTES] {
    let mut name = [0u8; TRACK_NAME_BYTES];
    let text = format!("Weapon{attach:02}");
    name[..text.len()].copy_from_slice(text.as_bytes());
    name
}

/// `matrix · (0, -distance, 0, 1)`.
fn along_blade(matrix: &crate::dynamics::Matrix, distance: f32) -> [f32; 3] {
    [0, 1, 2].map(|row| matrix[row][3] - distance * matrix[row][1])
}

/// The GS ALPHA setting's slot in the transparent alpha table.
fn transparent_mode(alpha: u64) -> Option<u8> {
    const TABLE: [u8; 11] = [
        0x00, 0x48, 0x44, 0x42, 0x49, 0x46, 0x09, 0x06, 0x54, 0x58, 0x52,
    ];
    let low = (alpha & 0xff) as u8;
    TABLE
        .iter()
        .skip(1)
        .position(|&entry| entry == low)
        .map(|index| index as u8 + 1)
}

impl World {
    /// The equipped weapon's model and attach node number of character `id`.
    pub(super) fn kh2_trail_weapon(&self, id: ActorId) -> Option<(u16, u8)> {
        let number = self.actors.get(id)?.number;
        let seed = self.session_seed.as_ref()?;
        let person = seed.state.people.get(number)?;
        let items = lycoris_formats::item_parameters::ItemParameters::parse(
            &seed.resources.item_parameters,
            1024,
        )
        .ok()?;
        for entry in person.inventory.entries().filter(|entry| entry.equipped()) {
            let item = items.record(u32::from(entry.item())).ok()?;
            if item.kind() == 1 {
                let bytes = item.bytes();
                let class = ((u16::from_le_bytes([bytes[0x18], bytes[0x19]]) >> 7) & 15) as u8;
                return Some((
                    item.modeling_value(),
                    self.kh2_class_alias(class) * 10 + (bytes[0x1b] >> 6),
                ));
            }
        }
        None
    }

    /// The trail's base and tip on `id`'s blade, in world space, read from
    /// the pose the display shows this Run.
    fn kh2_trail_locus(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        blades: &std::collections::BTreeMap<u16, f32>,
        trail: TrailUse<'_>,
    ) -> io::Result<Option<[[f32; 3]; 2]>> {
        let Some((model, attach)) = self.kh2_trail_weapon(id) else {
            return Ok(None);
        };
        let Some(&tip) = blades.get(&model) else {
            return Ok(None);
        };
        let Some(actor) = self.actors.get(id).filter(|actor| actor.data_attached) else {
            return Ok(None);
        };
        let root = actor.hierarchy_root();
        let Some(graph) = self.attach_graph(assets, id)? else {
            return Ok(None);
        };
        let name = weapon_node(attach);
        let Some(node) = self.attach_graphs[graph]
            .names
            .iter()
            .position(|candidate| *candidate == name)
        else {
            return Ok(None);
        };
        self.attach_graphs[graph].posed_this_run = false;
        self.pose_attach_graph(graph, root)?;
        let Some(skeleton) = self.attach_graphs[graph].skeleton.as_mut() else {
            return Ok(None);
        };
        if node >= skeleton.nodes() {
            return Ok(None);
        }
        let matrix = skeleton.render_world(node);
        let [near, far] = trail.points(tip);
        let points = [along_blade(&matrix, near), along_blade(&matrix, far)];
        Ok(points
            .iter()
            .flatten()
            .all(|value| value.is_finite())
            .then_some(points))
    }

    /// One Run of the trail: start or end it on the playing motion's window,
    /// feed every running effect this Run's points and run it one field.
    pub(super) fn run_kh2_trails(&mut self, assets: &mut dyn EventAssets) -> io::Result<()> {
        // App pause holds the effects and their last draws.
        if self.in_game_pause.last_mask != 0 {
            return Ok(());
        }
        self.kh2_select_keyblade();
        let data = self.kh2_combo.clone();
        let trail = data.as_deref().and_then(crate::combat::kh2_trail::of);
        let owner = self
            .battle
            .plugins
            .keys()
            .copied()
            .find(|&id| self.kh2_combo_owner(id));
        let (Some(trail), Some(id)) = (trail, owner) else {
            self.tails.kh2.clear();
            return Ok(());
        };
        // The equipped Keyblade's own trail, else the default weapon's.
        let chosen = trail.for_keyblade(self.kh2_keyblade_item());
        let Some(effect) = chosen.effect else {
            self.tails.kh2.clear();
            return Ok(());
        };
        let key = (id, self.map.displayed);
        if self.tails.kh2.owner != Some(key) {
            self.tails.kh2.clear();
            self.tails.kh2.owner = Some(key);
        }
        // The window of the tick the combo processed this Run.
        let open = self
            .battle
            .plugins
            .get(&id)
            .and_then(|plugin| plugin.kh2_combo.as_ref())
            .is_some_and(|state| {
                if state.defend != 0 {
                    state.defend_tick > 0 && trail.defense_open(state.defend, state.defend_tick - 1)
                } else {
                    state.tick > 0
                        && state
                            .motion
                            .is_some_and(|motion| trail.open(usize::from(motion), state.tick - 1))
                }
            });
        let trails = &mut self.tails.kh2;
        if open {
            if !trails.running.iter().any(|running| !running.ended)
                && let Some(instance) = effect.start()
            {
                trails.running.push(Running {
                    instance,
                    effect: effect.clone(),
                    ended: false,
                });
            }
        } else {
            for running in trails.running.iter_mut().filter(|running| !running.ended) {
                running.instance.end();
                running.ended = true;
            }
        }
        if self.tails.kh2.running.is_empty() {
            self.tails.kh2.draws.clear();
            return Ok(());
        }
        let locus = self.kh2_trail_locus(assets, id, &trail.blades, chosen)?;
        let halted = self
            .actors
            .get(id)
            .is_some_and(|actor| actor.halt_mask != 0);
        // The trail leaves the picture while its owner has no model or is
        // hidden; it keeps running.
        let hidden = self
            .actors
            .get(id)
            .is_none_or(|actor| !actor.data_attached || actor.render.no_render);
        let trails = &mut self.tails.kh2;
        // Draws land in world space; the scene's camera projects them.
        let scene = Scene::default();
        trails.running.retain_mut(|running| {
            let fx = &mut running.instance;
            fx.stopped = halted;
            match locus {
                Some([base, tip]) => fx.set_locus(base, tip),
                None => fx.clear_locus(),
            }
            fx.set_scene(&scene);
            !fx.run_fields(super::kh2_casters::FIELDS_PER_RUN, true)
        });
        let mut draws = Vec::new();
        for running in trails.running.iter().filter(|_| !hidden) {
            for request in running.instance.draws() {
                if let DrawRequest::Model(model) = request {
                    let Some(mode) = transparent_mode(model.alpha.alpha) else {
                        continue;
                    };
                    for group in &model.groups {
                        let texture = match group.texture {
                            None => None,
                            Some(TextureRef::Own(index)) => match running.effect.texture(index) {
                                Some(texture) => Some(texture.clone()),
                                None => continue,
                            },
                            Some(_) => continue,
                        };
                        if group.vertices.is_empty() {
                            continue;
                        }
                        let vertices: Vec<TailVertex> = group
                            .vertices
                            .iter()
                            .map(|vertex| TailVertex {
                                position: vertex.position,
                                uv: vertex.uv,
                                rgba: vertex.rgba,
                            })
                            .collect();
                        let count = vertices.len() as f32;
                        let centre = vertices.iter().fold([0.0f32; 3], |sum, vertex| {
                            [0, 1, 2].map(|axis| sum[axis] + vertex.position[axis] / count)
                        });
                        let radius = vertices
                            .iter()
                            .map(|vertex| {
                                (0..3)
                                    .map(|axis| (vertex.position[axis] - centre[axis]).powi(2))
                                    .sum::<f32>()
                                    .sqrt()
                            })
                            .fold(1.0f32, f32::max);
                        let index = draws.len() as u64;
                        draws.push(TailDraw {
                            owner: id,
                            serial: DRAW_SERIAL + index.min(0xff),
                            id: u16::MAX,
                            vertices,
                            texture,
                            transparent_mode: mode,
                            fog: false,
                            forced_transparent: false,
                            alpha: 1.0,
                            sphere: [centre[0], centre[1], centre[2], radius],
                            depth_always: false,
                            depth_write: false,
                            // Effect draws mask the frame's alpha byte.
                            alpha_masked: true,
                            samples: Vec::new(),
                            drawing_frame: false,
                        });
                    }
                }
            }
        }
        trails.draws = draws;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(&weapon_node(10)[..9], b"Weapon10\0");
        assert_eq!(transparent_mode(0x48), Some(1));
        assert_eq!(transparent_mode(0x80_0000_0044), Some(2));
        assert_eq!(transparent_mode(0x88), None);
        let mut m = crate::dynamics::IDENTITY;
        m[0][3] = 5.0;
        m[1][1] = 2.0;
        assert_eq!(along_blade(&m, 10.0), [5.0, -20.0, 0.0]);
    }
}
