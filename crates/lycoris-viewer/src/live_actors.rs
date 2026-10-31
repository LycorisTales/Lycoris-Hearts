use crate::catalog;
use lycoris_assets::transform::NodeMatrices;
use lycoris_formats::{chain, fas, source::AssetSource, ssf};
use lycoris_render::pose::ScenePose;
use serde_json::Value;
use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
};

/// Segment and node budgets, the same the Models browser uses.
const SEGMENT_LIMIT: usize = 65536;

fn other(message: impl ToString) -> io::Error {
    io::Error::other(message.to_string())
}

/// `<stem>.world.json` beside the decoded console frame.
#[must_use]
pub fn world_report_path(frame: &Path, stem: &str) -> Option<PathBuf> {
    Some(frame.parent()?.join(format!("{stem}.world.json")))
}

// ------------------------------------------------------------- the report

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataSlot {
    pub slot: u32,
    /// `packed_set >> 10`.
    pub kind: u32,
    /// `packed_set & 0x3FF`.
    pub member: u32,

    pub packed_set: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RunningBlock {
    /// `+0x00`, `(slot << 24) | index`.
    pub clip_word: u32,
    /// The report's own split of it, cross-checked here.
    pub animation_slot: u32,
    pub clip_index: u32,
    pub kods_member: u32,
    /// `+0x18`, the blend `T`.
    pub blend_frames_t: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Equipment {
    pub index: u32,
    pub model_number: u32,
    pub character_slot: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct LiveCharacter {
    pub slot: usize,
    pub number: u32,
    pub category: String,

    pub disk: u32,

    pub modelling_member: u32,
    pub visible: bool,
    pub no_render: bool,

    pub object_matrix: [f32; 16],
    pub world_position: [f32; 3],
    /// Whether the node's own pivot channels are the identity.
    pub identity_pivot: bool,
    /// `projection.frame_pixel`, or `None` when the report has no window
    /// coordinate for this node origin.
    ///
    /// `savestate-world` writes **null** for a character whose origin is behind
    /// the eye — `6 - 500_13 Fade in`'s Jack is the case — because
    /// `GameCamera::project_to_window` has no answer there. That character is
    /// still live and still submitted: `live-world.md`'s open item 1 says the
    /// membership test is position-only against a node origin, so geometry can
    /// reach the frame from an origin that has no pixel at all, and the
    /// near-plane stage is what decides. A missing pixel is therefore recorded
    /// as missing rather than refused or defaulted to `(0, 0)`.
    pub frame_pixel: Option<[f32; 2]>,
    pub draw_target_pixel: Option<[f32; 2]>,
    pub inside_viewport: bool,
    pub behind_eye: bool,
    pub data_slots: Vec<DataSlot>,
    pub running: Option<RunningBlock>,

    pub frame_counter: f32,
    /// The report's own `blending`, which is the counter being negative.
    pub blending: bool,

    pub controller_entries: Option<u32>,
    pub controller_length: Option<f32>,
    pub equipment: Vec<Equipment>,
}

impl LiveCharacter {
    /// The VFS address of this character's modelling package.
    #[must_use]
    pub fn model_address(&self) -> String {
        format!("{}#0.{}/1~0", self.disk, self.modelling_member)
    }

    #[must_use]
    pub fn submits(&self) -> bool {
        self.visible && !self.no_render
    }
}

/// One savestate's live world.
#[derive(Debug, Clone)]
pub struct WorldReport {
    pub path: PathBuf,
    pub map: u32,
    pub characters: Vec<LiveCharacter>,
}

fn field<'a>(value: &'a Value, key: &str) -> io::Result<&'a Value> {
    value
        .get(key)
        .ok_or_else(|| other(format!("world report entry has no \"{key}\"")))
}

fn number(value: &Value, key: &str) -> io::Result<f64> {
    field(value, key)?
        .as_f64()
        .ok_or_else(|| other(format!("world report \"{key}\" is not a number")))
}

fn flag(value: &Value, key: &str) -> io::Result<bool> {
    field(value, key)?
        .as_bool()
        .ok_or_else(|| other(format!("world report \"{key}\" is not a boolean")))
}

fn floats<const N: usize>(value: &Value, key: &str) -> io::Result<[f32; N]> {
    let array = field(value, key)?
        .as_array()
        .ok_or_else(|| other(format!("world report \"{key}\" is not an array")))?;
    if array.len() < N {
        return Err(other(format!(
            "world report \"{key}\" holds {} values, not {N}",
            array.len()
        )));
    }
    let mut out = [0f32; N];
    for (slot, value) in out.iter_mut().zip(array) {
        *slot = value
            .as_f64()
            .ok_or_else(|| other(format!("world report \"{key}\" holds a non-number")))?
            as f32;
    }
    Ok(out)
}

/// A projection coordinate the report may legitimately have none of.
///
/// `null` is an answer — the projection produced no window coordinate — and is
/// kept as `None`. A missing key, or a value that is neither null nor a pair of
/// numbers, is still an error: only the report's own explicit null is accepted.
fn optional_floats<const N: usize>(value: &Value, key: &str) -> io::Result<Option<[f32; N]>> {
    if field(value, key)?.is_null() {
        return Ok(None);
    }
    floats::<N>(value, key).map(Some)
}

/// Read one `<stem>.world.json`.
///
/// Everything is read; nothing is defaulted. A field the report does not carry
/// is an error, because the whole point of the report is that these numbers
/// come from the console's own memory rather than from this module. The one
/// value that may be absent is a projection pixel the camera could not produce,
/// which the report writes as an explicit null.
pub fn read_world(path: &Path) -> io::Result<WorldReport> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| other(format!("{}: {error}", path.display())))?;
    let root: Value = serde_json::from_str(&text).map_err(other)?;
    // `map` is an object: `map_id` is the u16 at `gpBackGround+0x04`, which
    // `GetMapFileNumber` turns into disk `map_id + 206`.
    let map = number(field(&root, "map")?, "map_id")? as u32;
    let entries = field(&root, "characters")?
        .as_array()
        .ok_or_else(|| other("world report \"characters\" is not an array"))?;
    let mut characters = Vec::new();
    characters.try_reserve(entries.len()).map_err(other)?;
    for entry in entries {
        let file = field(entry, "file")?;
        let placement = field(entry, "placement")?;
        let projection = field(entry, "projection")?;
        let animation = field(entry, "animation")?;
        let pivot_position = floats::<4>(placement, "pivot_position_1d0")?;
        let pivot_posture = floats::<4>(placement, "pivot_posture_1e0")?;
        let pivot_scale = floats::<4>(placement, "pivot_scale_1f0")?;
        let identity_pivot = pivot_position[..3] == [0.0; 3]
            && pivot_posture == [0.0, 0.0, 0.0, 1.0]
            && pivot_scale[..3] == [1.0; 3];
        let mut data_slots = Vec::new();
        if let Some(slots) = animation.get("data_slots").and_then(Value::as_array) {
            data_slots.try_reserve(slots.len()).map_err(other)?;
            for slot in slots {
                data_slots.push(DataSlot {
                    slot: number(slot, "slot")? as u32,
                    kind: number(slot, "kind")? as u32,
                    member: number(slot, "member")? as u32,
                    packed_set: number(slot, "packed_set")? as u32,
                });
            }
        }
        let running = match animation.get("running") {
            Some(block) if block.is_object() => {
                let word = field(block, "clip_word")?
                    .as_str()
                    .ok_or_else(|| other("world report clip_word is not a string"))?;
                let clip_word = u32::from_str_radix(word.trim_start_matches("0x"), 16)
                    .map_err(|error| other(format!("clip word {word}: {error}")))?;
                Some(RunningBlock {
                    clip_word,
                    animation_slot: number(block, "animation_slot")? as u32,
                    clip_index: number(block, "clip_index")? as u32,
                    kods_member: number(block, "kods_member")? as u32,
                    blend_frames_t: number(block, "blend_frames_t")? as f32,
                })
            }
            _ => None,
        };
        let mut equipment = Vec::new();
        if let Some(worn) = entry.get("equipment").and_then(Value::as_array) {
            equipment.try_reserve(worn.len()).map_err(other)?;
            for item in worn {
                equipment.push(Equipment {
                    index: number(item, "index")? as u32,
                    model_number: number(item, "model_number")? as u32,
                    character_slot: item
                        .get("character_slot")
                        .and_then(Value::as_u64)
                        .and_then(|slot| usize::try_from(slot).ok()),
                });
            }
        }
        characters.try_reserve(1).map_err(other)?;
        characters.push(LiveCharacter {
            slot: number(entry, "slot")? as usize,
            number: number(entry, "number")? as u32,
            category: field(file, "category")?
                .as_str()
                .unwrap_or("unknown")
                .to_owned(),
            disk: number(file, "disk")? as u32,
            modelling_member: number(entry, "modelling_member_08")? as u32,
            visible: flag(entry, "visible")?,
            no_render: flag(entry, "no_render")?,
            object_matrix: floats::<16>(placement, "object_matrix_90")?,
            world_position: floats::<3>(placement, "world_position_9c_ac_bc")?,
            identity_pivot,
            frame_pixel: optional_floats::<2>(projection, "frame_pixel")?,
            draw_target_pixel: optional_floats::<2>(projection, "draw_target_pixel")?,
            inside_viewport: flag(projection, "inside_viewport")?,
            behind_eye: flag(projection, "behind_eye")?,
            data_slots,
            running,
            frame_counter: number(animation, "frame_counter_98")? as f32,
            blending: animation
                .get("blending")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            controller_entries: animation
                .get("controller_entries_38")
                .and_then(Value::as_u64)
                .and_then(|value| u32::try_from(value).ok()),
            controller_length: animation
                .get("controller_length_64")
                .and_then(Value::as_f64)
                .map(|value| value as f32),
            equipment,
        });
    }
    Ok(WorldReport {
        path: path.to_path_buf(),
        map,
        characters,
    })
}

