use super::*;

#[derive(Default)]
struct Host {
    addresses: Vec<(u8, u32, u16, u16)>,
}
impl ScriptHost for Host {
    fn script_address(
        &mut self,
        mode: u8,
        script: u32,
        character: u16,
        variant: u16,
    ) -> io::Result<Option<Arc<[u8]>>> {
        self.addresses.push((mode, script, character, variant));
        Ok(None)
    }
    fn load_script_file(&mut self, _id: i32) -> io::Result<()> {
        Ok(())
    }
    fn request(&mut self, _request: EngineRequest) -> io::Result<()> {
        Ok(())
    }
    fn diagnostic(&mut self, _event: DiagnosticEvent) {}
}

/// USA Command_04 2CD6C8..2CD6E4: a start without arg bit4 resolves the
/// slot's raw default through GetAbstractionCharacterNumber, so 9953 selects
/// the actor packed in local1000 (Louis's post-battle mode-2 script 299).
#[test]
fn default_character_start_resolves_abstraction_locals() -> io::Result<()> {
    let words = [0x0144_5645u32, 0, 0, 0x0002_0104, 299, 0];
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
    let mut host = Host::default();
    interpreter.run(&mut host)?;
    assert_eq!(host.addresses, [(2, 299, 304, 5)]);
    Ok(())
}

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

/// USA Command_14 2CC650: a zero character number takes SCR_DATA+10/+12
/// before GetAbstractionCharacterNumber, so event 805/1's code030 win store
/// on default 9953 reaches the opponent packed in local1000.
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
