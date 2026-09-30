use lycoris_engine::live_world::{
    CHARACTER_SLOTS, CHARACTER_STRIDE, CameraProjection, DEBUG_PROFILE, EE_RAM_BYTES, LiveWorld,
    RETAIL_PROFILE, character_file,
};
use lycoris_formats::catalog::Category;
use std::io;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

// ---------------------------------------------------------------------------
// A synthetic EE image
// ---------------------------------------------------------------------------

const MANAGER: u32 = 0x0070_0000;
const ARRAY: u32 = 0x0071_0000;
const NODE: u32 = 0x0072_0000;
const ANIM: u32 = 0x0073_0000;
const EQUIP_MANAGER: u32 = 0x0074_0000;
const EQUIP_LIST: u32 = 0x0075_0000;
const EQUIP_ELEMENT: u32 = 0x0075_0100;
const EQUIP_VTABLE: u32 = 0x0076_0000;
const BACKGROUND: u32 = 0x0077_0000;
const MODEL_HANDLER: u32 = 0x0078_0000;
const PARKED_BLOCK: u32 = 0x0079_0000;
const CONTROLLER: u32 = 0x007A_0000;
const ATTR_DATA: u32 = 0x007B_0000;

/// `gpCharaManager` and `gpBackGround`, the two globals the reader needs.
const GP_CHARA_MANAGER: u32 = 0x003B_2CF8;
const GP_BACKGROUND: u32 = 0x003B_2CE8;

struct Planter(Vec<u8>);

impl Planter {
    fn new() -> Self {
        Self(vec![0u8; EE_RAM_BYTES])
    }
    fn at(&mut self, address: u32, length: usize) -> io::Result<&mut [u8]> {
        let base = (address & 0x01FF_FFFF) as usize;
        self.0
            .get_mut(base..base + length)
            .ok_or_else(|| invalid("planted address outside EE RAM"))
    }
    fn u8(&mut self, address: u32, value: u8) -> io::Result<()> {
        self.at(address, 1)?[0] = value;
        Ok(())
    }
    fn u16(&mut self, address: u32, value: u16) -> io::Result<()> {
        self.at(address, 2)?.copy_from_slice(&value.to_le_bytes());
        Ok(())
    }
    fn u32(&mut self, address: u32, value: u32) -> io::Result<()> {
        self.at(address, 4)?.copy_from_slice(&value.to_le_bytes());
        Ok(())
    }
    fn f32(&mut self, address: u32, value: f32) -> io::Result<()> {
        self.u32(address, value.to_bits())
    }
    fn bytes(&mut self, address: u32, value: &[u8]) -> io::Result<()> {
        self.at(address, value.len())?.copy_from_slice(value);
        Ok(())
    }
}

fn plant_build(memory: &mut Planter, debug: bool) -> io::Result<()> {
    let profile = if debug {
        &DEBUG_PROFILE
    } else {
        &RETAIL_PROFILE
    };
    for (index, word) in profile.probe_words.iter().enumerate() {
        memory.u32(profile.probe_address + (index as u32) * 4, *word)?;
    }
    memory.bytes(0x0001_0000, b"cdrom0:\\SLUS_212.62;1\0")
}