// ------------------------------------------------------- clip resolution

/// The FAS package member one running clip word names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipReference {
    /// The data slot the clip word's high byte selected.
    pub slot: u32,
    /// `packed_set >> 10`, the datacenter region kind.
    pub kind: u32,
    /// `packed_set & 0x3FF`, the entry inside it.
    pub member: u32,
    /// `index * 2`, the Kods member inside that entry.
    pub kods_member: u32,
    /// `<disk>#<kind>.<member>/<kods_member>`.
    pub address: String,
}

impl ClipReference {
    pub fn resolve(character: &LiveCharacter) -> io::Result<Option<Self>> {
        let Some(running) = character.running else {
            return Ok(None);
        };
        if running.clip_word == 0 {
            return Ok(None);
        }
        // `(slot << 24) | index`, split here and checked against the report's
        // own split rather than taken from it.
        let slot = running.clip_word >> 24;
        let index = running.clip_word & 0x00ff_ffff;
        if slot != running.animation_slot || index != running.clip_index {
            return Err(other(format!(
                "live_clip_word_mismatch: character {} clip word {:#010x} splits to slot {slot} \
                 index {index}, and the report publishes slot {} index {}",
                character.number, running.clip_word, running.animation_slot, running.clip_index
            )));
        }
        let kods_member = index
            .checked_mul(2)
            .ok_or_else(|| other("live clip index overflows its Kods member"))?;
        if kods_member != running.kods_member {
            return Err(other(format!(
                "live_clip_member_mismatch: character {} clip index {index} names Kods member \
                 {kods_member} and the report publishes {}",
                character.number, running.kods_member
            )));
        }
        let entry = character
            .data_slots
            .iter()
            .find(|entry| entry.slot == slot)
            .copied()
            .ok_or_else(|| {
                other(format!(
                    "live_clip_slot_unattached: character {} runs clip word {:#010x} whose data \
                     slot {slot} carries no attached animation package",
                    character.number, running.clip_word
                ))
            })?;

        if entry.packed_set != (entry.kind << 10) | entry.member {
            return Err(other(format!(
                "live_packed_set_mismatch: character {} data slot {slot} publishes packed set \
                 {:#x} against kind {} member {}",
                character.number, entry.packed_set, entry.kind, entry.member
            )));
        }
        Ok(Some(Self {
            slot,
            kind: entry.kind,
            member: entry.member,
            kods_member,
            address: format!(
                "{}#{}.{}/{kods_member}",
                character.disk, entry.kind, entry.member
            ),
        }))
    }
}

