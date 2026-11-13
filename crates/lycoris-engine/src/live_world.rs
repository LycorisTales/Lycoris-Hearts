use lycoris_core::GameBuild;
use lycoris_formats::catalog::{self, Category};
use std::io;

/// EE physical RAM, which is what `eeMemory.bin` is a straight image of.
pub const EE_RAM_BYTES: usize = 32 * 1024 * 1024;

pub const CHARACTER_SLOTS: usize = 196;

pub const CHARACTER_STRIDE: u32 = 0x80;

pub const ANIMATION_SLOTS: usize = 8;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

// ---------------------------------------------------------------------------
// A bounded view of EE RAM
// ---------------------------------------------------------------------------

pub struct EeImage<'a>(&'a [u8]);

impl<'a> EeImage<'a> {
    pub fn new(bytes: &'a [u8]) -> io::Result<Self> {
        if bytes.len() != EE_RAM_BYTES {
            return Err(invalid(format!(
                "EE memory is {} bytes; EE RAM is exactly {EE_RAM_BYTES}",
                bytes.len()
            )));
        }
        Ok(Self(bytes))
    }

    fn slice(&self, address: u32, length: usize) -> io::Result<&'a [u8]> {
        let base = (address & 0x01FF_FFFF) as usize;
        base.checked_add(length)
            .and_then(|end| self.0.get(base..end))
            .ok_or_else(|| invalid(format!("{address:#010X}+{length} is past EE RAM")))
    }

    pub fn u8_at(&self, address: u32) -> io::Result<u8> {
        Ok(self.slice(address, 1)?[0])
    }
    pub fn u16_at(&self, address: u32) -> io::Result<u16> {
        let bytes = self.slice(address, 2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }
    pub fn u32_at(&self, address: u32) -> io::Result<u32> {
        let bytes = self.slice(address, 4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }
    pub fn i32_at(&self, address: u32) -> io::Result<i32> {
        Ok(self.u32_at(address)? as i32)
    }
    pub fn f32_at(&self, address: u32) -> io::Result<f32> {
        Ok(f32::from_bits(self.u32_at(address)?))
    }
    pub fn f32x3(&self, address: u32) -> io::Result<[f32; 3]> {
        Ok([
            self.f32_at(address)?,
            self.f32_at(address + 4)?,
            self.f32_at(address + 8)?,
        ])
    }
    pub fn f32x4(&self, address: u32) -> io::Result<[f32; 4]> {
        Ok([
            self.f32_at(address)?,
            self.f32_at(address + 4)?,
            self.f32_at(address + 8)?,
            self.f32_at(address + 12)?,
        ])
    }
    pub fn matrix4(&self, address: u32) -> io::Result<[f32; 16]> {
        let mut out = [0.0f32; 16];
        for (index, lane) in out.iter_mut().enumerate() {
            *lane = self.f32_at(address + (index as u32) * 4)?;
        }
        Ok(out)
    }
    pub fn contains(&self, needle: &[u8]) -> bool {
        !needle.is_empty() && self.0.windows(needle.len()).any(|window| window == needle)
    }
    /// A pointer that can address a whole `length`-byte object.
    fn pointer(&self, value: u32, length: usize) -> Option<u32> {
        (value != 0 && self.slice(value, length).is_ok()).then_some(value)
    }
}

// ---------------------------------------------------------------------------
// Build identity — the same probe `savestate-camera` uses
// ---------------------------------------------------------------------------

/// The globals a live-world read needs, per build.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct WorldGlobals {
    pub chara_manager_pointer: u32,

    pub chara_manager_class_id: u32,
    /// The background pointer; the displayed map id is the `u16` at `+0x04` of
    /// slot 0.
    pub background_pointer: u32,
    pub background_map_id: u32,

    pub equipment_get_class_id: u32,
}

pub struct BuildProfile {
    pub name: &'static str,
    pub probe_address: u32,
    pub probe_words: [u32; 16],
    pub globals: Option<WorldGlobals>,
}