/// A whole live world: two characters, one of them the weapon the first has
/// equipped, with a placement node, an animation and an equipment element.
fn plant_world() -> io::Result<Vec<u8>> {
    let mut memory = Planter::new();
    plant_build(&mut memory, true)?;

    // gpBackGround: the displayed map id is the u16 at +0x04.
    memory.u32(GP_BACKGROUND, BACKGROUND)?;
    memory.u16(BACKGROUND + 0x04, 312)?;

    memory.u32(GP_CHARA_MANAGER, MANAGER)?;
    memory.u32(MANAGER + 0x0C, 0x0015_FD40)?;
    memory.u32(MANAGER + 0x10, 2)?;
    memory.u32(MANAGER + 0x14, ARRAY)?;
    memory.u32(MANAGER + 0x18, 0x0070_1000)?;
    memory.u32(MANAGER + 0x1C, 0x0070_2000)?;
    memory.u32(MANAGER, EQUIP_MANAGER)?;
    memory.u32(EQUIP_MANAGER, MANAGER)?;
    memory.u32(EQUIP_MANAGER + 0x04, EQUIP_VTABLE)?;
    memory.u32(EQUIP_VTABLE + 0x40, 0x002A_D680)?;
    memory.u32(EQUIP_VTABLE + 0x44, 0x5000_2800)?;

    // Slot 0: Jack. Flags 0x4E is the value every gameplay savestate holds for
    // a rendered, floor-following character — bit 0 clear, bits 1..3 set.
    memory.u32(ARRAY, 1)?;
    memory.u32(ARRAY + 0x04, 0x0000_0064)?;
    memory.u8(ARRAY + 0x08, 1)?;
    memory.u8(ARRAY + 0x09, 0)?;
    memory.u8(ARRAY + 0x0A, 0x4E)?;
    for lane in 0..3u32 {
        memory.f32(ARRAY + 0x10 + lane * 4, 0.25 * (lane as f32 + 1.0))?;
        memory.f32(ARRAY + 0x20 + lane * 4, 0.5 * (lane as f32 + 1.0))?;
    }
    memory.u32(ARRAY + 0x58, MODEL_HANDLER)?;
    memory.u32(ARRAY + 0x5C, NODE)?;
    memory.u32(ARRAY + 0x70, ATTR_DATA)?;
    memory.u32(ARRAY + 0x74, ANIM)?;

    let second = ARRAY + CHARACTER_STRIDE;
    memory.u32(second, 3154)?;
    memory.u8(second + 0x0A, 0x50)?;

    // The placement node.
    memory.u8(NODE + 0x0F, 1)?;
    memory.f32(NODE + 0x20, 10.0)?;
    memory.f32(NODE + 0x24, 20.0)?;
    memory.f32(NODE + 0x28, 30.0)?;
    memory.f32(NODE + 0x2C, 1.0)?;
    memory.f32(NODE + 0x30, 0.0)?;
    memory.f32(NODE + 0x34, -0.625)?;
    memory.f32(NODE + 0x38, 0.0)?;
    memory.f32(NODE + 0x3C, 0.78125)?;
    for lane in 0..4u32 {
        memory.f32(NODE + 0x40 + lane * 4, 1.0)?;
    }

    memory.f32(NODE + 0x90, 1.0)?;
    memory.f32(NODE + 0xA4, 1.0)?;
    memory.f32(NODE + 0xB8, 1.0)?;
    memory.f32(NODE + 0x9C, 205.25)?;
    memory.f32(NODE + 0xAC, 2070.0)?;
    memory.f32(NODE + 0xBC, -2860.0)?;
    memory.f32(NODE + 0x200, 1.0)?;
    memory.u16(NODE + 0x20C, 0x01FF)?;
    memory.u16(NODE + 0x6C, 0x0050)?;
    memory.u32(NODE + 0x208, 0)?;
    memory.f32(NODE + 0x1DC, 1.0)?;
    memory.f32(NODE + 0x1EC, 1.0)?;
    for lane in 0..4u32 {
        memory.f32(NODE + 0x1F0 + lane * 4, 1.0)?;
    }

    // The animation: modelling in slot 0, an animation package in slot 1, a
    // running block with a ten-frame blend and one parked block behind it.
    memory.u32(ANIM + 0x10, 0x00C0_0000)?;
    memory.u16(ANIM + 0x18, 1025)?;
    memory.u32(ANIM + 0x20, 0x00C1_0000)?;
    memory.u16(ANIM + 0x28, 2049)?;
    memory.u8(ANIM + 0x91, 0x03)?;
    memory.u32(ANIM + 0x94, CONTROLLER)?;
    memory.f32(ANIM + 0x98, -4.0)?;
    memory.f32(ANIM + 0x9C, 1.0)?;
    memory.u32(ANIM + 0xA4, PARKED_BLOCK)?;
    memory.u32(ANIM + 0xC0, 0x0300_0014)?;
    memory.u32(ANIM + 0xC4, 0x000C_0001)?;
    memory.u32(ANIM + 0xC8, 0xFFFF_FFFF)?;
    memory.f32(ANIM + 0xCC, 0.0)?;
    memory.f32(ANIM + 0xD0, 120.0)?;
    memory.f32(ANIM + 0xD4, 1.0)?;
    memory.f32(ANIM + 0xD8, 10.0)?;
    memory.f32(ANIM + 0x1A0, 1.5)?;
    memory.f32(ANIM + 0x1B0, 2.5)?;
    memory.u16(ANIM + 0x2F0, 1)?;
    memory.u16(ANIM + 0x2F2, 2)?;
    memory.u32(ANIM + 0x300, 0x0055_C3A0)?;
    memory.u32(PARKED_BLOCK, 0x0100_0002)?;
    memory.u32(PARKED_BLOCK + 0x04, 0)?;
    memory.u32(PARKED_BLOCK + 0x08, 0)?;
    memory.f32(PARKED_BLOCK + 0x14, 1.0)?;
    memory.f32(PARKED_BLOCK + 0x18, 0.0)?;
    memory.u32(CONTROLLER + 0x38, 220)?;
    memory.f32(CONTROLLER + 0x64, 120.0)?;

    // The equipment: slot 0's list holds one element carrying weapon 3154 and
    // the character it created, which is slot 1 of the manager's own array.
    memory.u32(EQUIP_MANAGER + 0x20, EQUIP_LIST)?;
    memory.u32(EQUIP_LIST, EQUIP_ELEMENT)?;
    memory.u32(EQUIP_ELEMENT, EQUIP_LIST)?;
    memory.u16(EQUIP_ELEMENT + 0x10, 3154)?;
    memory.u32(EQUIP_ELEMENT + 0x14, second)?;

    Ok(memory.0)
}

