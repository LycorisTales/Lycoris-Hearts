use crate::common::{self, evd, header};

use lycoris_engine::{
    session::PlaybackSession,
    world::{EventAssets, PlaybackPolicy},
};
use std::{io, sync::Arc};

#[derive(Default)]
struct Scripts;

impl EventAssets for Scripts {
    fn event_script(&mut self, _file: i32, _script: u32) -> io::Result<Option<Arc<[u8]>>> {
        Ok(None)
    }
}

/// The obi's Run comes before the talk step (CRadiSceneAfter::Run
/// USA2C4CE0..2C4D80), and the talk step rebuilds its snapshot. The bars a
/// script raised must still be published on a Run with no talk.
#[test]
fn script_raised_bars_stay_published_on_runs_with_no_talk() -> io::Result<()> {
    let mut words = vec![0, 0];
    // Opcode 0x8a, argument 1: window 0x19 gets 5, 1 and 0x0B (raise).
    words.push(header(0x8a, 0, 1, false));
    for _ in 0..12 {
        words.push(header(0x0f, 0, 0, false));
    }
    let mut event = common::prepared(evd(&words));
    event.entry.file = 500;
    event.entry.script = 1;
    let mut options = common::session_options();
    options.policy = PlaybackPolicy::default();
    let mut session = PlaybackSession::start(event, Box::new(Scripts), options)?;
    for _ in 0..10 {
        session.run()?;
    }
    let world = session.world();
    assert!(world.messages.obi.running, "the script started the obi");
    let published = world.talk.snapshot.obi;
    assert!(published.running && published.visible);
    assert_eq!(published.ramp, world.messages.obi.ramp());
    assert!(published.ramp > 0.0);
    Ok(())
}
