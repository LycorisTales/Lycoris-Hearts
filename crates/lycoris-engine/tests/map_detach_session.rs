//! Session-level coverage for native map-script retirement during a map change.

use crate::common;
use common::{command, evd};
use lycoris_engine::{
    session::SessionState,
    world::{AudioRequestKind, EventAssets, PlaybackPolicy},
};
use std::{collections::BTreeMap, io, sync::Arc};

#[derive(Default)]
struct MapAssets {
    scripts: BTreeMap<(u32, u32), Arc<[u8]>>,
}

impl EventAssets for MapAssets {
    // This script-only fixture has no raw/header or environment controllers.
    common::background::empty_controller_fixture!();
    fn packing_file_size(&mut self, _: u16) -> io::Result<Option<u64>> {
        Ok(Some(0))
    }
    fn map_script(&mut self, map: u32, script: u32) -> io::Result<Option<Arc<[u8]>>> {
        Ok(self.scripts.get(&(map, script)).cloned())
    }
}

fn script(commands: impl IntoIterator<Item = Vec<u32>>) -> Arc<[u8]> {
    let mut words = vec![0, 0];
    words.extend(commands.into_iter().flatten());
    Arc::from(evd(&words))
}

#[test]
fn changing_maps_retires_the_old_maps_looping_day_night_script() -> io::Result<()> {
    let mut assets = MapAssets::default();
    assets.scripts.insert(
        (740, 0),
        script([
            command(0x04, 0x03, &[297]),
            command(0x70, 0x00, &[0x61a8_0007, 30]),
            command(0x71, 0x00, &[]),
            command(0x00, 0, &[]),
        ]),
    );
    assets
        .scripts
        .insert((740, 297), script([command(0x02, 0, &[0x00ff_fffe])]));
    assets.scripts.insert(
        (754, 0),
        Arc::from(evd(&{
            let mut words = vec![0, 0];
            // USA map754/file960 script 0 offsets 384..428. If mode-3
            // script 297 is absent, the inverted guard branches to SetBgm 0.
            // A stale map740/297 falls through, its duplicate start is a
            // no-op, and the following jump skips the silence request.
            words.push(common::header(0x02, 3, 0, true));
            words.extend([0x8a00_0004, 0x0300_0000, 0x9000_0129]);
            words.push(common::header(0x04, 1, 3, true));
            words.push(297);
            words.push(common::header(0x02, 1, 0, true));
            words.push(4);
            words.push(common::header(0x70, 2, 0, true));
            words.extend([0x61a8_0000, 30]);
            words.push(common::header(0x71, 0, 0, true));
            words.extend(command(0x00, 0, &[]));
            words
        })),
    );

    let mut route = vec![0, 0];
    route.extend(command(0x40, 0x00, &[740]));
    route.extend(command(0x42, 0x02, &[]));
    route.extend(command(0x40, 0x01, &[754]));
    route.extend(command(0x44, 0x33, &[]));
    route.extend(command(0x00, 0, &[]));

    let mut session = common::session_with(
        evd(&route),
        assets,
        lycoris_core::GameBuild::Usa,
        PlaybackPolicy::default(),
    )?;
    let outcomes = session.advance(120)?;

    assert_eq!(session.world().map.displayed, Some(754));
    assert!(session.world().map.transition.is_none());
    assert!(matches!(session.state(), SessionState::Completed));
    assert!(
        session
            .interpreter()
            .slots()
            .iter()
            .all(|slot| slot.mode() != 3 || slot.script_number != 297),
        "map 740's looping script 297 survived DetachData"
    );
    let bgm_sets = outcomes
        .iter()
        .flat_map(|outcome| outcome.audio.requests.iter())
        .filter_map(|request| match request.kind {
            AudioRequestKind::BgmSet {
                music, field_08, ..
            } => Some((music, field_08)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(bgm_sets.first(), Some(&(7, 30)));
    assert_eq!(
        bgm_sets.last(),
        Some(&(0, 30)),
        "map 754's source-shaped script 297 guard skipped its silence request"
    );
    Ok(())
}
