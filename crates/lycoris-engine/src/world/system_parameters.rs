#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SystemParameterState {
    app_flags_177: u8,
}

impl SystemParameterState {
    #[must_use]
    pub const fn from_app_flags_177(app_flags_177: u8) -> Self {
        Self { app_flags_177 }
    }

    #[must_use]
    pub const fn app_flags_177(self) -> u8 {
        self.app_flags_177
    }

    pub fn reset_parameter(&mut self) {
        self.app_flags_177 = 0;
    }

    #[must_use]
    pub const fn read_11(self) -> u32 {
        ((self.app_flags_177 >> 5) & 1) as u32
    }

    pub fn store_11(&mut self, value: u32) -> u32 {
        self.app_flags_177 = (self.app_flags_177 & !0x20) | (u8::from(value != 0) << 5);
        0
    }
}