pub const DEBUG_PROFILE: BuildProfile = BuildProfile {
    name: "debug",
    probe_address: 0x001C_74C0,
    probe_words: [
        0x27BD_FFD0,
        0xFFBF_0020,
        0x7FB1_0010,
        0x7FB0_0000,
        0x0080_882D,
        0x0C07_8510,
        0x00A0_802D,
        0x3C02_0016,
        0x3C04_0016,
        0x2442_F840,
        0x3C03_0016,
        0xAE22_0000,
        0x2484_8E10,
        0xAE20_0210,
        0x3C02_0016,
        0xAE20_0214,
    ],
    globals: Some(WorldGlobals {
        chara_manager_pointer: 0x003B_2CF8,
        chara_manager_class_id: 0x0015_FD40,
        background_pointer: 0x003B_2CE8,
        background_map_id: 0x04,
        equipment_get_class_id: 0x002A_D680,
    }),
};

/// Release-build memory is identified by its build signature, but its global
/// layout is unsupported for reference-memory decoding.
pub const RETAIL_PROFILE: BuildProfile = BuildProfile {
    name: "usa",
    probe_address: 0x001B_5330,
    probe_words: [
        0x27BD_FFD0,
        0xFFBF_0020,
        0x7FB1_0010,
        0x7FB0_0000,
        0x0080_882D,
        0x0C07_3BFC,
        0x00A0_802D,
        0x3C02_0015,
        0x3C04_0015,
        0x2442_5260,
        0x3C03_0015,
        0xAE22_0000,
        0x2484_E7D0,
        0xAE20_0210,
        0x3C02_0015,
        0xAE20_0214,
    ],
    globals: None,
};

pub const PROFILES: [&BuildProfile; 2] = [&DEBUG_PROFILE, &RETAIL_PROFILE];

/// One build candidate's score against the dump.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BuildProbe {
    pub build: &'static str,
    pub address: u32,
    pub words_expected: usize,
    pub words_matched: usize,
}

/// Why the reader concluded which build this dump is.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BuildEvidence {
    pub method: &'static str,
    pub boot_path: &'static str,
    pub candidates: Vec<BuildProbe>,
}

fn matched_words(image: &EeImage<'_>, profile: &BuildProfile) -> usize {
    profile
        .probe_words
        .iter()
        .enumerate()
        .filter(|(index, word)| {
            image
                .u32_at(profile.probe_address + (*index as u32) * 4)
                .is_ok_and(|value| value == **word)
        })
        .count()
}

/// Which build this dump is, decided only by what the code in it says.
pub fn identify_build(image: &EeImage<'_>) -> io::Result<(&'static BuildProfile, BuildEvidence)> {
    let candidates: Vec<BuildProbe> = PROFILES
        .iter()
        .map(|profile| BuildProbe {
            build: profile.name,
            address: profile.probe_address,
            words_expected: profile.probe_words.len(),
            words_matched: matched_words(image, profile),
        })
        .collect();
    // The disc the machine booted, which is a separate fact from the build.
    let boot_path = if image.contains(b"cdrom0:\\SLUS_212.62;1") {
        "SLUS_212.62 (USA disc)"
    } else if image.contains(b"SLPM_658.00") {
        "SLPM_658.00 (Japanese disc)"
    } else {
        "no boot path found in EE RAM"
    };
    let evidence = BuildEvidence {
        method: "code words at each build's own camera address; filenames are never used",
        boot_path,
        candidates,
    };
    let matched: Vec<&&BuildProfile> = PROFILES
        .iter()
        .filter(|profile| matched_words(image, profile) == profile.probe_words.len())
        .collect();
    match matched.as_slice() {
        [only] => Ok((**only, evidence)),
        [] => Err(invalid(
            "no build signature matched this EE memory; the dump is neither the \
             May 2005 debug build nor the retail USA build",
        )),
        many => Err(invalid(format!(
            "{} build signatures matched the same dump, which cannot be true",
            many.len()
        ))),
    }
}

// ---------------------------------------------------------------------------
// The report structures
// ---------------------------------------------------------------------------

/// The displayed map, read where `savestate-camera` reads it.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MapState {
    pub background: u32,
    pub map_id: Option<u16>,

    pub map_file_number: Option<u32>,
}

