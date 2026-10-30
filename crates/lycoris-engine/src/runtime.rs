//! Shared single-script execution state. This is not the full slot/tick scheduler.
use crate::{
    fade::{ColorFade, FadeManager, FadeRequest, command_67},
    flags::EventFlags,
    script::{Cursor, StepReport, step},
};
use lycoris_formats::evd::Script;
use std::io;

pub struct ScriptRuntime<'a> {
    script: Script<'a>,
    cursor: Cursor,
    flags: EventFlags,
    values: crate::event_values::EventValues,
    script_values: crate::event_values::ScriptValues,
    defaults: crate::defaults::ScriptDefaults,
    fades: FadeManager<ColorFade>,
    fade_colors: [Option<[u32; 4]>; 3],
    pending_fade: Option<FadeRequest>,
    pending_equipment: Option<crate::equipment::EquipmentRequest>,
    pending_background: Option<crate::background::BackgroundLoad>,
    executed: u64,
    failed: bool,
}

impl<'a> ScriptRuntime<'a> {
    /// Isolated probe profile: caller chooses flags/cursor; values/mode start
    /// zero and fades absent. This is not engine entry initialization.
    /// A session loader must provide real initial state instead of this profile.
    pub fn new(script: Script<'a>, flags: EventFlags, cursor: Cursor) -> Self {
        Self {
            script,
            cursor,
            flags,
            values: crate::event_values::EventValues { global: [0; 256] },
            script_values: crate::event_values::ScriptValues {
                local: [0; 10],
                mode: 0,
            },
            defaults: crate::defaults::ScriptDefaults {
                status: 0,
                character: 0,
                variant: 0,
                object_name: [0; 16],
            },
            fades: FadeManager::empty(),
            fade_colors: [None; 3],
            pending_fade: None,
            pending_equipment: None,
            pending_background: None,
            executed: 0,
            failed: false,
        }
    }
    pub fn cursor(&self) -> Cursor {
        self.cursor
    }
    pub fn flags(&self) -> &EventFlags {
        &self.flags
    }
    pub fn executed(&self) -> u64 {
        self.executed
    }
    pub fn fade_colors(&self) -> [Option<[u32; 4]>; 3] {
        self.fade_colors
    }
    pub fn pending_fade(&self) -> Option<FadeRequest> {
        self.pending_fade
    }
    pub fn pending_equipment(&self) -> Option<crate::equipment::EquipmentRequest> {
        self.pending_equipment
    }
    pub fn failed(&self) -> bool {
        self.failed
    }
    pub fn pending_background(&self) -> Option<crate::background::BackgroundLoad> {
        self.pending_background
    }

