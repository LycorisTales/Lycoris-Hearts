use super::*;

#[derive(Default)]
struct ParameterHost {
    calls: Vec<(u32, u32, u32, Option<u32>)>,
}
impl ScriptHost for ParameterHost {
    fn script_address(
        &mut self,
        _mode: u8,
        _script: u32,
        _character: u16,
        _variant: u16,
    ) -> io::Result<Option<Arc<[u8]>>> {
        Ok(None)
    }
    fn load_script_file(&mut self, _id: i32) -> io::Result<()> {
        Ok(())
    }
    fn request(&mut self, _request: EngineRequest) -> io::Result<()> {
        Ok(())
    }
    fn diagnostic(&mut self, _event: DiagnosticEvent) {}
    fn character_parameter(
        &mut self,
        character: u32,
        variant: u32,
        code: u32,
        store: Option<u32>,
    ) -> Option<u32> {
        self.calls.push((character, variant, code, store));
        Some(0)
    }
}

/// Command 0x14: a zero character number takes the slot's default status and
/// character before the abstract character is resolved, so event 805/1's win
/// store on default 9953 reaches the opponent packed in local 1000.
#[test]
fn command_14_zero_character_resolves_default_abstraction() -> io::Result<()> {
    // Event 805/1 +1B0: set_value(character=0, property=0x1E, value=1).
    let words = [
        0x0144_5645u32,
        0,
        0,
        0x8000_0314,
        0x0000_0f20,
        0x1e00_0000,
        1,
        0,
    ];
    let payload: Arc<[u8]> = Arc::from(
        words
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    let mut slots = interpreter.slots_snapshot();
    let slot = &mut slots[0];
    slot.defaults.status = 1;
    slot.defaults.character = 9953;
    slot.values.local[0] = 304 | (5 << 16);
    slot.script_number = 1;
    slot.payload = Some(payload);
    slot.cursor = Cursor(Some(12));
    interpreter.restore_slots(slots)?;
    let mut host = ParameterHost::default();
    interpreter.run(&mut host)?;
    assert_eq!(host.calls.last(), Some(&(304, 5, 30, Some(1))));
    Ok(())
}

/// A character script copies its character's halt byte into its pause byte
/// every Run; when the character is not found the old pause byte stands.
#[test]
fn a_missing_character_leaves_its_script_paused() -> io::Result<()> {
    let mut interpreter =
        Interpreter::new(EventFlags::from_words([0; 256]), EngineRandom::from_seed(1));
    {
        let slot = interpreter.slot_mut(3).unwrap();
        slot.cursor = crate::script::Cursor(Some(0x10));
        slot.defaults.status = 2;
        slot.defaults.character = 1062;
        slot.values.mode |= 16;
        slot.pause_mask = 1;
    }
    let mut host = ParameterHost::default();
    interpreter.run(&mut host)?;
    let slot = &interpreter.slots()[3];
    assert_eq!(slot.pause_mask, 1);
    assert_eq!(slot.cursor, crate::script::Cursor(Some(0x10)));
    Ok(())
}