pub fn root_matrices(object_matrix: &[f32; 16]) -> io::Result<NodeMatrices> {
    if !object_matrix.iter().all(|value| value.is_finite()) {
        return Err(other("live character object matrix is not finite"));
    }
    let mut world = [[0f32; 4]; 4];
    for (row, out) in world.iter_mut().enumerate() {
        for (column, slot) in out.iter_mut().enumerate() {
            *slot = *object_matrix
                .get(row * 4 + column)
                .ok_or_else(|| other("object matrix is short"))?;
        }
    }
    let mut base = world;
    base[3] = [0., 0., 0., 1.];
    Ok(NodeMatrices { base, world })
}

// --------------------------------------------------------- preparation

/// One live character prepared for submission.
pub struct ActorPackage {
    /// The modelling package address, which is the scene package's label.
    pub label: String,
    pub character_slot: usize,
    pub number: u32,
    pub category: String,
    pub disk: u32,
    pub bytes: Vec<u8>,
    pub pose: ScenePose,
    pub root: NodeMatrices,
    /// Its position in the composed scene: the map is 0 and characters follow
    /// in the manager's own slot order (`render-evidence-decisions.md` §4).
    pub model_index: u32,
    pub clip: Option<ClipReference>,

    pub frame: f32,
    /// The world report's own projection of this actor's node origin, or `None`
    /// when it had none — the origin is behind the eye
    /// ([`LiveCharacter::frame_pixel`]).
    pub frame_pixel: Option<[f32; 2]>,
    pub draw_target_pixel: Option<[f32; 2]>,
    pub inside_viewport: bool,
    /// Tracks whose name matched no node, and channels the sampler refused.
    pub unbound_tracks: usize,
    pub refused_channels: usize,
    pub tracks: usize,
    /// One line each, for the report.
    pub notes: Vec<String>,
}

