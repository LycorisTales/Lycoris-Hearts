#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ScriptFiles {
    pub initialized: bool,
    pub selected: u8,
    pub loaded: [Option<i32>; 2],
    pub requested: [Option<i32>; 2],

    pub switched: bool,
}

impl ScriptFiles {
    pub fn seed(&mut self, file: Option<i32>) {
        if self.initialized {
            return;
        }
        self.initialized = true;
        if let Some(file) = file.filter(|file| *file >= 0) {
            self.selected = ((file >> 15) & 1) as u8;
            self.loaded[usize::from(self.selected)] = Some(file);
        }
    }

    pub fn request(&mut self, file: i32) {
        let bank = match file {
            -1 => 0,
            -2 => 1,
            _ => ((file >> 15) & 1) as u8,
        };
        if self.selected != bank {
            self.switched = true;
        }
        self.selected = bank;
        // Zero is no queued request, not event file 0.
        self.requested[usize::from(bank)] = (file != 0).then_some(file);
    }

    pub fn cancel_selected(&mut self) {
        self.requested[usize::from(self.selected)] = None;
        self.switched = false;
    }

    pub fn file(&self) -> Option<i32> {
        let index = usize::from(self.selected);
        self.requested[index]
            .filter(|file| *file >= 0)
            .or(self.loaded[index])
    }

    pub fn pending(&self) -> bool {
        self.requested[usize::from(self.selected)].is_some()
    }

    pub fn replaces(&self, bank: u8) -> bool {
        let index = usize::from(bank);
        self.requested[index]
            .is_some_and(|file| file >= 0 && (self.loaded[index] != Some(file) || self.switched))
    }

    pub fn commit(&mut self, bank: u8, request: Option<i32>) {
        let index = usize::from(bank);
        if let Some(file) = request {
            if file >= 0 {
                self.loaded[index] = Some(file);
            }

            self.requested[index] = None;
            self.switched = false;
        }
    }

    pub fn fold_digest(&self, word: &mut impl FnMut(u32)) {
        word(u32::from(self.initialized));
        word(u32::from(self.selected));
        word(u32::from(self.switched));
        for file in self.loaded.into_iter().chain(self.requested) {
            word(u32::from(file.is_some()));
            word(file.unwrap_or(0) as u32);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Readiness {
    Ready,
    Pending,
    Missing,
}

impl super::World {
    pub(crate) fn script_file_busy(&self) -> bool {
        self.script_files.pending() || self.tick() < self.event_file_ready_tick
    }

    pub(crate) fn refresh_script_file(
        &mut self,
        assets: &mut dyn super::EventAssets,
    ) -> std::io::Result<()> {
        let Some(file) = self.event_file else {
            self.event_file_ready_tick = 0;
            return Ok(());
        };
        self.event_file_ready_tick = match assets.script_file_status(file)? {
            Some(Readiness::Ready) => 0,
            Some(Readiness::Pending) => u64::MAX,
            Some(Readiness::Missing) => {
                // A failed lookup leaves the selected bank's resident file intact.
                self.script_files.cancel_selected();
                self.event_file = self.script_files.file();
                0
            }
            None if self.policy.accuracy == crate::accuracy::AccuracyPolicy::Preview => 0,
            None => {
                return Err(crate::accuracy::UnsupportedBehavior::new(
                    "SC17",
                    format!("script-file {file} readiness has no owner"),
                    self.tick(),
                )
                .into_error());
            }
        };
        Ok(())
    }
}
