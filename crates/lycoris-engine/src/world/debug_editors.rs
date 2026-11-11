use super::World;
use crate::{
    debug_editors::*,
    interpreter::Interpreter,
    pad::{CIRCLE, CROSS, DOWN, L1, L2, LEFT, R1, R2, RIGHT, SELECT, UP},
};
use std::io;

fn step(held: u16) -> i32 {
    // The native editors use R2, not L1, for their large-value modifier.
    match held & (R2 | R1) {
        0x0a00 => 1000,
        R2 => 100,
        R1 => 10,
        _ => 1,
    }
}

impl World {
    pub fn debug_editor_install_source(&mut self, source: DebugEditorSource) -> io::Result<()> {
        if !source
            .enemy_parameters
            .len()
            .is_multiple_of(ENEMY_PARAMETER_BYTES)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "debug enemy parameter stride mismatch",
            ));
        }
        if !source.personal_names.is_empty() && source.personal_names.len() != 305 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "debug source names must cover IDs0..304",
            ));
        }
        // DataCenter retains this mutable table across editor reopenings.
        if self.debug_editors.source.is_none() {
            self.debug_editors.source = Some(source);
        }
        Ok(())
    }

    pub fn debug_editor_source_ready(&self) -> bool {
        self.debug_editors.source_ready()
    }
    pub fn debug_editor_is_open(&self) -> bool {
        self.debug_editors.is_open()
    }

    pub fn debug_editor_open(&mut self, kind: DebugEditorKind, character: u32) -> bool {
        if self.session_seed.is_none() {
            return false;
        }
        self.debug_editor_finish_close();
        let Some(seed) = &self.session_seed else {
            return false;
        };
        let roster = if kind == DebugEditorKind::FriendList {
            (1..305)
                .filter(|&id| {
                    seed.state
                        .people
                        .get(id)
                        .is_some_and(|record| record.prefix()[0x55] != 0)
                })
                .collect()
        } else {
            Vec::new()
        };
        let character = if kind == DebugEditorKind::BattleParameters {
            1
        } else {
            character
        };
        if matches!(
            kind,
            DebugEditorKind::BattleParameters | DebugEditorKind::FriendList
        ) {
            self.debug_editors.yoko_saved_flags =
                Some((self.debug_runtime.native_flags & 0x0001_0100) as u32);
            self.debug_runtime.native_flags =
                (self.debug_runtime.native_flags & !0x0003_0b00) | 0x0100_0000;
            self.system_parameters =
                super::system_parameters::SystemParameterState::from_app_flags_177(
                    self.system_parameters.app_flags_177() | 0x80,
                );
        }
        let mut editor = Editor::new(kind, character, roster);
        if kind == DebugEditorKind::BattleResult {
            // CBattleResultSelect() 4646D0: cursor +38 = 1, choice +3C = -1,
            // column +40 = 0. The choice is only read in column 1.
            editor.selected = 1;
        }
        self.debug_editors.active = Some(editor);
        true
    }

    /// The person record Edit Character Parameters is about to change, for
    /// [`World::battle_reflect_person_life`]. None for other editors and for
    /// enemies, whose table no live battle character reads.
    pub(crate) fn debug_editor_person_prefix(&self) -> Option<(u32, [u8; 0x84])> {
        let editor = self.debug_editors.active.as_ref()?;
        if editor.kind != DebugEditorKind::CharacterParameters || editor.character >= 305 {
            return None;
        }
        let person = self
            .session_seed
            .as_ref()?
            .state
            .people
            .get(editor.character)?;
        Some((editor.character, *person.prefix()))
    }

    /// Yoko TaskEnd restoration occurs after the closing Scene Run has used
    /// its existing cause9 audio gate. The menu watcher calls this next Run.
    pub fn debug_editor_finish_close(&mut self) {
        if let Some(saved) = self.debug_editors.yoko_saved_flags.take() {
            self.debug_runtime.native_flags =
                (self.debug_runtime.native_flags & !0x0101_0100) | u64::from(saved);
            self.system_parameters =
                super::system_parameters::SystemParameterState::from_app_flags_177(
                    self.system_parameters.app_flags_177() & !0x80,
                );
        }
    }

    /// Called once per simulation Run with the journaled raw PS2 pad words.
    /// The Kame flag/value callbacks consume the surrounding menu's 12/3
    /// schedule; the other editors own CDebugPadKeeperMenuSelect's 20/0 clock.
    /// A true result is the native callback's close-menu result.
    pub fn debug_editor_run_pad(
        &mut self,
        interpreter: &mut Interpreter,
        held: u16,
        edge: u16,
        repeat: u16,
    ) -> bool {
        let Some(mut editor) = self.debug_editors.active.take() else {
            return false;
        };
        if editor.kind == DebugEditorKind::BattleResult {
            let close = self.debug_battle_result_run_pad(&mut editor, held, edge);
            if !close {
                self.debug_editors.active = Some(editor);
            }
            return close;
        }
        if matches!(
            editor.kind,
            DebugEditorKind::EventFlags | DebugEditorKind::EventValues
        ) {
            let close =
                self.debug_event_editor_run_pad(interpreter, &mut editor, held, edge, repeat);
            if !close {
                self.debug_editors.active = Some(editor);
            }
            return close;
        }
        let repeated = editor.repeat.run(held, edge);
        let count = match editor.kind {
            DebugEditorKind::BattleParameters => PAGE_ROWS[usize::from(editor.page)],
            DebugEditorKind::CharacterParameters => {
                if self.debug_character_bytes(&editor).is_some() {
                    26
                } else {
                    1
                }
            }
            DebugEditorKind::FriendList => editor.roster.len(),
            DebugEditorKind::EventFlags
            | DebugEditorKind::EventValues
            | DebugEditorKind::BattleResult => unreachable!(),
        };
        let vertical = if repeated & UP != 0 {
            Some(true)
        } else if repeated & DOWN != 0 {
            Some(false)
        } else {
            None
        };
        if let Some(up) = vertical {
            editor.move_row(
                up,
                count,
                if editor.kind == DebugEditorKind::FriendList {
                    18
                } else {
                    count.max(1)
                },
            );
        }

        let close = match editor.kind {
            DebugEditorKind::BattleParameters => {
                // GetPad calls both decisions in this order if both are set.
                if repeated & LEFT != 0 {
                    self.debug_battle_change(interpreter, &editor, -step(held));
                }
                if repeated & RIGHT != 0 {
                    self.debug_battle_change(interpreter, &editor, step(held));
                }
                if edge & L1 != 0 {
                    editor.page = (editor.page + 1) % 5;
                    editor.selected = 0;
                }
                if edge & L2 != 0 {
                    editor.page = (editor.page + 4) % 5;
                    editor.selected = 0;
                }
                held & (CROSS | SELECT) != 0
            }
            DebugEditorKind::CharacterParameters => {
                if repeated & LEFT != 0 {
                    self.debug_character_change(&editor, -step(held));
                } else if repeated & RIGHT != 0 {
                    self.debug_character_change(&editor, step(held));
                }
                if repeated & L1 != 0 || repeated & L2 != 0 {
                    editor.character = if repeated & L1 != 0 {
                        match editor.character.wrapping_add(1) {
                            305..=1000 => 1001,
                            1177.. => 1,
                            next => next,
                        }
                    } else {
                        match editor.character.wrapping_sub(1) {
                            305..=1000 => 304,
                            0 | 1177.. => 1176,
                            previous => previous,
                        }
                    };
                    editor.variant = 0;
                    self.debug_menu.selected_character = editor.character;
                }
                edge & (CIRCLE | SELECT) != 0
            }
            DebugEditorKind::FriendList => {
                // Generic GetPad dispatches Cross before Circle and edits
                // before left/right. Process adds the accelerated row steps
                // afterwards, so an edit plus R1+Down edits the first step.
                if edge & CROSS != 0 {
                    self.debug_friend_change(&editor, false);
                }
                if edge & CIRCLE != 0 {
                    self.debug_friend_change(&editor, true);
                }
                if repeated & LEFT != 0 {
                    editor.column = editor.column.saturating_sub(1);
                }
                if repeated & RIGHT != 0 {
                    editor.column = (editor.column + 1).min(1);
                }
                let extra = if held & R1 != 0 {
                    9
                } else if held & R2 != 0 {
                    99
                } else {
                    0
                };
                if let Some(up) = vertical {
                    for _ in 0..extra {
                        editor.move_row(up, count, 18);
                    }
                }
                held & SELECT != 0
            }
            DebugEditorKind::EventFlags
            | DebugEditorKind::EventValues
            | DebugEditorKind::BattleResult => unreachable!(),
        };
        if !close {
            self.debug_editors.active = Some(editor);
        }
        close
    }

    /// CBattleResultSelect::Process (debug 464060), its input half. GetPad
    /// (464470) gives it the repeat word on the 20/0 clock for Up/Down and the
    /// new-press word for Cross, Circle and Select. Column 0 picks the result
    /// (win, lose, draw, game over), column 1 the reason; Cross on column 1
    /// writes `(result << 8) + reason` to the result halfword (debug
    /// Radi+0x320 = USA +0x31C, 4643D8..4643F4), which BattleLoop's next run
    /// ends on. A true result closes the debug menu (FuncNishiBtlQuickExit
    /// returns 1).
    fn debug_battle_result_run_pad(&mut self, editor: &mut Editor, held: u16, edge: u16) -> bool {
        let repeated = editor.repeat.run(held, edge);
        if repeated & UP != 0 && editor.selected >= 2 {
            editor.selected -= 1;
        }
        // 464378..464398: both columns stop at row 4.
        if repeated & DOWN != 0 && editor.selected < 4 {
            editor.selected += 1;
        }
        if edge & CROSS != 0 {
            if editor.column == 0 {
                editor.column = 1;
                editor.top = editor.selected;
                editor.selected = 1;
            } else {
                let word = ((editor.top as u16) << 8) + editor.selected as u16;
                self.battle.result_word = word;
                if let Some(runtime) = self.battle.runtime.as_mut() {
                    runtime.set_result_word(word);
                }
                return true;
            }
        }
        if edge & CIRCLE != 0 {
            if editor.column == 0 {
                return true;
            }
            editor.column -= 1;
            editor.selected = editor.top;
        }
        edge & SELECT != 0
    }

    fn debug_event_editor_run_pad(
        &mut self,
        interpreter: &mut Interpreter,
        editor: &mut Editor,
        held: u16,
        edge: u16,
        repeat: u16,
    ) -> bool {
        match editor.kind {
            DebugEditorKind::EventFlags => {
                let delta = if held & R1 != 0 {
                    10
                } else if held & R2 != 0 {
                    100
                } else {
                    1
                };
                if repeat & UP != 0 {
                    editor.move_event_row(-delta, 12, 808);
                } else if repeat & DOWN != 0 {
                    editor.move_event_row(delta, 12, 808);
                }
                if repeat & LEFT != 0 {
                    if held & R1 != 0 {
                        editor.column = 0;
                    } else if editor.column > 0 {
                        editor.column -= 1;
                    } else if editor.event_horizontal_offset > 0 {
                        editor.event_horizontal_offset -= 1;
                    }
                } else if repeat & RIGHT != 0 {
                    if held & R1 != 0 {
                        editor.column = 9;
                    } else if editor.column < 9 {
                        editor.column += 1;
                    } else if editor.event_horizontal_offset < 0 {
                        // Native0x46FE28 checks BGEZ; from its initialized0
                        // this branch never scrolls the grid horizontally.
                        editor.event_horizontal_offset += 1;
                    }
                }
                editor.event_flags_display = Some(interpreter.flags.clone());
                let index = editor.event_flag_index();
                if edge & CIRCLE != 0 {
                    interpreter.flags.set(index, !interpreter.flags.get(index));
                }
                if held & CROSS != 0 {
                    interpreter.flags.set(index, false);
                }
            }
            DebugEditorKind::EventValues => {
                if !editor.event_value_editing {
                    let delta = if held & R1 != 0 { 10 } else { 1 };
                    if repeat & UP != 0 {
                        editor.move_event_row(-delta, 10, 246);
                    } else if repeat & DOWN != 0 {
                        editor.move_event_row(delta, 10, 246);
                    }
                    if edge & CIRCLE != 0 {
                        editor.event_value_editing = true;
                    }
                } else {
                    // Four independent native assignments; later masks win.
                    let delta = if held & L2 != 0 {
                        10_000
                    } else if held & L1 != 0 {
                        1000
                    } else if held & R2 != 0 {
                        100
                    } else if held & R1 != 0 {
                        10
                    } else {
                        1
                    };
                    let value = &mut interpreter.values.global[editor.top + editor.selected];
                    if repeat & UP != 0 {
                        *value = value.wrapping_add(delta);
                    } else if repeat & DOWN != 0 {
                        *value = value.wrapping_sub(delta);
                    }
                    if edge & (CIRCLE | CROSS) != 0 {
                        editor.event_value_editing = false;
                    }
                }
            }
            _ => unreachable!(),
        }
        if let Some(seed) = self.session_seed.as_mut() {
            seed.state
                .update_script_domains(&interpreter.flags, interpreter.values.global);
        }
        edge & SELECT != 0
    }

    fn debug_character_bytes<'a>(&'a self, editor: &Editor) -> Option<&'a [u8]> {
        if editor.character < 305 {
            Some(
                self.session_seed
                    .as_ref()?
                    .state
                    .people
                    .get(editor.character)?
                    .prefix(),
            )
        } else {
            self.debug_editors
                .enemy_parameter(editor.character, editor.variant)
        }
    }

    fn debug_character_change(&mut self, editor: &Editor, delta: i32) {
        if editor.character < 305 {
            if matches!(editor.selected, 0 | 1)
                && let Err(error) = self.require_camp_use_write_access(
                    Some(editor.character),
                    "debug Character HP writer",
                )
            {
                self.refuse_accuracy("FL02", &format!("debug HP write refused: {error}"));
                return;
            }
            let Some(record) = self
                .session_seed
                .as_mut()
                .and_then(|seed| seed.state.people.get_mut(editor.character))
            else {
                return;
            };
            if editor.selected == 15 {
                let current = u32_at(record.prefix(), 0x50);
                if delta < 0 {
                    let total = (i64::from(current) + i64::from(delta)).clamp(0, 9_999_999);
                    put_i32(record.prefix_mut(), 0x50, total as i32);
                } else {
                    self.experience.request(
                        editor.character,
                        current,
                        current.wrapping_add(delta as u32),
                    );
                }
            } else {
                change_personal(record.prefix_mut(), editor.selected, delta);
            }
        } else if let Some(offset) = self
            .debug_editors
            .enemy_offset(editor.character, editor.variant)
            && let Some(source) = self.debug_editors.source.as_mut()
        {
            change_enemy(
                &mut source.enemy_parameters[offset..offset + ENEMY_PARAMETER_BYTES],
                editor.selected,
                delta,
            );
        }
    }

    fn debug_friend_change(&mut self, editor: &Editor, increase: bool) {
        let Some(&character) = editor.roster.get(editor.selected) else {
            return;
        };
        let Some(record) = self
            .session_seed
            .as_mut()
            .and_then(|seed| seed.state.people.get_mut(character))
        else {
            return;
        };
        let b = record.prefix_mut();
        if editor.column == 0 {
            b[0x10] = (b[0x10] & !0x10) | (u8::from(increase) << 4);
        } else {
            let current = (b[0x11] >> 3) & 3;
            let value = if increase {
                (current + 1).min(2)
            } else {
                current.saturating_sub(1)
            };
            b[0x11] = (b[0x11] & !0x18) | (value << 3);
        }
    }

    fn debug_battle_change(&mut self, interpreter: &mut Interpreter, editor: &Editor, delta: i32) {
        let Some(seed) = self.session_seed.as_mut() else {
            return;
        };
        let Some(jack) = seed.state.people.get_mut(1) else {
            return;
        };
        let row = editor.selected as u32;
        let flags = &mut interpreter.flags;
        match editor.page {
            0 => {
                let first = 1800 + row * 3;
                let mut level = (bits(flags, first, 3) as i32 + delta).clamp(0, 5) as u32;
                if u32::from(jack.prefix()[0x58]) == row + 1 {
                    level = level.max(1);
                    jack.prefix_mut()[0x59] = level as u8;
                }
                set_bits(flags, first, 3, level);
            }
            1 => {
                let first = 4000 + row * 8;
                let experience = (bits(flags, first, 8) as i32 + delta).clamp(0, 160) as u32;
                set_bits(flags, first, 8, experience);
                if u32::from(jack.prefix()[0x58]) == row + 1 {
                    jack.prefix_mut()[0x5a] = experience as u8;
                }
            }
            2 => {
                flags.set(if row < 30 { 951 + row } else { 319 }, delta > 0);
            }
            3 => match row {
                0..=9 => {
                    flags.set(1700 + row, delta > 0);
                }
                10 => {
                    let count = (bits(flags, 1582, 8) as i32 + delta).clamp(0, 255) as u32;
                    set_bits(flags, 1582, 8, count);
                }
                11 => set_bits(flags, 443, 2, if delta > 0 { 0 } else { 3 }),
                _ => {}
            },
            4 => {
                if row < 4 {
                    let target = &mut interpreter.values.global[(22 + row) as usize];
                    // Native lw/sign-extended word -> signed64 addition.
                    *target = (i64::from(*target as i32) + i64::from(delta))
                        .clamp(0, i64::from(i32::MAX)) as u32;
                } else {
                    flags.set(523 + row - 4, delta > 0);
                }
            }
            _ => {}
        }
        seed.state
            .update_script_domains(&interpreter.flags, interpreter.values.global);
    }

    pub fn debug_editor_frame(&self) -> Option<DebugEditorFrame> {
        let e = self.debug_editors.active.as_ref()?;
        let mut frame = DebugEditorFrame::new(e.kind);
        match e.kind {
            DebugEditorKind::EventFlags => {
                // Phase0 clears the native text caches and initializes its
                // navigation, then returns without drawing. The following
                // Run fills this display domain before applying flag edits.
                let Some(flags) = e.event_flags_display.as_ref() else {
                    return Some(frame);
                };
                frame.sjis(
                    [-144, -120],
                    [0x0a00, 0x0e00],
                    WHITE,
                    (0..10)
                        .map(|digit| u16::from_le_bytes([0x82, 0x4f + digit]))
                        .collect(),
                );
                for row in 0..12 {
                    let first = ((e.top + row) * 10) as u32;
                    frame.sjis(
                        [-224, -100 + row as i16 * 20],
                        [0x0800, 0x0a00],
                        WHITE,
                        event_sjis_digits(first, 5),
                    );
                    for column in 0..10 {
                        let index = first
                            .wrapping_add(e.event_horizontal_offset as u32)
                            .wrapping_add(column);
                        let color = if index < 8192 {
                            0x80ff_ffff
                        } else {
                            0x8040_40ff
                        };
                        let (offset, size) = if flags.get(index) { (2, 15) } else { (7, 5) };
                        frame.rect(
                            [
                                -144 + column as i16 * 20 + offset,
                                -120 + row as i16 * 20 + offset,
                            ],
                            [size, size],
                            color,
                            false,
                            56,
                        );
                    }
                }
                let index = e.event_flag_index();
                let mut words = EVENT_FLAG_PREFIX_SJIS.to_vec();
                words.extend(event_sjis_digits(index, 5));
                frame.sjis([-224, -160], [0x0800, 0x0e00], WHITE, words);
                frame.sjis(
                    [32, -160],
                    [0x0800, 0x0e00],
                    WHITE,
                    if flags.get(index) {
                        vec![0x6e82, 0x6d82]
                    } else {
                        vec![0x6e82, 0x6582, 0x6582]
                    },
                );
                frame.rect(
                    [
                        -144 + i16::from(e.column) * 20,
                        -120 + e.selected as i16 * 20,
                    ],
                    [20, 20],
                    0x80ff_ffff,
                    true,
                    56,
                );
                frame.event_help([
                    "up/down/left/right : CursorMove",
                    "R1 : FastMove",
                    "\"cmaru\" : ChangeFlag \"batsu\" : Clear Flag",
                ]);
            }
            DebugEditorKind::EventValues => {
                let values = &self.session_seed.as_ref()?.state.global_values;
                frame.sjis(
                    [-224, -160],
                    [0x0800, 0x0e00],
                    WHITE,
                    EVENT_VALUE_TITLE_SJIS.to_vec(),
                );
                for row in 0..10 {
                    let index = e.top + row;
                    let y = -132 + row as i16 * 28;
                    frame.sjis(
                        [-160, y],
                        [0x0800, 0x0e00],
                        WHITE,
                        event_sjis_digits(index as u32, 3),
                    );
                    frame.sjis(
                        [-240, y],
                        [0x0800, 0x0e00],
                        WHITE,
                        event_value_sjis(values[index]),
                    );
                }
                frame.rect(
                    [
                        if e.event_value_editing { -240 } else { -160 },
                        -160 + e.selected as i16 * 28,
                    ],
                    [if e.event_value_editing { 192 } else { -80 }, 28],
                    0x80ff_ffff,
                    true,
                    56,
                );
                frame.event_help(if e.event_value_editing {
                    [
                        "R1 : step 10   R2 : step 100 L1: step 1000 L2: step 10000",
                        "up : + 1 / down : - 1",
                        "\"maru\"/\"batsu\" : Decide",
                    ]
                } else {
                    [
                        "up/down : MoveCursor",
                        "R1 : FastMove",
                        "\"maru\" : ChangeFlag",
                    ]
                });
            }
            DebugEditorKind::BattleResult => {
                // CBattleResultSelect::Process 464088..464340.
                frame.text(20, 20, WHITE, "battle result select");
                for (row, name) in BATTLE_RESULT_NAMES.iter().enumerate() {
                    let color = if e.column != 0 && e.top == row {
                        SELECTED
                    } else {
                        WHITE
                    };
                    if !name.is_empty() {
                        frame.text(100, 40 + 18 * row as u16, color, *name);
                    }
                }
                for (row, name) in BATTLE_REASON_NAMES.iter().enumerate() {
                    if !name.is_empty() {
                        frame.text(240, 40 + 18 * row as u16, WHITE, *name);
                    }
                }
                // The cursor grows with Radi+0x168 bits 4..5 (the frame
                // count): ">", ">>", ">>>", ">>".
                let cursor = [">", ">>", ">>>", ">>"][((self.tick() >> 4) & 3) as usize];
                frame.text(
                    if e.column == 0 { 60 } else { 200 },
                    40 + 18 * e.selected as u16,
                    WHITE,
                    cursor,
                );
            }
            DebugEditorKind::CharacterParameters => {
                frame.text(
                    20,
                    20,
                    WHITE,
                    format!(
                        "-- Character Parameter Editor for ({}, {}) --",
                        e.character, e.variant
                    ),
                );
                if let Some(bytes) = self.debug_character_bytes(e) {
                    for row in 0..26 {
                        let extra = row >= 15;
                        let x = if extra { 362 } else { 70 };
                        let y = 50 + 18 * if extra { row - 15 } else { row } as u16;
                        let label = if !extra {
                            COMMON_LABELS[row]
                        } else if e.character < 305 {
                            PERSONAL_LABELS[row - 15]
                        } else {
                            ENEMY_LABELS[row - 15]
                        };
                        let value = if e.character < 305 {
                            personal_value(bytes, row)
                        } else {
                            enemy_value(bytes, row)
                        };
                        frame.text(x, y, WHITE, label);
                        frame.text(x + 180, y, WHITE, value);
                        if e.selected == row {
                            frame.text(if extra { 320 } else { 30 }, y, WHITE, ">>>");
                        }
                    }
                }
            }
            DebugEditorKind::FriendList => {
                frame.text(235, 5, WHITE, "--- Friend List Editor ---");
                frame.text(340, 40, WHITE, "join");
                frame.text(385, 40, WHITE, "friend");
                if let Some(seed) = &self.session_seed {
                    for (row, &id) in e.roster.iter().skip(e.top).take(18).enumerate() {
                        let y = 59 + 19 * row as u16;
                        frame.text(100, y, WHITE, format!("{id:04}"));
                        if let Some(words) = self
                            .debug_editors
                            .source
                            .as_ref()
                            .and_then(|s| s.personal_names.get(id as usize))
                        {
                            frame.name(row, words.clone());
                        }
                        if let Some(person) = seed.state.people.get(id) {
                            let b = person.prefix();
                            for (column, x, value) in
                                [(0, 350, (b[0x10] >> 4) & 1), (1, 400, (b[0x11] >> 3) & 3)]
                            {
                                frame.text(
                                    x,
                                    y,
                                    if e.selected == e.top + row && e.column == column {
                                        SELECTED
                                    } else {
                                        WHITE
                                    },
                                    value.to_string(),
                                );
                            }
                        }
                    }
                    // Native CText scrollbar: an underscore at each endpoint,
                    // vertical bars on twelve-unit centers between them.
                    frame.text(597, 50, WHITE, "_");
                    let count = e.roster.len().max(1) as f32;
                    let span = 339.0 * (18.0 / count);
                    let top = 59.0 + 339.0 * (e.top as f32 / count);
                    for row in 0..(span / 12.0).round_ties_even() as usize {
                        frame.text(
                            600,
                            (top + 12.0 * row as f32).round_ties_even() as u16,
                            WHITE,
                            "|",
                        );
                    }
                    frame.text(
                        600,
                        (top + span - 12.0).round_ties_even() as u16,
                        WHITE,
                        "|",
                    );
                    frame.text(597, 387, WHITE, "_");
                    frame.text(
                        40,
                        59 + 19 * (e.selected.saturating_sub(e.top)) as u16,
                        WHITE,
                        ">>>",
                    );
                }
            }
            DebugEditorKind::BattleParameters => {
                frame.text(
                    210,
                    5,
                    WHITE,
                    format!("--- {} Editor ---", PAGE_NAMES[usize::from(e.page)]),
                );
                frame.text(550, 10, WHITE, format!("page({} / 5)", e.page + 1));
                let Some(seed) = &self.session_seed else {
                    return Some(frame);
                };
                let equipped = seed.state.people.get(1).map_or(0, |p| p.prefix()[0x58]);
                let flags = &seed.state.flags;
                for row in 0..PAGE_ROWS[usize::from(e.page)] {
                    let id = row as u32;
                    let (label, value) = match e.page {
                        0 => (
                            SKILL_NAMES[row].to_string(),
                            format!(": {}", "O".repeat(bits(flags, 1800 + id * 3, 3) as usize)),
                        ),
                        1 => {
                            let exp = bits(flags, 4000 + id * 8, 8);
                            let level = bits(flags, 1800 + id * 3, 3);
                            (
                                SKILL_NAMES[row].to_string(),
                                if (1..5).contains(&level) {
                                    format!(": {exp} / {}", 2 * level + 5)
                                } else {
                                    format!(": {exp} / ---")
                                },
                            )
                        }
                        2 => (
                            if row < 30 {
                                TACTICS_NAMES[row]
                            } else {
                                "enable tactics"
                            }
                            .to_string(),
                            on_off(flags.get(if row < 30 { 951 + id } else { 319 })).to_string(),
                        ),
                        3 => match row {
                            0..=9 => (
                                FORMATION_NAMES[row].to_string(),
                                on_off(flags.get(1700 + id)).to_string(),
                            ),
                            10 => (
                                "learning count".to_string(),
                                format!(": {} / 15", bits(flags, 1582, 8)),
                            ),
                            _ => (
                                "enable formation".to_string(),
                                on_off(bits(flags, 443, 2) == 0).to_string(),
                            ),
                        },
                        _ => {
                            if row < 4 {
                                (
                                    format!("weapon skill - {}", WEAPON_NAMES[row]),
                                    format!(": {}", seed.state.global_values[22 + row]),
                                )
                            } else {
                                (
                                    format!("volty break - {}", WEAPON_NAMES[row - 4]),
                                    on_off(flags.get(523 + id - 4)).to_string(),
                                )
                            }
                        }
                    };
                    let x = if row < 20 { 60 } else { 360 };
                    let y = 30 + 18 * (row % 20) as u16;
                    frame.text(
                        x,
                        y,
                        if e.page <= 1 && usize::from(equipped) == row + 1 {
                            0x80606080
                        } else {
                            WHITE
                        },
                        label,
                    );
                    frame.text(x + 160, y, WHITE, value);
                    if row == e.selected {
                        frame.text(x - 35, y, WHITE, ">>>");
                    }
                }
            }
        }
        Some(frame)
    }
}
fn on_off(value: bool) -> &'static str {
    if value { ": O" } else { ":  -" }
}