    /// Only command-triggered fade runs occur here. Calling this does not
    /// synthesize a game tick or advance fades between script steps.
    pub fn step(
        &mut self,
        budget: usize,
        fade_delta: f32,
        half_alpha: bool,
        cancelled: impl FnMut() -> bool,
    ) -> io::Result<StepReport> {
        self.step_with_background(budget, fade_delta, half_alpha, cancelled, |_| {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "background load requires source and scene owner",
            ))
        })
    }

    pub fn step_with_background(
        &mut self,
        budget: usize,
        fade_delta: f32,
        half_alpha: bool,
        cancelled: impl FnMut() -> bool,
        load_background: impl FnMut(crate::background::BackgroundLoad) -> io::Result<i32>,
    ) -> io::Result<StepReport> {
        self.step_with_owners(
            budget,
            fade_delta,
            half_alpha,
            cancelled,
            load_background,
            |_, _, _| {
                Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "equipment request requires character, inventory and equipment owners",
                ))
            },
        )
    }

    /// Owners execute world operations in dispatch order. Equipment receives
    /// current script defaults/locals for abstraction and must complete both
    /// inventory and requested display operations before returning success.
    pub fn step_with_owners(
        &mut self,
        budget: usize,
        fade_delta: f32,
        half_alpha: bool,
        cancelled: impl FnMut() -> bool,
        mut load_background: impl FnMut(crate::background::BackgroundLoad) -> io::Result<i32>,
        mut equipment: impl FnMut(
            crate::equipment::EquipmentRequest,
            &crate::defaults::ScriptDefaults,
            &crate::event_values::ScriptValues,
        ) -> io::Result<()>,
    ) -> io::Result<StepReport> {
        if self.failed {
            return Err(io::Error::other(
                "script runtime halted after previous error",
            ));
        }
        if !fade_delta.is_finite() || fade_delta < 0. {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid fade delta",
            ));
        }
        let result = step(
            &self.script,
            &mut self.cursor,
            budget,
            cancelled,
            |command, cursor| {
                let next_count = self
                    .executed
                    .checked_add(1)
                    .ok_or_else(|| io::Error::other("script command count overflow"))?;
                let result = match command.opcode() {
                    0x1a => {
                        let request = crate::equipment::command_1a(command, &self.defaults)?;
                        self.pending_equipment = Some(request);
                        equipment(request, &self.defaults, &self.script_values)?;
                        self.pending_equipment = None;
                        Ok(0)
                    }
                    0x15 => self.defaults.command_15(command, cursor.0.is_some(), |id| {
                        self.values.get(id, Some(&self.script_values), || {
                            Err(io::Error::new(
                                io::ErrorKind::Unsupported,
                                "session RNG not implemented",
                            ))
                        })
                    }),
                    0x02 => crate::control::command_02(command, cursor, |kind, operand| {
                        crate::control::value_condition(kind, operand, |id| {
                            self.values.get(id, Some(&self.script_values), || {
                                Err(io::Error::new(
                                    io::ErrorKind::Unsupported,
                                    "session RNG not implemented",
                                ))
                            })
                        })
                    }),
                    0x10 => self.flags.command_10(command),
                    0x14 => crate::arithmetic::command_14(
                        command,
                        &mut self.flags,
                        &mut self.values,
                        &mut self.script_values,
                        || {
                            Err(io::Error::new(
                                io::ErrorKind::Unsupported,
                                "session RNG not implemented",
                            ))
                        },
                    ),
                    0x0f | 0xff => Ok(0),
                    0x40 => {
                        let request = crate::background::command_40(command, |id| {
                            self.values
                                .get(i32::from(id), Some(&self.script_values), || {
                                    Err(io::Error::new(
                                        io::ErrorKind::Unsupported,
                                        "session RNG not implemented",
                                    ))
                                })
                        })?;
                        self.pending_background = Some(request);
                        load_background(request)?;
                        self.pending_background = None;
                        Ok(0)
                    }
                    0x67 => {
                        self.pending_fade = command_67(
                            command,
                            || {
                                Err(io::Error::new(
                                    io::ErrorKind::Unsupported,
                                    "probe runtime has no StepProcess slot index",
                                ))
                            },
                            || Ok(self.fades.get(0).map_or(0, ColorFade::target_color)),
                        )?;
                        match self.pending_fade {
                            Some(FadeRequest::Color {
                                start,
                                end,
                                duration,
                                flags,
                                curve,
                            }) => {
                                self.fades.replace(
                                    0,
                                    ColorFade::new(start, end, duration, flags, curve)?,
                                )?;
                                self.fade_colors = self.fades.run(fade_delta, half_alpha)?;
                                self.pending_fade = None;
                                Ok(0)
                            }
                            Some(_) => Err(io::Error::new(
                                io::ErrorKind::Unsupported,
                                "dissolve/battle fade runtime not implemented",
                            )),
                            None => Ok(0),
                        }
                    }
                    _ => Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "handler not implemented",
                    )),
                };
                if result.is_ok() {
                    self.executed = next_count;
                }
                result
            },
        );
        if result.is_err() {
            self.failed = true;
        }
        result
    }
}