#[test]
fn a_planted_manager_round_trips_every_published_offset() -> io::Result<()> {
    let memory = plant_world()?;
    let world = LiveWorld::read(&memory, "debug")?;

    assert_eq!(world.build, "debug");
    assert_eq!(world.evidence.boot_path, "SLUS_212.62 (USA disc)");
    assert_eq!(world.map.map_id, Some(312));
    assert_eq!(
        world.map.map_file_number,
        Some(518),
        "GetMapFileNumber: 312 + 206"
    );
    assert_eq!(world.manager.address, MANAGER);
    assert_eq!(world.manager.class_id, 0x0015_FD40);
    assert_eq!(world.manager.scan_bound, 2);
    assert_eq!(world.manager.slot_array, ARRAY);
    assert_eq!(world.manager.sub_managers.len(), 1);
    assert_eq!(world.manager.equipment_manager, Some(EQUIP_MANAGER));
    assert_eq!(world.live_count(), 2);
    assert_eq!(world.visible_count(), 1, "only slot 0 has a model handler");

    let jack = world
        .characters
        .first()
        .ok_or_else(|| invalid("no character in slot 0"))?;
    assert_eq!(jack.slot, 0);
    assert_eq!(jack.address, ARRAY);
    assert_eq!(jack.number, 1);
    assert_eq!(jack.packed, 0x64);
    assert_eq!(jack.modelling_member, 1);
    assert_eq!(jack.halt_flags, 0);
    assert_eq!(jack.flags, 0x4E);
    assert!(!jack.no_render);
    assert!(jack.differential_motion);
    assert!(jack.hierarchy_transform);
    assert!(jack.floor_follow);
    assert!(jack.within_scan_bound);
    assert!(jack.visible());
    assert_eq!(jack.model_handler, MODEL_HANDLER);
    assert_eq!(jack.attr_data, ATTR_DATA);
    assert_eq!(jack.root_differ[0], 0.25);
    assert_eq!(jack.rotation_differ[2], 1.5);

    let file = jack
        .file
        .as_ref()
        .ok_or_else(|| invalid("character 1 has no catalog group"))?;
    assert_eq!(file.category, Category::Character);
    assert_eq!(file.group, 0);
    assert_eq!(file.disk, 1207, "entity file lookup group 0: 1206 + 1");

    let node = jack
        .placement
        .as_ref()
        .ok_or_else(|| invalid("character 1 has no placement"))?;
    assert_eq!(node.node, NODE);
    assert_eq!(node.node_type, 1);
    assert_eq!(node.world_position, [205.25, 2070.0, -2860.0]);
    assert_eq!(node.local_position, [10.0, 20.0, 30.0, 1.0]);
    assert_eq!(node.rotation_quaternion[3], 0.78125, "w lives at +0x3C");
    assert_eq!(node.scale, [1.0; 4]);
    assert_eq!(node.visibility, 1.0);
    assert_eq!(node.visibility_flags, 0x01FF);
    assert_eq!(node.draw_flags, 0x0050);
    assert_eq!(node.parent, 0);
    assert_eq!(
        node.object_matrix[3], 205.25,
        "translation is the w lane of row 0"
    );
    assert_eq!(node.pivot_scale, [1.0; 4]);

    let animation = jack
        .animation
        .as_ref()
        .ok_or_else(|| invalid("character 1 has no animation"))?;
    assert_eq!(animation.address, ANIM);
    assert_eq!(animation.flags, 0x03);
    assert_eq!(
        animation.frame_counter, -4.0,
        "a negative counter is a live blend"
    );
    assert_eq!(animation.counter_multiplier, 1.0);
    assert_eq!(animation.data_slots.len(), 2);
    assert_eq!(animation.data_slots[0].packed_set, 1025);
    assert_eq!(animation.data_slots[0].kind, 1);
    assert_eq!(animation.data_slots[0].member, 1);
    assert_eq!(animation.data_slots[1].kind, 2);
    assert_eq!(animation.running.clip_word, 0x0300_0014);
    assert_eq!(animation.running.animation_slot, 3);
    assert_eq!(animation.running.clip_index, 0x14);
    assert_eq!(animation.running.kods_member, 0x28, "index * 2");
    assert_eq!(animation.running.repeat, -1, "0xFFFFFFFF loops for ever");
    assert_eq!(animation.running.end_frame, 120.0);
    assert_eq!(animation.running.blend_frames, 10.0);
    assert_eq!(animation.parked.len(), 1);
    assert_eq!(animation.parked[0].address, Some(PARKED_BLOCK));
    assert_eq!(animation.parked[0].animation_slot, 1);
    assert_eq!(animation.parked[0].clip_index, 2);
    assert_eq!(
        animation.parked[0].blend_frames, 0.0,
        "the parked clip hard-cuts"
    );
    assert_eq!(animation.read_cursor, 1);
    assert_eq!(animation.write_cursor, 2);
    assert_eq!(animation.controller, CONTROLLER);
    assert_eq!(animation.controller_entries, Some(220));
    assert_eq!(animation.controller_length, Some(120.0));
    assert_eq!(animation.root_position_delta[0], 1.5);
    assert_eq!(animation.root_rotation_delta[0], 2.5);

    assert_eq!(jack.equipment.len(), 1);
    let weapon = &jack.equipment[0];
    assert_eq!(weapon.element, EQUIP_ELEMENT);
    assert_eq!(weapon.index, 0);
    assert_eq!(weapon.model_number, 3154);
    assert_eq!(weapon.character, ARRAY + CHARACTER_STRIDE);
    assert_eq!(weapon.character_slot, Some(1));

    let carrier = world
        .characters
        .get(1)
        .ok_or_else(|| invalid("no character in slot 1"))?;
    assert_eq!(carrier.number, 3154);
    assert_eq!(
        carrier.file.as_ref().map(|file| file.category),
        Some(Category::Weapon)
    );
    assert!(!carrier.visible(), "slot 1 has no model handler");
    assert!(world.diagnostics.is_empty(), "{:?}", world.diagnostics);
    Ok(())
}

