use super::*;

impl crate::world::World {
    pub(crate) fn run_camp_input_for_test(
        &mut self,
        _interpreter: &mut Interpreter,
        pad: Ps2PadState,
        sync: f32,
    ) -> io::Result<()> {
        self.game_mode.menu.tick_animation(sync);
        self.game_mode.menu.run_idle(pad.held, sync);
        if self.game_mode.menu.kind == 4 {
            self.run_map_camp(pad, pad.held & 0x00f0, pad.pressed & 0x00f0, sync)?;
        }
        Ok(())
    }
}
