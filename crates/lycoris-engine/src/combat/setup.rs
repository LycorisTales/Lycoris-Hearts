//! USA step0_00 Command16 (0x2CBD70) and Command17 (0x2CBB80).
use super::finish::FinishCondition;
use crate::commands::DecodedCommand;
use std::io;

pub const MAX_BATTLE_ORDERS: usize = 25;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BattleEvent {
    pub file: u16,
    pub script: u16,
    /// Config byte 2 bit 0, encoded in the top bit of the event operand.
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BattleSettings {
    pub map: u16,
    pub bgm: u16,
    /// Radi+0x308 bits 0 (ambush) and 1; no meaning invented for bit 1.
    pub flags: u8,
    pub finish: [FinishCondition; 3],
    /// Stored literally; zero selects battle script file 1 at load time.
    pub script: u16,
    pub event: BattleEvent,
    pub packing: [u16; 2],
    /// The initiating field placement's life flag, -1 when absent.
    pub field_life_flag: i16,
}

impl Default for BattleSettings {
    fn default() -> Self {
        Self {
            map: 0,
            bgm: 0,
            flags: 0,
            finish: [
                FinishCondition {
                    code: 9,
                    parameter: 0,
                },
                FinishCondition {
                    code: 0,
                    parameter: 0,
                },
                FinishCondition {
                    code: 0,
                    parameter: 0,
                },
            ],
            script: 0,
            event: BattleEvent::default(),
            packing: [0; 2],
            field_life_flag: -1,
        }
    }
}

impl BattleSettings {
    /// Decode all operands before publishing any state. Every nonzero finish
    /// code consumes its parameter, even codes the finish checker ignores.
    pub fn decode(command: &DecodedCommand, field_life_flag: i16) -> io::Result<Self> {
        if command.opcode != 0x16 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected battle configuration",
            ));
        }
        let map_bgm = command.word(0)?;
        let flags = (command.word(1)? & 3) as u8;
        let codes = command.word(2)?;
        let mut cursor = 3;
        let mut finish = [FinishCondition {
            code: 0,
            parameter: 0,
        }; 3];
        for (index, condition) in finish.iter_mut().enumerate() {
            condition.code = (codes >> (index * 8)) as u8;
            if condition.code != 0 {
                condition.parameter = command.word(cursor)?;
                cursor += 1;
            }
        }
        let script = command.word(cursor)? as u16;
        let event = command.word(cursor + 1)?;
        let packing = command.word(cursor + 2)?;
        Ok(Self {
            map: map_bgm as u16,
            bgm: (map_bgm >> 16) as u16,
            flags,
            finish,
            script,
            event: BattleEvent {
                file: event as u16,
                script: ((event >> 16) & 0x7fff) as u16,
                enabled: event & 0x8000_0000 != 0,
            },
            packing: [packing as u16, (packing >> 16) as u16],
            field_life_flag,
        })
    }

    pub fn script_file(&self) -> u16 {
        0x8000 | if self.script == 0 { 1 } else { self.script }
    }

    /// GMCP_Battle step 3: preserve map 1000 in the settings, but load map 0.
    pub fn resolve_map(&self, fallback: u16, current: u16) -> (u16, u16) {
        let mut map = if self.map == u16::MAX {
            fallback
        } else {
            self.map
        };
        if map == 0 {
            map = current;
        }
        if map == 0 {
            map = 9;
        }
        (map, if map == 1000 { 0 } else { map })
    }

    fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.map) | (u32::from(self.bgm) << 16));
        fold(u32::from(self.flags));
        for condition in self.finish {
            fold(u32::from(condition.code));
            fold(condition.parameter);
        }
        fold(u32::from(self.script));
        fold(u32::from(self.event.file) | (u32::from(self.event.script) << 16));
        fold(u32::from(self.event.enabled));
        fold(u32::from(self.packing[0]) | (u32::from(self.packing[1]) << 16));
        fold(self.field_life_flag as u16 as u32);
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct OrderFlags(pub u32);

