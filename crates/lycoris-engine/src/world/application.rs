/// Validated decoded task image kept across watcher and checkpoint.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TaskArtifact {
    pub number: u8,
    pub disk: u32,
    pub overlay_index: u32,
    pub sha256: String,
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub decoded: std::sync::Arc<[u8]>,
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TaskPrimitive {
    pub id: u32,
    pub span_start: u64,
    pub span_end: u64,
    pub sha256: String,
    #[serde_as(as = "crate::snapshot::SharedBytes")]
    pub decoded: std::sync::Arc<[u8]>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ProcessTask {
    /// Status halfword, 0..9 in ordinary watcher operation.
    pub status: u16,
    /// Task number 1..16.
    pub number: u32,

    pub task_present: bool,

    pub task_ready_byte: u8,

    pub flags: u32,
}

impl ProcessTask {
    #[must_use]
    pub const fn readiness(self) -> u8 {
        match self.status {
            0 => 0,
            1 | 2 => 1,
            3 | 4 => 2,
            5 | 6 => 3,
            8 => 6,
            9 => 7,
            7 | 10..=u16::MAX => {
                if !self.task_present || self.task_ready_byte != 0 {
                    4
                } else {
                    5
                }
            }
        }
    }
}

#[path = "field_game.rs"]
mod field_game;
pub use field_game::FieldGame;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ApplicationTasks {
    /// Set after a task is registered and its loaded task has started.
    /// A fresh World has no usable application table.
    pub installed: bool,
    pub records: [ProcessTask; 8],
    /// Source images kept by the row that requested them.
    pub artifacts: [Option<TaskArtifact>; 8],
    pub paf_slot3_requested: bool,
    pub paf_slot3: Option<TaskPrimitive>,
    /// Application flag bytes owned here; `flags_177` belongs to
    /// SystemParameterState.
    pub flags_176: u8,
    pub flags_174: u8,
    /// Bit 0 is the hero model-reload request of event command 0x20, consumed
    /// and cleared when the field game reloads the hero.
    pub flags_175: u8,
    /// The battle fallback map of command 0x4C flag 8. Kept across ordinary map/Camp changes.
    pub battle_fallback_map: u16,
    /// The live game-mode tag.
    pub game_mode_tag: u16,
    /// While it is non-zero, the pad read ORs pad 0's left-stick directions into
    /// the held word. The title writes 1 and field startup writes 0; camp, the
    /// tactics pause, battle results and the windows with a cursor save it, write
    /// 1 and write the saved value back. Window stores wait in `WindowRuntime`
    /// until `World::stick_as_dpad_mut` applies them.
    #[serde(alias = "battle_tactics_pause_byte")]
    pub stick_as_dpad: u8,
    /// A pending application flag that the parameter reset clears.
    pub pending_1ac: bool,
    /// The parameter reset's main-loop tail state.
    pub reset: Option<super::application_reset::ApplicationReset>,
    /// Process task 2 (the field game): its step-5 state and the two lockout
    /// timers field control reads.
    #[serde(default)]
    pub field_game: FieldGame,
    /// Mod feature `kh2-combo`: Jack's growth move in the field, while one
    /// runs.
    #[serde(default)]
    pub kh2_field: Option<crate::combat::kh2_combo::State>,
    /// Mod feature `kh2-combo`: field control let Jack act since his last
    /// field move.
    #[serde(default)]
    pub kh2_field_free: bool,
    /// Mod feature `kh2-combo`: each actor KH2 holds in the air, with the
    /// floor attribute it left on taking off and whether the floor held the
    /// actor's height before. Landing gives that hold back only while the
    /// attribute is still the one left: a script that rewrote it meanwhile
    /// (a climb) keeps its own.
    #[serde(default)]
    pub kh2_lifted: Vec<(crate::actors::ActorId, u32, bool)>,
}

impl Default for ApplicationTasks {
    fn default() -> Self {
        Self {
            installed: false,
            records: [ProcessTask::default(); 8],
            artifacts: std::array::from_fn(|_| None),
            paf_slot3_requested: false,
            paf_slot3: None,
            flags_176: 0,
            flags_174: 0,
            flags_175: 0,
            battle_fallback_map: 0,
            game_mode_tag: 0,
            stick_as_dpad: 0,
            pending_1ac: false,
            reset: None,
            field_game: FieldGame::default(),
            kh2_field: None,
            kh2_field_free: false,
            kh2_lifted: Vec::new(),
        }
    }
}

impl ApplicationTasks {
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        self.artifacts
            .iter()
            .filter_map(Option::as_ref)
            .map(|artifact| artifact.decoded.len() + artifact.sha256.capacity())
            .sum::<usize>()
            + self.paf_slot3.as_ref().map_or(0, |primitive| {
                primitive.decoded.len() + primitive.sha256.capacity()
            })
    }

    #[must_use]
    pub fn is_pristine(&self) -> bool {
        !self.installed
            && self
                .records
                .iter()
                .all(|record| *record == ProcessTask::default())
            && self.artifacts.iter().all(Option::is_none)
            && !self.paf_slot3_requested
            && self.paf_slot3.is_none()
            && self.flags_176 == 0
            && self.flags_174 == 0
            && self.flags_175 == 0
            && self.battle_fallback_map == 0
            && self.game_mode_tag == 0
            && self.stick_as_dpad == 0
            && !self.pending_1ac
            && self.reset.is_none()
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        if let Some(state) = &self.kh2_field {
            fold(0x4b32_4644);
            state.fold_digest(fold);
        }
        if self.kh2_field_free {
            fold(0x4b32_4646);
        }
        for (id, attribute, held) in &self.kh2_lifted {
            fold(0x4b32_464c);
            fold(u32::from(id.index));
            fold(*attribute);
            fold(u32::from(*held));
        }
        fold(u32::from(self.installed));
        fold(u32::from(self.flags_176));
        fold(u32::from(self.flags_174));
        fold(u32::from(self.battle_fallback_map));
        fold(u32::from(self.game_mode_tag));
        fold(u32::from(self.stick_as_dpad));
        fold(u32::from(self.pending_1ac));
        // Folded only while set, so states without a reload request keep
        // their earlier digests.
        if self.flags_175 != 0 {
            fold(0x175);
            fold(u32::from(self.flags_175));
        }
        if let Some(reset) = self.reset {
            fold(1);
            reset.fold_digest(fold);
        } else {
            fold(0);
        }
        fold(u32::from(self.paf_slot3_requested));
        if let Some(primitive) = &self.paf_slot3 {
            fold(1);
            fold(primitive.id);
            fold(primitive.span_start as u32);
            fold((primitive.span_start >> 32) as u32);
            fold(primitive.span_end as u32);
            fold((primitive.span_end >> 32) as u32);
            fold(primitive.decoded.len() as u32);
            for chunk in primitive.sha256.as_bytes().chunks(4) {
                let mut bytes = [0; 4];
                bytes[..chunk.len()].copy_from_slice(chunk);
                fold(u32::from_le_bytes(bytes));
            }
        } else {
            fold(0);
        }
        for (record, artifact) in self.records.iter().zip(&self.artifacts) {
            fold(u32::from(record.status));
            fold(record.number);
            fold(u32::from(record.task_present));
            fold(u32::from(record.task_ready_byte));
            fold(record.flags);
            if let Some(artifact) = artifact {
                fold(1);
                fold(u32::from(artifact.number));
                fold(artifact.disk);
                fold(artifact.overlay_index);
                fold(artifact.decoded.len() as u32);
                for chunk in artifact.sha256.as_bytes().chunks(4) {
                    let mut bytes = [0; 4];
                    bytes[..chunk.len()].copy_from_slice(chunk);
                    fold(u32::from_le_bytes(bytes));
                }
            } else {
                fold(0);
            }
        }
    }

    /// Call only at a proved parameter reset, never a readiness assertion,
    /// arbitrary map swap or checkpoint import.
    pub fn reset_parameter_background_fallback(&mut self) {
        self.battle_fallback_map = 0;
    }

    pub fn request_talk_primitive(&mut self) {
        self.paf_slot3_requested = true;
        self.paf_slot3 = None;
    }

    /// Host-boundary publication after actual archive decode and validation.
    pub fn publish_talk_primitive(&mut self, archive: &lycoris_formats::paf::PafArchive) -> bool {
        if !self.paf_slot3_requested || archive.id != 2 {
            return false;
        }
        let mut hash = lycoris_core::digest::Digest::new();
        hash.update(&archive.bytes);
        self.paf_slot3 = Some(TaskPrimitive {
            id: archive.id,
            span_start: archive.span.start,
            span_end: archive.span.end,
            sha256: hash.finish_hex(),
            decoded: std::sync::Arc::from(archive.bytes.as_slice()),
        });
        true
    }

    /// Unknown before a request, pending while the source is prepared, clear only
    /// when the archive is actually installed in slot 3.
    #[must_use]
    pub fn talk_paf_slot3_loading(&self) -> Option<bool> {
        self.paf_slot3_requested.then_some(self.paf_slot3.is_none())
    }

    /// Command 0x61's slot-3 load or release can replace the shared PAF owner.
    pub fn invalidate_talk_primitive(&mut self) {
        self.paf_slot3_requested = false;
        self.paf_slot3 = None;
    }

    pub fn register_title_preloads(&mut self) -> bool {
        if self.records.iter().any(|record| record.status != 0) {
            return false;
        }
        self.set_process_task(1, 0) == Some(0)
            && self.set_process_task(3, 2) == Some(1)
            && self.set_process_task(2, 3) == Some(2)
    }

    pub fn retire_title_at_field_transition(&mut self) -> bool {
        if self.records[0].number != 1 || self.records[2].number != 2 {
            return false;
        }
        self.records[0] = ProcessTask::default();
        self.artifacts[0] = None;
        true
    }

    /// A source image for title-preloaded field 2 is loaded, but the field task
    /// has not decompressed/started. Status 3 answers readiness 2.
    pub fn publish_source_loaded(&mut self, number: u8) -> bool {
        let Some(index) = self
            .records
            .iter()
            .position(|record| record.status != 0 && record.number == u32::from(number))
        else {
            return false;
        };
        if self.artifacts[index].is_none() || self.records[index].task_present {
            return false;
        }
        self.records[index].status = 3;
        true
    }

    pub fn publish_preloaded(&mut self, number: u8) -> bool {
        let Some(index) = self
            .records
            .iter()
            .position(|record| record.status != 0 && record.number == u32::from(number))
        else {
            return false;
        };
        if self.artifacts[index].is_none() || self.records[index].task_present {
            return false;
        }
        self.records[index].status = 5;
        true
    }

    pub fn publish_artifact(&mut self, artifact: TaskArtifact) -> bool {
        let Some(index) = self
            .records
            .iter()
            .position(|record| record.status != 0 && record.number == u32::from(artifact.number))
        else {
            return false;
        };
        self.artifacts[index] = Some(artifact);
        true
    }

    /// Called only after the corresponding Rust task has actually started.
    /// Status 7 with the task's started flag set answers readiness 4.
    pub fn publish_started(&mut self, number: u8) -> bool {
        let Some(index) = self
            .records
            .iter()
            .position(|record| record.status != 0 && record.number == u32::from(number))
        else {
            return false;
        };
        if self.artifacts[index].is_none() {
            return false;
        }
        let record = &mut self.records[index];
        record.status = 7;
        record.task_present = true;
        record.task_ready_byte = 1;
        true
    }

    /// Releases a physical row. Loaded overlays remain at status 8 until a new
    /// member of their overlay group or the parameter reset actually destroys
    /// their kept source image.
    pub fn release_process_task_slot(&mut self, index: usize) -> i32 {
        let Some(record) = self.records.get_mut(index) else {
            return -1;
        };
        match record.status {
            0 | 8 => -1,
            9 => -2,
            5 | 6 => {
                record.status = 8;
                0
            }
            7 => {
                record.status = 9;
                0
            }
            _ => {
                // In particular, a flag-1-held status 3 source is released
                // synchronously, so a same-call task set can replace it.
                *record = ProcessTask::default();
                self.artifacts[index] = None;
                0
            }
        }
    }

    /// Release by task number finds the first row with that number and delegates
    /// to the physical-slot release, without inventing readiness.
    pub fn publish_releasing(&mut self, number: u8) -> bool {
        let Some(index) = self
            .records
            .iter()
            .position(|record| record.number == u32::from(number))
        else {
            return false;
        };
        self.release_process_task_slot(index) == 0
    }

    pub fn set_process_task(&mut self, number: u32, flags: u32) -> Option<usize> {
        // Exactly the six source table entries are accepted.
        if !(1..=6).contains(&number) {
            return None;
        }
        let existing = self
            .records
            .iter()
            .position(|record| record.number == number);
        if let Some(index) = existing {
            // Readiness 6 is tested, not raw status 6. This cancels a
            // loaded overlay's release and retains its image.
            if self.records[index].readiness() == 6 {
                self.records[index].status = 5;
                self.records[index].flags = flags;
                return Some(index);
            }
            if self.records[index].readiness() != 0 {
                return None;
            }
        }
        let index = self.records.iter().position(|r| r.status == 0)?;
        self.records[index] = ProcessTask {
            status: 1,
            number,
            flags,
            ..ProcessTask::default()
        };
        Some(index)
    }

    /// The packed task source table stores the overlay group in its high byte. A
    /// held file alone never evicts another member of this group.
    #[must_use]
    pub const fn process_task_group(number: u32) -> Option<u8> {
        match number {
            1 | 2 | 4 => Some(2),
            3 | 5 => Some(3),
            6 => Some(4),
            _ => None,
        }
    }

    /// Selector 12 scans slots, not task numbers, and returns the first
    /// ready record's number (record+4), or zero.
    #[must_use]
    pub fn first_ready_task_number(&self) -> u32 {
        self.records
            .iter()
            .find(|r| r.readiness() == 4)
            .map_or(0, |r| r.number)
    }

    #[must_use]
    pub fn task_readiness(&self, number: u32) -> u8 {
        self.records
            .iter()
            .find(|r| r.status != 0 && r.number == number)
            .map_or(0, |r| r.readiness())
    }

    /// Selector 13 ORs the mode-transition bits with the installed task's
    /// low-six-bit mode state, supplied by that task's actual owner.
    #[must_use]
    pub fn mode_task_busy(&self, task_mode_low6: u8) -> bool {
        self.flags_174 & 0x0c != 0 || task_mode_low6 & 0x3f != 0
    }

    /// The watcher decrements its counter before scanning these records.
    /// The task owner publishes status changes only after its corresponding
    /// file/task event; no elapsed-time shortcut is inferred here.
    pub fn publish_task_state(
        &mut self,
        number: u32,
        status: u16,
        task_present: bool,
        task_ready_byte: u8,
    ) -> bool {
        let Some(record) = self
            .records
            .iter_mut()
            .find(|r| r.status != 0 && r.number == number)
        else {
            return false;
        };
        record.status = status;
        record.task_present = task_present;
        record.task_ready_byte = task_ready_byte;
        true
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/application/tests.rs"]
mod tests;
