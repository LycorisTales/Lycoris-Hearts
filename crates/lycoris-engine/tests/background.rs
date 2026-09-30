use lycoris_engine::background::{BackgroundLoad, command_40};
use lycoris_formats::evd::Instruction;

#[test]
fn deletion_gates_detachment_and_preserves_partial_failure() -> std::io::Result<()> {
    use TeardownStage::*;
    use lycoris_engine::background::{BackgroundSlot, BackgroundSlots, TeardownStage};
    let mut slots = BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: 303,
        status: [0x40, 0x2000, 2, 0][index],
        flags: 3,
        resource: Some(index),
    }));
    let mut stages = Vec::new();
    assert_eq!(
        slots.delete_data(0, |stage, slot| {
            stages.push(stage);
            if stage == ReleaseFile {
                assert_eq!(slot.status, 0x2000);
            }
            Ok(())
        })?,
        0
    );
    assert_eq!(
        stages,
        [
            Detach { primary: true },
            ReleaseFile,
            ReleaseDecoded,
            ReleaseRaw
        ]
    );
    assert_eq!(slots.slots()[0].resource, None);
    assert_eq!(slots.slots()[0].status, 0);
    assert_eq!(slots.slots()[0].map, 0);
    assert_eq!(slots.slots()[0].flags, 0);
    stages.clear();
    assert!(
        slots
            .delete_data(1, |stage, _| {
                stages.push(stage);
                if stage == ReleaseDecoded {
                    return Err(std::io::Error::other("teardown failed"));
                }
                Ok(())
            })
            .is_err()
    );
    assert_eq!(stages, [ReleaseFile, ReleaseDecoded]);
    assert_eq!(slots.slots()[1].resource, Some(1));
    assert_eq!(slots.slots()[1].status, 0x2000);
    stages.clear();
    slots.delete_data(2, |stage, _| {
        stages.push(stage);
        Ok(())
    })?;
    assert_eq!(stages, [ReleaseFile, ReleaseRaw]);
    slots.delete_data(3, |_, _| unreachable!())?;
    assert_eq!(slots.slots()[3].resource, Some(3));
    assert_eq!(slots.delete_data(4, |_, _| unreachable!())?, -1);
    Ok(())
}