/// One node of the character manager's circular sub-manager list.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SubManager {
    pub address: u32,
    pub vtable: u32,

    pub get_class_id: u32,

    pub get_priority: u32,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ManagerState {
    pub address: u32,
    pub class_id: u32,

    pub scan_bound: u32,
    pub slot_array: u32,
    pub priority_bytes: u32,
    pub priority_order: u32,
    pub sub_managers: Vec<SubManager>,
    pub equipment_manager: Option<u32>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CatalogFile {
    pub category: Category,
    pub group: usize,

    pub disk: u32,
    pub id_in_category: u32,
}

pub fn character_file(number: u32) -> Option<CatalogFile> {
    catalog::bands(GameBuild::Debug)
        .iter()
        .find(|band| (band.first_id..=band.last_id).contains(&number))
        .map(|band| CatalogFile {
            category: band.category,
            group: band.group,
            disk: band.base + number - band.bias,
            id_in_category: number - band.bias,
        })
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Placement {
    pub node: u32,
    pub node_type: u8,

    pub world_position: [f32; 3],
    /// The whole object matrix at `+0x90`, rows first, translation in the `w`
    /// lanes — published raw so a consumer never has to trust a transposition.
    pub object_matrix: [f32; 16],
    pub local_position: [f32; 4],
    /// `+0x30`, stored `(x, y, z, w)` with `w` at `+0x3C`.
    pub rotation_quaternion: [f32; 4],
    pub scale: [f32; 4],
    pub visibility: f32,
    pub visibility_flags: u16,
    pub draw_flags: u16,
    pub parent: u32,
    pub pivot_position: [f32; 4],
    pub pivot_posture: [f32; 4],
    pub pivot_scale: [f32; 4],
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AnimationDataSlot {
    pub slot: usize,
    pub data: u32,

    pub packed_set: u16,
    pub kind: u16,
    pub member: u16,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AnimationBlock {
    /// `None` for the running block, which is inline at `anim+0xC0`.
    pub address: Option<u32>,
    pub clip_word: u32,
    /// The high byte of the clip word: which of the eight data slots the clip
    /// comes from.
    pub animation_slot: u8,
    /// The low 24 bits: the clip's index inside that package.
    pub clip_index: u32,
    /// `index * 2` — the Kods member containing the clip.
    pub kods_member: u32,
    pub behaviour: u32,
    pub repeat: i32,
    pub start_frame: f32,
    pub end_frame: f32,
    pub play_speed: f32,
    /// `+0x18`, the blend length `T`. Zero is a hard cut.
    pub blend_frames: f32,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AnimationState {
    pub address: u32,
    pub flags: u8,
    /// `+0x98`. Negative means a complement blend is in progress.
    pub frame_counter: f32,
    pub counter_multiplier: f32,
    pub data_slots: Vec<AnimationDataSlot>,
    pub running: AnimationBlock,
    pub parked: Vec<AnimationBlock>,
    pub read_cursor: u16,
    pub write_cursor: u16,
    pub controller: u32,
    /// Entry count at `[controller+0x38]`; the length is at `[controller+0x64]`.
    pub controller_entries: Option<u32>,
    pub controller_length: Option<f32>,
    pub velocity_controller: u32,
    pub root_position_delta: [f32; 4],
    pub root_rotation_delta: [f32; 4],
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct EquipmentModel {
    pub element: u32,
    pub index: usize,

    pub model_number: u16,

    pub character: u32,
    /// That character's slot in the manager array, when it is one.
    pub character_slot: Option<usize>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LiveCharacter {
    pub slot: usize,
    pub address: u32,
    /// `+0x00`. Never zero here: zero is what "empty slot" means.
    pub number: u32,
    pub packed: u32,
    pub modelling_member: u8,
    pub halt_flags: u8,
    pub flags: u8,
    /// `+0x0A` bit 0.
    pub no_render: bool,

    pub differential_motion: bool,
    /// `+0x0A` bit 2 — the hierarchy-transform gate.
    pub hierarchy_transform: bool,

    pub floor_follow: bool,
    /// Whether the slot is inside `[manager+0x10]`, the bound the engine's own
    /// identity search stops at.
    pub within_scan_bound: bool,
    pub file: Option<CatalogFile>,
    pub root_differ: [f32; 4],
    pub rotation_differ: [f32; 4],
    pub clone_master: u32,
    pub model_handler: u32,
    pub attr_data: u32,
    pub placement: Option<Placement>,
    pub animation: Option<AnimationState>,
    pub equipment: Vec<EquipmentModel>,
}

impl LiveCharacter {
    pub fn visible(&self) -> bool {
        self.model_handler != 0
            && !self.no_render
            && self
                .placement
                .as_ref()
                .is_some_and(|node| node.visibility > 0.0)
    }
}

/// Something the reader could not do, named rather than silently skipped.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Diagnostic {
    pub code: &'static str,
    pub detail: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LiveWorld {
    pub build: &'static str,
    pub evidence: BuildEvidence,
    pub map: MapState,
    pub manager: ManagerState,
    pub characters: Vec<LiveCharacter>,
    pub diagnostics: Vec<Diagnostic>,
}

impl LiveWorld {
    /// Read the live world out of `ee_memory`, refusing any build but `build`.
    ///
    /// The build is read from the code in the dump; `build` is the caller's
    /// declaration and a mismatch is an error, never a silent re-label.
    pub fn read(ee_memory: &[u8], build: &str) -> io::Result<Self> {
        let image = EeImage::new(ee_memory)?;
        let (profile, evidence) = identify_build(&image)?;
        if profile.name != build {
            return Err(invalid(format!(
                "--build {build} was asked for, but this dump's code is the {} build; \
                 the build is read from EE memory, never from the file name",
                profile.name
            )));
        }
        let Some(globals) = profile.globals else {
            return Err(invalid(format!(
                "source build {} is unsupported for reference-memory decoding",
                profile.name
            )));
        };
        let mut diagnostics = Vec::new();

        // ---- the displayed map -------------------------------------------
        let background = image.u32_at(globals.background_pointer)?;
        let map_id = match image.pointer(background, 0x100) {
            Some(pointer) => Some(image.u16_at(pointer + globals.background_map_id)?),
            None => {
                if background != 0 {
                    diagnostics.push(Diagnostic {
                        code: "background_pointer_unreadable",
                        detail: format!(
                            "background state is {background:#010X}, not a live object"
                        ),
                    });
                }
                None
            }
        };
        let map = MapState {
            background,
            map_id,
            map_file_number: map_id.and_then(|id| {
                (u32::from(id) < catalog::MAP_ID_LIMIT).then_some(u32::from(id) + catalog::MAP_BASE)
            }),
        };

        // ---- the character manager ---------------------------------------
        let manager_pointer = image.u32_at(globals.chara_manager_pointer)?;
        let manager = image.pointer(manager_pointer, 0x80).ok_or_else(|| {
            invalid(format!(
                "[{:#010X}] is {manager_pointer:#010X}, which is not a character manager",
                globals.chara_manager_pointer
            ))
        })?;
        let class_id = image.u32_at(manager + 0x0C)?;
        if class_id != globals.chara_manager_class_id {
            return Err(invalid(format!(
                "manager {manager:#010X} carries class-id word {class_id:#010X}, not the {:#010X} character manager's constructor writes; this is not the character manager",
                globals.chara_manager_class_id
            )));
        }
        let scan_bound = image.u32_at(manager + 0x10)?;
        let slot_array = image.u32_at(manager + 0x14)?;
        let array_bytes = CHARACTER_SLOTS * CHARACTER_STRIDE as usize;
        let slot_array = image.pointer(slot_array, array_bytes).ok_or_else(|| {
            invalid(format!(
                "[manager+0x14] is {slot_array:#010X}, which cannot hold {CHARACTER_SLOTS} \
                 characters of {CHARACTER_STRIDE} bytes"
            ))
        })?;
        if scan_bound as usize > CHARACTER_SLOTS {
            diagnostics.push(Diagnostic {
                code: "scan_bound_above_array",
                detail: format!(
                    "[manager+0x10] is {scan_bound}, above the {CHARACTER_SLOTS} slots initialize allocates; all {CHARACTER_SLOTS} are still walked"
                ),
            });
        }

        let sub_managers = read_sub_managers(&image, manager, &mut diagnostics)?;
        let equipment_manager = sub_managers
            .iter()
            .find(|node| node.get_class_id == globals.equipment_get_class_id)
            .map(|node| node.address);
        if equipment_manager.is_none() {
            diagnostics.push(Diagnostic {
                code: "equipment_manager_absent",
                detail: "no sub-manager in the character manager's list has get class id in vtable slot +0x40; no equipment is reported"
                    .into(),
            });
        }

        // ---- the characters ----------------------------------------------
        let mut characters = Vec::new();
        for slot in 0..CHARACTER_SLOTS {
            let address = slot_array + (slot as u32) * CHARACTER_STRIDE;
            let number = image.u32_at(address)?;
            if number == 0 {
                continue;
            }
            characters.push(read_character(
                &image,
                slot,
                address,
                slot_array,
                scan_bound,
                equipment_manager,
                &mut diagnostics,
            )?);
        }

        Ok(Self {
            build: profile.name,
            evidence,
            map,
            manager: ManagerState {
                address: manager,
                class_id,
                scan_bound,
                slot_array,
                priority_bytes: image.u32_at(manager + 0x18)?,
                priority_order: image.u32_at(manager + 0x1C)?,
                sub_managers,
                equipment_manager,
            },
            characters,
            diagnostics,
        })
    }

    pub fn live_count(&self) -> usize {
        self.characters.len()
    }
    pub fn visible_count(&self) -> usize {
        self.characters.iter().filter(|c| c.visible()).count()
    }

    pub fn in_category(&self, category: Category) -> impl Iterator<Item = &LiveCharacter> {
        self.characters
            .iter()
            .filter(move |c| c.file.as_ref().is_some_and(|f| f.category == category))
    }
}

fn read_sub_managers(
    image: &EeImage<'_>,
    manager: u32,
    diagnostics: &mut Vec<Diagnostic>,
) -> io::Result<Vec<SubManager>> {
    let mut out = Vec::new();
    let mut node = image.u32_at(manager)?;
    while node != manager && node != 0 {
        if out.len() >= CHARACTER_SLOTS {
            diagnostics.push(Diagnostic {
                code: "sub_manager_list_unterminated",
                detail: format!(
                    "the sub-manager list from {manager:#010X} did not return to its head \
                     within {CHARACTER_SLOTS} nodes; the walk was stopped"
                ),
            });
            break;
        }
        if image.pointer(node, 0x20).is_none() {
            diagnostics.push(Diagnostic {
                code: "sub_manager_unreadable",
                detail: format!("sub-manager pointer {node:#010X} is not addressable"),
            });
            break;
        }
        let vtable = image.u32_at(node + 0x04)?;
        let (get_class_id, get_priority) = match image.pointer(vtable, 0x48) {
            Some(table) => (image.u32_at(table + 0x40)?, image.u32_at(table + 0x44)?),
            None => (0, 0),
        };
        out.push(SubManager {
            address: node,
            vtable,
            get_class_id,
            get_priority,
        });
        node = image.u32_at(node)?;
    }
    Ok(out)
}

fn read_character(
    image: &EeImage<'_>,
    slot: usize,
    address: u32,
    slot_array: u32,
    scan_bound: u32,
    equipment_manager: Option<u32>,
    diagnostics: &mut Vec<Diagnostic>,
) -> io::Result<LiveCharacter> {
    let number = image.u32_at(address)?;
    let flags = image.u8_at(address + 0x0A)?;
    let node = image.u32_at(address + 0x5C)?;
    let anim = image.u32_at(address + 0x74)?;

    let placement = match image.pointer(node, 0x210) {
        Some(node) => Some(read_placement(image, node)?),
        None => {
            if node != 0 {
                diagnostics.push(Diagnostic {
                    code: "node_unreadable",
                    detail: format!(
                        "slot {slot} character {number}: [+0x5C] is {node:#010X}, which cannot hold a hierarchical object"
                    ),
                });
            }
            None
        }
    };
    let animation = match image.pointer(anim, 0x330) {
        Some(anim) => Some(read_animation(image, anim)?),
        None => {
            if anim != 0 {
                diagnostics.push(Diagnostic {
                    code: "animation_unreadable",
                    detail: format!(
                        "slot {slot} character {number}: [+0x74] is {anim:#010X}, which cannot hold a character anim"
                    ),
                });
            }
            None
        }
    };
    let equipment = match equipment_manager {
        Some(manager) => read_equipment(image, manager, slot, slot_array, diagnostics)?,
        None => Vec::new(),
    };

    Ok(LiveCharacter {
        slot,
        address,
        number,
        packed: image.u32_at(address + 0x04)?,
        modelling_member: image.u8_at(address + 0x08)?,
        halt_flags: image.u8_at(address + 0x09)?,
        flags,
        no_render: flags & 0x01 != 0,
        differential_motion: flags & 0x02 != 0,
        hierarchy_transform: flags & 0x04 != 0,
        floor_follow: flags & 0x08 != 0,
        within_scan_bound: (slot as u32) < scan_bound,
        file: character_file(number),
        root_differ: image.f32x4(address + 0x10)?,
        rotation_differ: image.f32x4(address + 0x20)?,
        clone_master: image.u32_at(address + 0x50)?,
        model_handler: image.u32_at(address + 0x58)?,
        attr_data: image.u32_at(address + 0x70)?,
        placement,
        animation,
        equipment,
    })
}

fn read_placement(image: &EeImage<'_>, node: u32) -> io::Result<Placement> {
    Ok(Placement {
        node,
        node_type: image.u8_at(node + 0x0F)?,
        world_position: [
            image.f32_at(node + 0x9C)?,
            image.f32_at(node + 0xAC)?,
            image.f32_at(node + 0xBC)?,
        ],
        object_matrix: image.matrix4(node + 0x90)?,
        local_position: image.f32x4(node + 0x20)?,
        rotation_quaternion: image.f32x4(node + 0x30)?,
        scale: image.f32x4(node + 0x40)?,
        visibility: image.f32_at(node + 0x200)?,
        visibility_flags: image.u16_at(node + 0x20C)?,
        draw_flags: image.u16_at(node + 0x6C)?,
        parent: image.u32_at(node + 0x208)?,
        pivot_position: image.f32x4(node + 0x1D0)?,
        pivot_posture: image.f32x4(node + 0x1E0)?,
        pivot_scale: image.f32x4(node + 0x1F0)?,
    })
}

fn read_block(image: &EeImage<'_>, base: u32, address: Option<u32>) -> io::Result<AnimationBlock> {
    let clip_word = image.u32_at(base)?;
    let clip_index = clip_word & 0x00FF_FFFF;
    Ok(AnimationBlock {
        address,
        clip_word,
        animation_slot: (clip_word >> 24) as u8,
        clip_index,
        kods_member: clip_index * 2,
        behaviour: image.u32_at(base + 0x04)?,
        repeat: image.i32_at(base + 0x08)?,
        start_frame: image.f32_at(base + 0x0C)?,
        end_frame: image.f32_at(base + 0x10)?,
        play_speed: image.f32_at(base + 0x14)?,
        blend_frames: image.f32_at(base + 0x18)?,
    })
}

fn read_animation(image: &EeImage<'_>, anim: u32) -> io::Result<AnimationState> {
    let mut data_slots = Vec::new();
    for slot in 0..ANIMATION_SLOTS {
        let entry = anim + 0x10 + (slot as u32) * 0x10;
        let data = image.u32_at(entry)?;
        let packed_set = image.u16_at(entry + 0x08)?;
        if data == 0 && packed_set == 0 {
            continue;
        }
        data_slots.push(AnimationDataSlot {
            slot,
            data,
            packed_set,
            kind: packed_set >> 10,
            member: packed_set & 0x03FF,
        });
    }
    let mut parked = Vec::new();
    for index in 0..ANIMATION_SLOTS {
        let block = image.u32_at(anim + 0xA0 + (index as u32) * 4)?;
        if let Some(block) = image.pointer(block, 0x20) {
            parked.push(read_block(image, block, Some(block))?);
        }
    }
    let controller = image.u32_at(anim + 0x94)?;
    let (controller_entries, controller_length) = match image.pointer(controller, 0x70) {
        Some(controller) => (
            Some(image.u32_at(controller + 0x38)?),
            Some(image.f32_at(controller + 0x64)?),
        ),
        None => (None, None),
    };
    Ok(AnimationState {
        address: anim,
        flags: image.u8_at(anim + 0x91)?,
        frame_counter: image.f32_at(anim + 0x98)?,
        counter_multiplier: image.f32_at(anim + 0x9C)?,
        data_slots,
        running: read_block(image, anim + 0xC0, None)?,
        parked,
        read_cursor: image.u16_at(anim + 0x2F0)?,
        write_cursor: image.u16_at(anim + 0x2F2)?,
        controller,
        controller_entries,
        controller_length,
        velocity_controller: image.u32_at(anim + 0x300)?,
        root_position_delta: image.f32x4(anim + 0x1A0)?,
        root_rotation_delta: image.f32x4(anim + 0x1B0)?,
    })
}

fn read_equipment(
    image: &EeImage<'_>,
    equipment_manager: u32,
    slot: usize,
    slot_array: u32,
    diagnostics: &mut Vec<Diagnostic>,
) -> io::Result<Vec<EquipmentModel>> {
    let list = image.u32_at(equipment_manager + 0x20 + (slot as u32) * 4)?;
    let Some(list) = image.pointer(list, 0x10) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    let mut element = image.u32_at(list)?;
    let mut walked = 0usize;
    while element != list && element != 0 {
        if walked >= ANIMATION_SLOTS {
            diagnostics.push(Diagnostic {
                code: "equipment_list_unterminated",
                detail: format!(
                    "the equipment list for slot {slot} did not return to its head within \
                     {ANIMATION_SLOTS} elements; the walk was stopped"
                ),
            });
            break;
        }
        let Some(node) = image.pointer(element, 0x1C) else {
            diagnostics.push(Diagnostic {
                code: "equipment_element_unreadable",
                detail: format!("equipment element {element:#010X} is not addressable"),
            });
            break;
        };

        for index in 0..2usize {
            let model_number = image.u16_at(node + 0x10 + (index as u32) * 2)?;
            let character = image.u32_at(node + 0x14 + (index as u32) * 4)?;
            if model_number == 0 && character == 0 {
                continue;
            }
            let character_slot = (character >= slot_array)
                .then(|| character - slot_array)
                .filter(|offset| offset % CHARACTER_STRIDE == 0)
                .map(|offset| (offset / CHARACTER_STRIDE) as usize)
                .filter(|index| *index < CHARACTER_SLOTS);
            out.push(EquipmentModel {
                element: node,
                index,
                model_number,
                character,
                character_slot,
            });
        }
        element = image.u32_at(node)?;
        walked += 1;
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Projecting a world position through a savestate camera report
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct CameraProjection {
    pub view: [f32; 16],
    pub screen: [f32; 16],
    pub viewport_min: [f32; 2],
    pub viewport_max: [f32; 2],
}

/// Where one world point lands.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct ProjectedPoint {
    pub view: [f32; 3],
    /// GS screen coordinates, the space `XYOFFSET` is expressed in.
    pub screen: Option<[f32; 2]>,
    /// Screen coordinates relative to `viewport_min` — pixels inside the draw
    /// target, which is what `XYOFFSET` subtracts.
    pub draw: Option<[f32; 2]>,
    /// Inside the `+0x290`..`+0x2A0` rectangle, and in front of the eye.
    pub inside: bool,
    pub behind: bool,
}

impl CameraProjection {
    fn row(matrix: &[f32; 16], row: usize, point: [f32; 3]) -> f32 {
        matrix[row * 4] * point[0]
            + matrix[row * 4 + 1] * point[1]
            + matrix[row * 4 + 2] * point[2]
            + matrix[row * 4 + 3]
    }

    /// Project one world position. This is a **position-only** test: the engine
    /// exposes no per-character bounding sphere (see the module header), so a
    /// character whose origin is outside the rectangle may still have drawn
    /// geometry inside it.
    pub fn project(&self, world: [f32; 3]) -> ProjectedPoint {
        let view = [
            Self::row(&self.view, 0, world),
            Self::row(&self.view, 1, world),
            Self::row(&self.view, 2, world),
        ];
        // A depth of zero, negative or NaN is behind the eye or unusable; the
        // screen matrix's divisor is view-space `z` and is never divided by
        // one of those.
        if view[2] <= 0.0 || view[2].is_nan() {
            return ProjectedPoint {
                view,
                screen: None,
                draw: None,
                inside: false,
                behind: true,
            };
        }
        let sx = (self.screen[0] * view[0] + self.screen[1] * view[1] + self.screen[2] * view[2])
            / view[2];
        let sy = (self.screen[4] * view[0] + self.screen[5] * view[1] + self.screen[6] * view[2])
            / view[2];
        let inside = (self.viewport_min[0]..=self.viewport_max[0]).contains(&sx)
            && (self.viewport_min[1]..=self.viewport_max[1]).contains(&sy);
        ProjectedPoint {
            view,
            screen: Some([sx, sy]),
            draw: Some([sx - self.viewport_min[0], sy - self.viewport_min[1]]),
            inside,
            behind: false,
        }
    }

    /// The draw target's size, `+0x2A0 − +0x290`.
    pub fn draw_size(&self) -> [f32; 2] {
        [
            self.viewport_max[0] - self.viewport_min[0],
            self.viewport_max[1] - self.viewport_min[1],
        ]
    }

    pub fn draw_to_frame(&self, draw: [f32; 2], frame: [f32; 2]) -> [f32; 2] {
        let size = self.draw_size();
        [draw[0] * frame[0] / size[0], draw[1] * frame[1] / size[1]]
    }
}