impl ActorPackage {
    /// One line naming what this actor is and where it went.
    #[must_use]
    pub fn summary(&self) -> String {
        format!(
            "slot {} number {} ({} disk {}) from {}: {}, frame {}, model_index {}, console frame \
             pixel {}{}",
            self.character_slot,
            self.number,
            self.category,
            self.disk,
            self.label,
            match &self.clip {
                Some(clip) => format!("clip {}", clip.address),
                None => "no running clip, stored pose".to_owned(),
            },
            self.frame,
            self.model_index,
            Self::pixel_text(self.frame_pixel),
            if self.inside_viewport {
                ""
            } else {
                ", origin outside the camera window"
            },
        )
    }

    /// A projection pixel, or the report's own reason for having none.
    #[must_use]
    pub fn pixel_text(pixel: Option<[f32; 2]>) -> String {
        match pixel {
            Some([x, y]) => format!("({x:.1}, {y:.1})"),
            None => "none (the origin is behind the eye)".to_owned(),
        }
    }
}

/// Everything one world report produced, and what it could not.
#[derive(Default)]
pub struct PreparedActors {
    pub actors: Vec<ActorPackage>,
    /// Live characters that were not submitted, with the engine reason.
    pub skipped: Vec<String>,
    /// Attributed codes, e.g. `pose.blend-unreproduced`.
    pub codes: BTreeSet<String>,
    /// Free-form lines for the capture report.
    pub notes: Vec<String>,
}