/// Every error path below refuses through `refused`, which never unwraps: a
/// read that unexpectedly succeeded is an assertion failure naming the case.
fn refused(result: io::Result<LiveWorld>, case: &str) -> io::Result<String> {
    match result {
        Ok(_) => Err(invalid(&format!("{case} was accepted; it must be refused"))),
        Err(error) => Ok(error.to_string()),
    }
}

#[test]
fn an_image_that_is_not_thirty_two_mib_is_refused() -> io::Result<()> {
    let text = refused(LiveWorld::read(&[0u8; 64], "debug"), "a 64-byte image")?;
    assert!(text.contains("EE RAM is exactly"), "{text}");
    Ok(())
}

#[test]
fn a_dump_whose_code_is_not_the_declared_build_is_refused() -> io::Result<()> {
    let memory = plant_world()?;
    let text = refused(
        LiveWorld::read(&memory, "usa"),
        "a debug dump declared as usa",
    )?;
    assert!(
        text.contains("this dump's code is the debug build"),
        "{text}"
    );
    Ok(())
}

#[test]
fn a_retail_dump_is_identified_and_then_refused() -> io::Result<()> {
    let mut memory = Planter::new();
    plant_build(&mut memory, false)?;
    let text = refused(LiveWorld::read(&memory.0, "usa"), "a retail dump")?;
    assert!(text.contains("source build usa"), "{text}");
    assert!(
        text.contains("unsupported for reference-memory decoding"),
        "{text}"
    );
    Ok(())
}

