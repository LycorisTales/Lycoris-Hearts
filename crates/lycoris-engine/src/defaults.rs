//! Default script target setters, debug 2E4330/2E4400 and Command15.
use lycoris_formats::{evd::Instruction, reader::Reader};
use std::io;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ScriptDefaults {
    pub status: u8,
    pub character: u16,
    pub variant: u16,
    pub object_name: [u8; 16],
}

impl ScriptDefaults {
    /// Caller supplies the current slot's cursor validity. The multi-slot owner
    /// must validate slot index before selecting this state.
    pub fn command_15(
        &mut self,
        command: &Instruction<'_>,
        has_cursor: bool,
        resolve: impl FnOnce(i32) -> io::Result<u32>,
    ) -> io::Result<i32> {
        if command.opcode() != 0x15 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected Command15",
            ));
        }
        let reader = Reader::new(command.operands);
        let read = |offset| {
            reader
                .u32(offset)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
        };
        let active = self.status & 0x40 != 0 || has_cursor;
        let mut offset = 0;
        if command.argument() & 1 != 0 {
            let raw = read(0)?;
            offset = 4;
            let value = if command.argument() & 128 != 0 {
                resolve(raw as i32)?
            } else {
                raw
            };
            let character = value as u16;
            let variant = ((value >> 16) & 255) as u16;
            // USA SetDefaultCharacter 2C69A0..2C69B4 skips the store in
            // script modes 2/4 and Command_15 still sets the object name
            // (2CC128); the DEBUG build's error 0x1ca (2E4480) is not in USA.
            if active
                && (self.character != character || self.variant != variant)
                && !matches!(self.status & 15, 2 | 4)
            {
                self.character = character;
                self.variant = variant;
            }
        }
        if command.argument() & 2 != 0 {
            let is_null = read(offset)? == 0;
            if active {
                self.object_name = [0; 16];
                if is_null {
                    self.status &= !128;
                } else {
                    for index in 0..16 {
                        let byte = *command.operands.get(offset + index).ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::UnexpectedEof,
                                "default object name truncated",
                            )
                        })?;
                        if byte == 0 {
                            break;
                        }
                        self.object_name[index] = byte;
                    }
                    self.status |= 128;
                }
            }
        }
        Ok(0)
    }
}