#[test]
fn ordinary_load_preserves_old_scene_until_resolution_and_distinguishes_failures()
-> std::io::Result<()> {
    use lycoris_engine::background::{BackgroundSlot, BackgroundSlots, LoadStart};
    use std::cell::RefCell;
    let mut slots = BackgroundSlots::from_slots(std::array::from_fn(|_| BackgroundSlot {
        map: 303,
        status: 4,
        flags: 0x81,
        resource: Some(509),
    }));
    let mut request = BackgroundLoad {
        slot: 0,
        map: 303,
        option: true,
    };
    assert_eq!(
        slots.load_ordinary::<u32>(
            request,
            |_| unreachable!(),
            |_, _| unreachable!(),
            |_| unreachable!()
        )?,
        1
    );
    assert_eq!(slots.slots()[0].flags, 0x83);
    request.map = 304;
    assert_eq!(
        slots.load_ordinary::<u32>(
            request,
            |_| Ok(None),
            |_, _| unreachable!(),
            |_| unreachable!()
        )?,
        -1
    );
    assert_eq!(slots.slots()[0].resource, Some(509));
    assert_eq!(slots.slots()[0].map, 303);
    let events = RefCell::new(Vec::new());
    assert_eq!(
        slots.load_ordinary(
            request,
            |map| {
                events.borrow_mut().push(0);
                assert_eq!(map, 304);
                Ok(Some(510))
            },
            |index, slot| {
                events.borrow_mut().push(1);
                assert_eq!(index, 0);
                assert_eq!(slot.resource.take(), Some(509));
                slot.flags = 0x40;
                Ok(())
            },
            |file| {
                events.borrow_mut().push(2);
                Ok(LoadStart::Started(file))
            }
        )?,
        0
    );
    assert_eq!(*events.borrow(), [0, 1, 2]);
    assert_eq!(slots.slots()[0].status, 2);
    assert_eq!(slots.slots()[0].flags, 0x42);
    assert_eq!(slots.slots()[0].resource, Some(510));
    // Full-width comparison must not treat a truncated map as a reuse.
    request.map = 0x10000 + 304;
    assert_eq!(
        slots.load_ordinary(
            request,
            |_| Ok(Some(1)),
            |_, _| Ok(()),
            |_| Ok(LoadStart::AllocationFailed)
        )?,
        -1
    );
    assert_eq!(slots.slots()[0].map, 304);
    assert_eq!(slots.slots()[0].status, 1);
    assert_eq!(slots.slots()[0].resource, None);
    request.map = 304;
    assert_eq!(
        slots.load_ordinary(
            request,
            |_| Ok(Some(1)),
            |_, _| Ok(()),
            |_| Ok(LoadStart::Rejected)
        )?,
        0
    );
    assert_eq!(slots.slots()[0].status, 1);
    assert!(matches!(
        slots
            .load_ordinary(
                request,
                |_| Ok(Some(1)),
                |_, _| Ok(()),
                |_| Err(std::io::Error::other("source changed"))
            ),
        Err(error) if error.kind() == std::io::ErrorKind::Other
    ));
    assert_eq!(slots.slots()[0].resource, None);
    request.slot = 4;
    assert_eq!(
        slots.load_ordinary::<u32>(
            request,
            |_| unreachable!(),
            |_, _| unreachable!(),
            |_| unreachable!()
        )?,
        -1
    );
    Ok(())
}

#[test]
fn load_poll_preserves_order_and_defers_retry_readiness() -> std::io::Result<()> {
    use lycoris_engine::background::{BackgroundSlot, BackgroundSlots};
    use std::cell::RefCell;
    let mut slots = BackgroundSlots::from_slots(std::array::from_fn(|index| BackgroundSlot {
        map: index as u16,
        status: [3, 2, 6, 4][index],
        flags: 9,
        resource: Some(index),
    }));
    let events = RefCell::new(Vec::new());
    slots.poll_loads(
        |index, slot| {
            events.borrow_mut().push((0, index));
            slot.status = 2;
            Ok(())
        },
        |index| {
            events.borrow_mut().push((1, *index));
            Ok(if *index == 2 { 4 } else { 0 })
        },
    )?;
    assert_eq!(*events.borrow(), [(0, 0), (1, 1), (1, 2)]);
    assert_eq!(
        slots.slots().each_ref().map(|slot| slot.status),
        [2, 2, 4, 4]
    );
    assert!(slots.slots().iter().all(|slot| slot.flags == 9));
    slots.poll_loads(|_, _| unreachable!(), |_| Ok(4))?;
    assert_eq!(slots.slots().each_ref().map(|slot| slot.status), [4; 4]);
    Ok(())
}

#[test]
fn background_masks_before_lookup_and_preserves_resolved_width() -> std::io::Result<()> {
    let bytes = 0x1234ffffu32.to_le_bytes();
    let mut command = Instruction {
        offset: 12,
        header: 0x807f0140,
        operands: &bytes,
    };
    assert_eq!(
        command_40(&command, |_| unreachable!())?,
        BackgroundLoad {
            slot: 3,
            map: 65535,
            option: false
        }
    );
    command.header = 0x80820140;
    assert_eq!(
        command_40(&command, |id| {
            assert_eq!(id, 65535);
            Ok(0xffffffff)
        })?,
        BackgroundLoad {
            slot: 2,
            map: 0xffffffff,
            option: false
        }
    );
    command.operands = &bytes[..3];
    assert!(command_40(&command, |_| unreachable!()).is_err());
    Ok(())
}