#[test]
fn a_dump_with_no_build_signature_is_refused() -> io::Result<()> {
    let memory = vec![0u8; EE_RAM_BYTES];
    let text = refused(LiveWorld::read(&memory, "debug"), "a blank image")?;
    assert!(text.contains("no build signature"), "{text}");
    Ok(())
}

#[test]
fn a_manager_whose_class_id_word_is_wrong_is_refused() -> io::Result<()> {
    let mut memory = Planter(plant_world()?);
    memory.u32(MANAGER + 0x0C, 0x0000_0000)?;
    let text = refused(LiveWorld::read(&memory.0, "debug"), "a wrong class-id word")?;
    assert!(text.contains("class-id word"), "{text}");
    Ok(())
}

#[test]
fn the_catalog_groups_answer_for_every_shipped_entity_band() -> io::Result<()> {
    for (number, category, disk) in [
        (1u32, Category::Character, 1207u32),
        (1024, Category::Character, 1535),
        (2213, Category::Object, 1901),
        (3154, Category::Weapon, 2093),
        (4014, Category::Effect, 2140),
    ] {
        let file = character_file(number)
            .ok_or_else(|| invalid("a shipped entity id fell outside every group"))?;
        assert_eq!(file.category, category, "entity {number}");
        assert_eq!(file.disk, disk, "entity {number}");
    }
    // 9900 is the script's abstraction code, not an entity: no group holds it.
    assert!(character_file(9900).is_none());
    assert!(character_file(0).is_none());
    Ok(())
}

// ---------------------------------------------------------------------------
// Real assets: the software-renderer savestates
// ---------------------------------------------------------------------------

fn ee_memory(stem: &str) -> io::Result<Vec<u8>> {
    crate::common::references::read(&format!("{stem}/eeMemory.bin"))
}

/// Pull `"name": [a, b, c]` out of a pretty-printed report.
///
/// `lycoris-engine` has no JSON dependency, so this reads the two reference
/// reports the assertions need with the smallest thing that can: find the key,
/// take the bracketed list after it, parse each element. A missing key, a short
/// list or an unparsable element is an error, never a substituted default.
fn json_floats(text: &str, key: &str, count: usize) -> io::Result<Vec<f32>> {
    let needle = format!("\"{key}\"");
    let start = text
        .find(&needle)
        .ok_or_else(|| invalid(&format!("the report has no {needle}")))?;
    let open = text[start..]
        .find('[')
        .ok_or_else(|| invalid(&format!("{needle} is not an array")))?
        + start;
    let close = text[open..]
        .find(']')
        .ok_or_else(|| invalid(&format!("{needle} is unterminated")))?
        + open;
    let values: Vec<f32> = text[open + 1..close]
        .split(',')
        .map(|piece| {
            piece
                .trim()
                .parse::<f32>()
                .map_err(|_| invalid(&format!("{needle} holds a non-number")))
        })
        .collect::<io::Result<Vec<f32>>>()?;
    if values.len() < count {
        return Err(invalid(&format!(
            "{needle} has {} entries, {count} are needed",
            values.len()
        )));
    }
    Ok(values)
}

/// Pull `"name": 123` out of a pretty-printed report, starting at `from`.
fn json_number(text: &str, key: &str, from: usize) -> io::Result<f32> {
    let needle = format!("\"{key}\"");
    let start = text[from..]
        .find(&needle)
        .ok_or_else(|| invalid(&format!("the report has no {needle}")))?
        + from
        + needle.len();
    let rest = text[start..]
        .trim_start()
        .strip_prefix(':')
        .ok_or_else(|| invalid(&format!("{needle} has no value")))?
        .trim_start();
    let end = rest
        .find([',', '\n', '}'])
        .ok_or_else(|| invalid(&format!("{needle} is unterminated")))?;
    rest[..end]
        .trim()
        .parse::<f32>()
        .map_err(|_| invalid(&format!("{needle} holds a non-number")))
}

