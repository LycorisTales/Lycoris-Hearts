use lycoris_engine::world::item_parameters::{read, read_with_table};
use lycoris_formats::item_parameters::ItemParameters;
use std::io;

fn table() -> io::Result<(Vec<u8>, usize)> {
    let mut bytes = vec![0; 28 * 3 + 3];
    // Item 0, kind 1. Distinct metadata bits expose each getter separately.
    bytes[0x14] = 0x1f;
    bytes[0x15] = 0x87;
    bytes[0x16] = 0x08;
    bytes[0x18..0x1a].copy_from_slice(&0x0580u16.to_le_bytes());
    // Item 1, kind 2, with no metadata flags. Selector 5 returns -1.
    bytes[28 + 0x14] = 0x20;
    bytes[28 + 0x18..28 + 0x1a].copy_from_slice(&0x07ffu16.to_le_bytes());
    // Item 2 is the last whole record; the trailing three bytes are ignored.
    bytes[56 + 0x14] = 0x10;
    Ok((bytes, 3))
}

#[test]
fn missing_table_and_record_boundary_have_distinct_results() -> io::Result<()> {
    let (bytes, limit) = table()?;
    let table = ItemParameters::parse(&bytes, limit)?;
    assert_eq!(read(&table, 2, 0, false)?, 1);
    assert!(read(&table, 3, 0, false).is_err());
    assert!(read(&table, u32::MAX, 5, false).is_err());
    for code in 0..=5 {
        assert_eq!(read_with_table(None, 2, code, true)?, 0);
    }
    assert_eq!(read_with_table(None, 0x1234, 6, false)?, 0x1234);
    assert_eq!(read_with_table(None, 0x1234, 7, false)?, 0);
    assert_eq!(read(&table, 0x1234, 6, false)?, 0x1234);
    assert_eq!(read(&table, 0x1234, 7, false)?, 0);
    Ok(())
}

use crate::common;

use lycoris_core::GameBuild;
use lycoris_engine::{
    flags::EventFlags,
    interpreter::Interpreter,
    rng::EngineRandom,
    world::{EventAssets, PlaybackPolicy, World, WorldHost},
};
use std::sync::Arc;

struct ItemAssets {
    script: Arc<[u8]>,
    items: Option<Arc<[u8]>>,
}

impl EventAssets for ItemAssets {
    fn event_script(&mut self, _file: i32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        Ok((script == 1).then(|| self.script.clone()))
    }

    fn item_parameter_table(&mut self) -> io::Result<Option<Arc<[u8]>>> {
        Ok(self.items.clone())
    }
}

fn command_14_query(
    items: Option<Vec<u8>>,
    code: u32,
    item: u32,
    local_item: Option<u32>,
    flag_dc: bool,
) -> io::Result<u32> {
    // Assign source kind 4 (item parameter) to global event value 11.
    let mut words = vec![0, 0];
    words.extend(common::command(0x14, 0, &[0x410, 11, (code << 24) | item]));
    words.extend(common::command(0x0f, 0, &[]));
    let mut assets = ItemAssets {
        script: Arc::from(common::evd(&words)),
        items: items.map(Arc::from),
    };
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world.event_file = Some(1);
    let mut interpreter = Interpreter::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(19),
    );
    interpreter.set_script_number(
        &mut WorldHost {
            world: &mut world,
            assets: &mut assets,
        },
        1,
        1,
        0,
        0,
        0.0,
    )?;
    interpreter.values.global[11] = 0xaaaa;
    interpreter.flags.set(0xdc, flag_dc);
    if let Some(item) = local_item {
        interpreter.slot_mut(0).expect("caller").values.local[0] = item;
    }
    let result = interpreter.run(&mut WorldHost {
        world: &mut world,
        assets: &mut assets,
    });
    if result.is_err() {
        assert_eq!(
            interpreter.values.global[11], 0xaaaa,
            "strict gap preserves destination"
        );
    }
    result?;
    Ok(interpreter.values.global[11])
}

#[test]
fn command_14_reads_present_item_records_through_world_host() -> io::Result<()> {
    let (bytes, _) = table()?;
    for (code, expected) in [(0, 1), (1, 1), (2, 1), (3, 1), (4, 1), (5, 0xb)] {
        assert_eq!(
            command_14_query(Some(bytes.clone()), code, 0, None, false)?,
            expected
        );
    }
    assert_eq!(
        command_14_query(Some(bytes.clone()), 5, 1, None, false)?,
        u32::MAX
    );
    let mut flag_bytes = bytes.clone();
    flag_bytes[0x15] = 0b10;
    assert_eq!(
        command_14_query(Some(flag_bytes.clone()), 2, 0, None, false)?,
        1
    );
    assert_eq!(command_14_query(Some(flag_bytes), 2, 0, None, true)?, 0);
    // 9900 resolves through the executing script's local item slot.
    assert_eq!(
        command_14_query(Some(bytes.clone()), 0, 9900, Some(2), false)?,
        1
    );
    assert_eq!(command_14_query(Some(bytes), 6, 9900, Some(2), false)?, 2);
    Ok(())
}
