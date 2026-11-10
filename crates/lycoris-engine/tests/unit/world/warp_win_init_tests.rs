use super::*;
use crate::message::window::{Overlay, message};
use lycoris_core::GameBuild;

/// USA CWarpWindowManager::winInit 3A4780 runs from basestate_Init in the
/// window's first Run, not at START, and clears Radi+0x176 bit 5
/// (3A49D0..3A49E0); winEnd 3A40B0, from the destructor, sets it again.
#[test]
fn warp_win_init_runs_in_the_window_s_first_run() -> io::Result<()> {
    let mut world = World::new(GameBuild::Usa, PlaybackPolicy::default());
    world
        .messages
        .windows
        .set_overlay_running(Overlay::Field, true);
    world.application.flags_176 = 0x20;
    assert!(world.window_send(18, message::START, None));
    assert_eq!(world.application.flags_176 & 0x20, 0x20, "START alone");
    world.run_warp_win_init(&mut NoAssets)?;
    assert_eq!(world.application.flags_176 & 0x20, 0);
    // The window's Run leaves Init; winInit does not run a second time.
    world.messages.windows.run(1, 1.0, None, None);
    world.application.flags_176 |= 0x20;
    world.run_warp_win_init(&mut NoAssets)?;
    assert_eq!(world.application.flags_176 & 0x20, 0x20);
    world.application.flags_176 = 0;
    world.window_send(18, message::STOP, None);
    assert_eq!(world.application.flags_176 & 0x20, 0x20);
    Ok(())
}