/// Read a reference camera projection.
fn camera(stem: &str) -> io::Result<CameraProjection> {
    let path = crate::common::references::path(&format!("{stem}/camera.json"))?;
    let text = std::fs::read_to_string(&path)?;
    let view = json_floats(&text, "view_matrix_2c0", 16)?;
    let screen = json_floats(&text, "screen_matrix_300", 16)?;
    let min = json_floats(&text, "viewport_min_290", 2)?;
    let max = json_floats(&text, "viewport_max_2a0", 2)?;
    let mut projection = CameraProjection {
        view: [0.0; 16],
        screen: [0.0; 16],
        viewport_min: [min[0], min[1]],
        viewport_max: [max[0], max[1]],
    };
    projection.view.copy_from_slice(&view[..16]);
    projection.screen.copy_from_slice(&screen[..16]);
    Ok(projection)
}

#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn map312_puts_jack_inside_the_frames_estimated_character_region() -> io::Result<()> {
    let memory = ee_memory("rail-camera")?;
    let projection = camera("rail-camera")?;
    let mask = crate::common::references::path("rail-camera/mask.json")?;
    let mask_text = std::fs::read_to_string(&mask)?;
    let region = mask_text
        .find("\"excluded_content_1\"")
        .ok_or_else(|| invalid("the mask has no excluded_content_1 region"))?;
    let (x, y) = (
        json_number(&mask_text, "x", region)?,
        json_number(&mask_text, "y", region)?,
    );
    let (width, height) = (
        json_number(&mask_text, "width", region)?,
        json_number(&mask_text, "height", region)?,
    );

    let world = LiveWorld::read(&memory, "debug")?;
    assert_eq!(world.map.map_id, Some(312));
    assert_eq!(world.live_count(), 4, "four live characters");
    let jack = world
        .characters
        .iter()
        .find(|character| character.number == 1)
        .ok_or_else(|| invalid("character 1 is not live in this savestate"))?;
    assert!(jack.visible(), "the console frame shows him");
    let node = jack
        .placement
        .as_ref()
        .ok_or_else(|| invalid("character 1 has no placement node"))?;

    let point = projection.project(node.world_position);
    assert!(!point.behind, "Jack is in front of the eye");
    assert!(
        point.inside,
        "Jack is inside the camera's own viewport rect"
    );
    let draw = point
        .draw
        .ok_or_else(|| invalid("no draw-target pixel for a point in front of the eye"))?;
    let pixel = projection.draw_to_frame(draw, [640.0, 224.0]);
    assert!(
        (x..x + width).contains(&pixel[0]) && (y..y + height).contains(&pixel[1]),
        "Jack projects to frame pixel ({:.1}, {:.1}); the heatmap's character \
         region is x {x}..{} y {y}..{}",
        pixel[0],
        pixel[1],
        x + width,
        y + height
    );

    // And the other three are where the report says: one more inside the
    // viewport, two outside it.
    let inside = world
        .characters
        .iter()
        .filter(|character| {
            character
                .placement
                .as_ref()
                .is_some_and(|node| projection.project(node.world_position).inside)
        })
        .count();
    assert_eq!(inside, 2, "Jack and the NPC in front of him");
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn state_five_holds_an_event_placed_character_set() -> io::Result<()> {
    let memory = ee_memory("scripted-camera")?;
    let world = LiveWorld::read(&memory, "debug")?;
    assert_eq!(world.map.map_id, Some(6));
    assert_eq!(world.map.map_file_number, Some(212));

    let numbers: Vec<u32> = world
        .characters
        .iter()
        .map(|character| character.number)
        .collect();
    assert_eq!(
        numbers,
        vec![1, 4014, 2213, 265, 280],
        "slot order: the player, the ground effect, a map object, an object \
         with no attached data, and the event's NPC"
    );

    for number in [1u32, 265, 280] {
        let file = character_file(number)
            .ok_or_else(|| invalid("an event-placed id fell outside every group"))?;
        assert_eq!(file.category, Category::Character, "entity {number}");
        assert_eq!(file.group, 0, "entity {number}");
    }

    assert_eq!(
        character_file(4014).map(|file| file.category),
        Some(Category::Effect)
    );
    assert_eq!(
        character_file(2213).map(|file| file.category),
        Some(Category::Object)
    );

    // Script-placed characters play from event animation slot 3. Field-idle
    // animations use slot 0 or 1.
    for number in [1u32, 280] {
        let character = world
            .characters
            .iter()
            .find(|character| character.number == number)
            .ok_or_else(|| invalid("an expected character is missing"))?;
        assert!(character.visible(), "entity {number} is drawn");
        let animation = character
            .animation
            .as_ref()
            .ok_or_else(|| invalid("an event-placed character has no character anim"))?;
        assert_eq!(
            animation.running.animation_slot, 3,
            "entity {number} plays out of the event animation slot"
        );
        assert!(
            animation.frame_counter > 0.0,
            "entity {number} is mid-clip, not blending"
        );
        assert!(
            animation
                .data_slots
                .iter()
                .any(|slot| slot.slot == 0 && slot.kind == 1),
            "entity {number} has a kind-1 modelling package in slot 0"
        );
    }

    for number in [2213u32, 265] {
        let character = world
            .characters
            .iter()
            .find(|character| character.number == number)
            .ok_or_else(|| invalid("an expected entity is missing"))?;
        assert!(!character.visible(), "entity {number} is not drawn");
    }
    assert_eq!(world.visible_count(), 3);
    Ok(())
}