impl OrderFlags {
    pub fn team(self) -> u8 {
        (self.0 & 0xf) as u8
    }
    pub fn role(self) -> u8 {
        ((self.0 >> 4) & 0xf) as u8
    }
    /// SieveByLeader accepts any nonzero role nibble.
    pub fn is_leader(self) -> bool {
        self.role() != 0
    }
    pub fn starting_ailment(self) -> Option<u8> {
        let value = ((self.0 >> 8) & 0xf) as u8;
        (value != 0 && value != 0xf).then_some(value)
    }
    pub fn ailment_immune(self) -> bool {
        self.0 & 0xf00 == 0xf00
    }
    pub fn model_variant(self) -> u8 {
        ((self.0 >> 12) & 0xf) as u8
    }
    pub fn enemy_variant(self) -> u8 {
        ((self.0 >> 16) & 0x1f) as u8
    }
    pub fn not_attached(self) -> bool {
        self.0 & (1 << 21) != 0
    }
    pub fn flying(self) -> bool {
        self.0 & (1 << 22) != 0
    }
    pub fn invulnerable(self) -> bool {
        self.0 & (1 << 23) != 0
    }
    pub fn battle_voice(self) -> bool {
        self.0 & (1 << 24) != 0
    }
    pub fn never_miss(self) -> bool {
        self.0 & (1 << 25) != 0
    }
    pub fn fresh_person(self) -> bool {
        self.0 & (1 << 26) != 0
    }
    pub fn full_hp(self) -> bool {
        self.0 & (1 << 27) != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BattleOrder {
    pub character: u32,
    pub instance: u32,
    /// Order +8; stand-position meaning is inferred from the authored corpus.
    pub stand: u16,
    /// Signed initial ComThink file (USA3A19AC); -2 disables its engine.
    pub placement_a: i16,
    pub placement_b: u16,
    pub placement_c: u8,
    pub flags: OrderFlags,
}

impl BattleOrder {
    /// Character indirection is supplied by the caller at Command17's native
    /// GetCharacterID call point, before reading the three payload words.
    pub fn decode(
        command: &DecodedCommand,
        defaults: (u16, u16),
        resolve: impl FnOnce(u32, u32) -> io::Result<(u32, u32)>,
    ) -> io::Result<Self> {
        if command.opcode != 0x17 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected battle participant",
            ));
        }
        let explicit = command.argument & 1 != 0;
        let raw = if explicit {
            let word = command.word(0)?;
            (word & 0xffff, (word >> 16) & 0xff)
        } else {
            (u32::from(defaults.0), u32::from(defaults.1))
        };
        let (character, instance) = resolve(raw.0, raw.1)?;
        let at = usize::from(explicit);
        let a = command.word(at)?;
        let b = command.word(at + 1)?;
        Ok(Self {
            character,
            instance,
            stand: a as u16,
            placement_a: (a >> 16) as i16,
            placement_b: b as u16,
            placement_c: (b >> 16) as u8,
            flags: OrderFlags(command.word(at + 2)?),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AddOrderResult {
    Added {
        index: usize,
        renumbered: Option<usize>,
    },
    ZeroCharacter,
    DuplicatePerson,
    Locked,
    Full,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BattleSetup {
    pub settings: BattleSettings,
    locked: bool,
    orders: Vec<BattleOrder>,
}

impl BattleSetup {
    pub fn orders(&self) -> &[BattleOrder] {
        &self.orders
    }
    pub fn locked(&self) -> bool {
        self.locked
    }
    pub fn set_locked(&mut self, locked: bool) {
        self.locked = locked;
    }

    /// When locked, Command16 still ORs the two option bits and writes the
    /// event operand. It neither resets orders nor overwrites other settings.
    pub fn configure(&mut self, settings: BattleSettings) {
        if self.locked {
            self.settings.flags |= settings.flags;
            self.settings.event = settings.event;
        } else {
            self.settings = settings;
            self.orders.clear();
        }
    }

    pub fn add(&mut self, order: BattleOrder) -> AddOrderResult {
        if order.character == 0 {
            return AddOrderResult::ZeroCharacter;
        }
        if self.locked {
            return AddOrderResult::Locked;
        }
        if self.orders.len() >= MAX_BATTLE_ORDERS {
            return AddOrderResult::Full;
        }
        if order.character < 0x131
            && self
                .orders
                .iter()
                .any(|entry| entry.character == order.character)
        {
            return AddOrderResult::DuplicatePerson;
        }
        let renumbered = self.orders.iter().rposition(|entry| {
            entry.character == order.character && entry.instance == order.instance
        });
        if let Some(index) = renumbered {
            let mut free = 0;
            while self
                .orders
                .iter()
                .any(|entry| entry.character == order.character && entry.instance == free)
            {
                free += 1;
            }
            // Native moves the OLD duplicate. The new order keeps its requested
            // instance so subsequent scripts address the newly added enemy.
            self.orders[index].instance = free;
        }
        let index = self.orders.len();
        self.orders.push(order);
        AddOrderResult::Added { index, renumbered }
    }

    pub fn retained_bytes(&self) -> usize {
        self.orders.capacity() * std::mem::size_of::<BattleOrder>()
    }

    pub(crate) fn fold_digest(&self, mut fold: impl FnMut(u32)) {
        self.settings.fold_digest(&mut fold);
        fold(u32::from(self.locked));
        fold(self.orders.len() as u32);
        for order in &self.orders {
            fold(order.character);
            fold(order.instance);
            fold(u32::from(order.stand) | ((order.placement_a as u16 as u32) << 16));
            fold(u32::from(order.placement_b) | (u32::from(order.placement_c) << 16));
            fold(order.flags.0);
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/combat/setup.rs"]
mod tests;