impl PreparedActors {
    #[must_use]
    pub fn packages(
        &self,
    ) -> (
        Vec<crate::scene_pass::ScenePackage<'_>>,
        Vec<Option<crate::scene_pass::LivePlacement<'_>>>,
    ) {
        let mut packages = Vec::new();
        let mut live = Vec::new();
        for actor in &self.actors {
            packages.push(crate::scene_pass::ScenePackage {
                model_camera_binding: None,
                renderer_constructor_flags_59d: None,
                filter_capture_mode: None,
                prepared_materials: None,
                label: actor.label.clone(),
                bytes: &actor.bytes,
                // The placement is the whole object matrix, so no translation
                // is left for the package's own root position.
                position: [0.; 3],
                model_index: actor.model_index,
                receiver: false,
                focus: false,
                hidden_nodes: &[],

                palette_morph: lycoris_formats::palette_morph::LiveParameters::default(),
                node_palette_morphs: &[],
                texture_modifiers: &[],
                static_texture_comparison: false,
                colour_rate: [1.0; 4],
                // Not a bust-up clone: this path draws no portrait.
                bustup: None,
            });
            live.push(Some(crate::scene_pass::LivePlacement {
                root: actor.root,
                pose: &actor.pose,
                // A savestate's pose is read out of a recorded frame, not
                // published by a running session, so there is no `PosePage` to
                // name. Zero is "no page", which a content rewrite reads as
                // "always re-prepare"; this path never rewrites anyway.
                page: 0,
                colour_page: 0,
                node_colour_rates: &[],
                shadow_colour_rate: [1.0; 4],
            }));
        }
        (packages, live)
    }
}