/// Reference states retain their expected map and live character counts.
#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn every_software_renderer_state_reads_a_live_world() -> io::Result<()> {
    let states: [(&str, u16, usize); 11] = [
        ("field-two-actors", 6, 2),
        ("equipped-actors", 1, 10),
        ("interior-player", 754, 1),
        ("rail-camera", 312, 4),
        ("scripted-camera", 6, 5),
        ("scripted-fade", 6, 5),
        ("rail-camera-wide", 312, 3),
        ("night-field", 1, 2),
        ("title-scene", 490, 13),
        ("single-player", 995, 1),
        ("single-title-actor", 995, 1),
    ];
    for (stem, map_id, live) in states {
        let memory = ee_memory(stem)?;
        let world = LiveWorld::read(&memory, "debug")?;
        assert_eq!(world.map.map_id, Some(map_id), "{stem}");
        assert_eq!(world.live_count(), live, "{stem}");
        assert!(
            world.diagnostics.is_empty(),
            "{stem}: {:?}",
            world.diagnostics
        );
        assert!(
            world.manager.equipment_manager.is_some(),
            "{stem}: no CCharaEquipmentManager in the sub-manager list"
        );
        for character in &world.characters {
            assert!(character.number != 0, "{stem}: an empty slot was published");
            assert!(
                character.slot < CHARACTER_SLOTS,
                "{stem}: a slot outside the array"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires LYCORIS_ENGINE_REFERENCES"]
fn nuevo_npc_equipment_points_back_into_the_character_array() -> io::Result<()> {
    let memory = ee_memory("equipped-actors")?;
    let world = LiveWorld::read(&memory, "debug")?;
    let equipped: Vec<(u32, u16, usize)> = world
        .characters
        .iter()
        .flat_map(|character| {
            character.equipment.iter().filter_map(|model| {
                model
                    .character_slot
                    .map(|slot| (character.number, model.model_number, slot))
            })
        })
        .collect();
    assert_eq!(
        equipped,
        vec![(123, 3154, 7), (281, 3154, 8), (294, 3155, 9)],
        "three NPCs, each with the weapon character its element created"
    );
    for (_, model_number, slot) in equipped {
        let carrier = world
            .characters
            .iter()
            .find(|character| character.slot == slot)
            .ok_or_else(|| invalid("an equipment character is not a live slot"))?;
        assert_eq!(
            carrier.number,
            u32::from(model_number),
            "the created character's number is the element's model number"
        );
        assert_eq!(
            carrier.file.as_ref().map(|file| file.category),
            Some(Category::Weapon),
            "SetCharacterNumber only accepts 3001..3186"
        );
    }
    Ok(())
}
