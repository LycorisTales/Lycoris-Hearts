use super::*;
use crate::animation_colour::{ColourControllerTrack, ColourModelLayout, ControllerChannel};
use std::{io, sync::Arc};

fn channel(flag: u8) -> ControllerChannel {
    ControllerChannel {
        type_id: 1,
        selector: 0,
        axis: 0,
        per_object_flag: flag,
        parameter_kind: 0,
        key_count: 1,
        parameter: Vec::new(),
    }
}
fn track(channels: Vec<ControllerChannel>) -> ColourControllerTrack {
    ColourControllerTrack {
        name: [0; 16],
        name_hash: 0,
        lookup_name: false,
        channels,
    }
}
#[test]
fn root_only_selects_exact_target_in_native_entry_order_and_first_apply() -> io::Result<()> {
    let layout = Arc::new(ColourModelLayout { nodes: Vec::new() });
    let mut model = ModelColourState::new(layout)?;
    model.main_tracks = Some(vec![
        track(vec![channel(0), channel(0x20)]),
        track(vec![channel(0)]),
    ]);
    model.main_entries = Some(vec![
        crate::animation_colour::ControllerEntry {
            track: 0,
            channel: 0,
            interface: ControllerInterface::Present,
            target: ControllerTarget::Node(0),
        },
        crate::animation_colour::ControllerEntry {
            track: 0,
            channel: 1,
            interface: ControllerInterface::Present,
            target: ControllerTarget::Differential,
        },
        crate::animation_colour::ControllerEntry {
            track: 1,
            channel: 0,
            interface: ControllerInterface::Present,
            target: ControllerTarget::Differential,
        },
    ]);
    assert_eq!(root_only_entries(&model, false), Ok(vec![(0, 1), (1, 0)]));
    assert_eq!(root_only_entries(&model, true), Ok(vec![(1, 0)]));
    model.main_tracks.as_mut().unwrap()[1].channels[0].type_id = 29;
    assert_eq!(root_only_entries(&model, true), Ok(vec![]));
    model.main_tracks.as_mut().unwrap()[1].channels[0].type_id = 36;
    assert_eq!(
        root_only_entries(&model, true),
        Err(RootEntryError::Type36RequiresNativeDispatch)
    );
    Ok(())
}
