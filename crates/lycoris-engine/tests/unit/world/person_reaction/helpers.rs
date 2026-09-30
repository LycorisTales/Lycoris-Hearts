use super::*;

impl crate::world::World {
    pub(super) fn run_person_reactions(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: &mut Interpreter,
    ) -> io::Result<()> {
        self.refresh_person_script_ownership(interpreter);
        for number in 1..crate::person::PERSON_COUNT as u16 {
            self.run_person_reaction(assets, interpreter, number)?;
        }
        Ok(())
    }
}