/// Build every visible live character of `world` into a scene package.
///
/// `first_model_index` is the composed-scene position the first character takes;
/// the map is drawn at 0, so a console comparison passes 1.
pub fn prepare(
    source: &dyn AssetSource,
    world: &WorldReport,
    limit: usize,
    first_model_index: u32,
) -> io::Result<PreparedActors> {
    let mut prepared = PreparedActors::default();
    let submitting: BTreeSet<usize> = world
        .characters
        .iter()
        .filter(|character| character.submits())
        .map(|character| character.slot)
        .collect();
    for character in &world.characters {
        if !character.submits() {
            prepared.skipped.push(format!(
                "slot {} number {} ({}): {} — not submitted",
                character.slot,
                character.number,
                character.category,
                if character.no_render {
                    "character's no-render bit is set (set no render flag with child)"
                } else {
                    "hierarchical object+0x200 visibility is clear"
                },
            ));
            continue;
        }
        // Equipment is drawn from its own live character entry (module header);
        // an element naming a slot that is not one is named here.
        for worn in &character.equipment {
            match worn.character_slot {
                Some(slot) if submitting.contains(&slot) => prepared.notes.push(format!(
                    "slot {} number {} wears model {} in character slot {slot}, which is drawn \
                     from its own entry with its own composed +0x90",
                    character.slot, character.number, worn.model_number
                )),
                slot => {
                    prepared.codes.insert("equipment.unattached".to_owned());
                    prepared.notes.push(format!(
                        "equipment.unattached: slot {} number {} element {} names model {} in \
                         character slot {slot:?}, which is not a visible live character in this \
                         report, so nothing is drawn for it",
                        character.slot, character.number, worn.index, worn.model_number
                    ));
                }
            }
        }
        let label = character.model_address();
        let bytes = catalog::package_bytes(source, &label, limit)?;
        let mut notes = Vec::new();
        if !character.identity_pivot {
            prepared
                .codes
                .insert("placement.pivot-not-modelled".to_owned());
            notes.push(
                "the character node's pivot (+0x1D0/+0x1E0/+0x1F0) is not the identity, so the \
                 children's inherited base +0xD0 is not the recorded object matrix +0x90 and this \
                 placement is the composed matrix including the pivot"
                    .to_owned(),
            );
        }
        let clip = ClipReference::resolve(character)?;
        let mut pose = ScenePose::stored();
        let mut unbound_tracks = 0;
        let mut refused_channels = 0;
        let mut tracks = 0;
        match &clip {
            None => {
                prepared.codes.insert("pose.stored-no-clip".to_owned());
                notes.push(
                    "no running clip: the block at character anim+0xC0 is zero, so no controller list exists and the package's stored pose is what is drawn"
                        .to_owned(),
                );
            }
            Some(clip) => {
                if character.blending {
                    prepared.codes.insert("pose.blend-unreproduced".to_owned());
                    notes.push(format!(
                        "pose.blend-unreproduced: the frame counter is {} with blend T {}, so set auto complement has stamped a complement point into every controller and the channels are interpolating from a runtime snapshot no file carries; the running clip is sampled alone",
                        character.frame_counter,
                        character
                            .running
                            .map(|block| block.blend_frames_t)
                            .unwrap_or_default(),
                    ));
                }
                let segments = chain::segments(&bytes, SEGMENT_LIMIT)?;
                let tree_segment = segments
                    .iter()
                    .find(|segment| segment.magic == *b"FSS\0")
                    .ok_or_else(|| other(format!("{label} carries no FSS tree to pose")))?;
                let tree = ssf::parse(tree_segment, SEGMENT_LIMIT, SEGMENT_LIMIT)?;
                let animation_package = catalog::package_bytes(source, &clip.address, limit)?;
                let decoded =
                    fas::parse(&animation_package, SEGMENT_LIMIT, fas::Limits::default())?
                        .ok_or_else(|| other(format!("{} carries no HFAS header", clip.address)))?;
                // The live controller's own entry count and length, against the
                // package this address resolved to.
                let channels: usize = decoded
                    .tracks
                    .iter()
                    .map(|track| track.channels.len())
                    .sum();
                if let Some(entries) = character.controller_entries
                    && entries as usize != channels
                {
                    return Err(other(format!(
                        "live_clip_controller_mismatch: {} carries {channels} channel(s) and the live character anim+0x38 reads {entries} for character {}",
                        clip.address, character.number
                    )));
                }
                if let Some(length) = character.controller_length
                    && (length - decoded.duration).abs() > 0.5
                {
                    return Err(other(format!(
                        "live_clip_length_mismatch: {} has duration {} and the live character anim+0x64 reads {length} for character {}",
                        clip.address, decoded.duration, character.number
                    )));
                }

                pose = ScenePose::sample_actor(
                    &tree,
                    tree_segment.offset,
                    &decoded,
                    character.frame_counter,
                    false,
                )?;
                tracks = pose.bindings().len();
                unbound_tracks = pose
                    .bindings()
                    .iter()
                    .filter(|binding| binding.node.is_none())
                    .count();
                refused_channels = pose.refusals();
                if unbound_tracks != 0 {
                    prepared.codes.insert("pose.unbound-tracks".to_owned());
                }
                if refused_channels != 0 {
                    prepared.codes.insert("pose.refused-channels".to_owned());
                }
                let unmapped = pose.diagnostics().len();
                if unmapped != 0 {
                    prepared.codes.insert("pose.unmapped-handlers".to_owned());
                    notes.push(format!(
                        "{unmapped} pose diagnostic(s): a channel whose handler row is not transcribed writes nothing"
                    ));
                }
            }
        }
        let root = root_matrices(&character.object_matrix)?;
        // The report publishes the object matrix and its `w` lanes separately;
        // the placement is only the composition the engine finished if the two
        // agree, so they are checked rather than assumed.
        for axis in 0..3 {
            let recorded = character
                .world_position
                .get(axis)
                .copied()
                .ok_or_else(|| other("world position axis out of range"))?;
            if (root.world[axis][3] - recorded).abs() > 1e-3 {
                return Err(other(format!(
                    "live_placement_mismatch: character {} object matrix +0x90 translation axis \
                     {axis} is {} and the report's world_position_9c_ac_bc is {recorded}",
                    character.number, root.world[axis][3]
                )));
            }
        }
        if character.behind_eye {
            notes.push(
                "the report's own projection puts this node origin behind the eye; the geometry \
                 is still submitted and the near-plane stage decides what survives"
                    .to_owned(),
            );
        }
        let model_index = first_model_index
            .checked_add(u32::try_from(prepared.actors.len()).map_err(other)?)
            .ok_or_else(|| other("live actor model index overflow"))?;
        prepared.actors.try_reserve(1).map_err(other)?;
        prepared.actors.push(ActorPackage {
            label,
            character_slot: character.slot,
            number: character.number,
            category: character.category.clone(),
            disk: character.disk,
            bytes,
            pose,
            root,
            model_index,
            clip,
            frame: character.frame_counter,
            frame_pixel: character.frame_pixel,
            draw_target_pixel: character.draw_target_pixel,
            inside_viewport: character.inside_viewport,
            unbound_tracks,
            refused_channels,
            tracks,
            notes,
        });
    }
    Ok(prepared)
}

#[cfg(test)]
#[path = "../tests/unit/live_actors/tests.rs"]
mod tests;
