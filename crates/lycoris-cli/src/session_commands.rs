//! `session-run`: drive the authoritative playback session headless.
//!
//! This is the first command that owns a world. `event-trace` steps the
//! interpreter with a host that owns nothing; this one starts a
//! [`PlaybackSession`], executes every engine Run at the established rate,
//! publishes a `TickSnapshot` per Run into the bounded history, captures
//! checkpoints, and — with `--seek` — verifies that restoring the nearest
//! checkpoint and replaying reproduces the digest uninterrupted execution
//! produced at that tick.
//!
//! It renders nothing and opens no audio device, and it reads the source
//! read-only.
//!
//! # One provider
//!
//! The session's `EventAssets` provider is **not** owned here. It is
//! [`lycoris_session_assets::SourceAssets`], the single implementation this
//! command and `lycoris-viewer --play` both drive, so the digest a `--seek`
//! verifies is the digest the application publishes at the same tick. The
//! provider's reporting hooks reach this report through
//! [`lycoris_session_assets::AssetCounts`].
use lycoris_core::{DiagnosticEvent, GameBuild};
use lycoris_engine::{
    animation_driver::ClipAddress,
    checkpoint::CheckpointLimits,
    flags::EventFlags,
    history::HistoryLimits,
    rng::EngineRandom,
    session::{
        ANIMATION_STAGES, Dependencies, DiscoveryLimits, EventEntry, LAYOUT_VERSION,
        PlaybackSession, PreparedEvent, PreparedIdentity, RUN_ORDER, SessionOptions, TickRate,
    },
    world::{EventAssets, PlaybackPolicy, SessionEvent},
};
use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
use lycoris_session_assets::SourceAssets;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

/// Per-tick rows retained in the report. A longer run keeps its counters exact
/// and stops growing the row list, so diagnostic memory stays bounded.
const MAX_ROWS: usize = 4096;

/// Joint anchor rows reported per connect-dynamics manager. A manager carries
/// a strand of a few joints, so this bounds a pathological table rather than
/// truncating a real one; the row count reported alongside says whether it did.
const ANCHOR_ROWS: usize = 64;

fn hold_rows(holds: &[lycoris_engine::interpreter::SlotHold]) -> Vec<serde_json::Value> {
    holds
        .iter()
        .map(|hold| {
            let info = lycoris_engine::wait::kind_info(hold.trigger.kind);
            let mut row = serde_json::json!({
                "slot": hold.slot,
                "record": hold.record,
                "type": hold.trigger.kind,
                "name": info.map_or("undocumented", |info| info.name),
                "flags": format!("{:#06x}", hold.trigger.flags),
                "argument": format!("{:#04x}", hold.trigger.argument),
                "blocking": hold.blocking,
            });
            if let Some(map) = row.as_object_mut() {
                if hold.trigger.kind == 0x01 {
                    // The payload the countdown stored back this Run.
                    map.insert(
                        "remaining".to_owned(),
                        serde_json::json!(f32::from_bits(hold.trigger.payload)),
                    );
                } else if hold.trigger.kind == 0x02 {
                    map.insert(
                        "bits".to_owned(),
                        serde_json::json!(
                            (0..16u32)
                                .filter(|bit| hold.trigger.flags & (1 << bit) != 0)
                                .map(|bit| {
                                    let name = lycoris_engine::world::loading::loading_bit(bit);
                                    serde_json::json!({
                                        "bit": format!("{:#06x}", 1u32 << bit),
                                        "test": name,
                                    })
                                })
                                .collect::<Vec<_>>()
                        ),
                    );
                } else {
                    map.insert(
                        "payload".to_owned(),
                        serde_json::json!(format!("{:#010x}", hold.trigger.payload)),
                    );
                }
            }
            row
        })
        .collect()
}

fn loading_json(world: &lycoris_engine::world::World) -> serde_json::Value {
    let waits = &world.loading;
    let rows: Vec<serde_json::Value> = waits
        .waits()
        .iter()
        .map(|wait| {
            serde_json::json!({
                "flags": format!("{:#06x}", wait.flags),
                "bits": wait.bit_names().into_iter().map(|(bit, name)| {
                    serde_json::json!({
                        "bit": format!("{:#06x}", 1u32 << bit),
                        "test": name,
                        "owned": bit == lycoris_engine::world::loading::LOADING_BIT_BACKGROUND,
                    })
                }).collect::<Vec<_>>(),
                "first_tick": wait.first_tick,
                "last_tick": wait.last_tick,
                "settled_tick": wait.settled_tick,
                "hold_runs": wait.hold_runs,
                "owned_bits": format!("{:#06x}", wait.owned_bits),
                "policy_settled_bits": format!("{:#06x}", wait.policy_settled_bits),
                "held_bits": format!("{:#06x}", wait.held_bits),
            })
        })
        .collect();
    serde_json::json!({
        "waits": rows,
        "checks": waits.checks,
        "hold_runs": waits.hold_runs,
        "dropped": waits.dropped,
        "note": "Loading trigger type 2 checks the pending load mask. Bit 0x0020 tracks map readiness and completes immediately when the map package is addressable. Other bits model optical read completion using the session input loading_wait_runs, which defaults to 0. hold_runs records the delay in this session, not measured console timing.",
    })
}

fn balloon_json(
    balloon: &lycoris_engine::message::BalloonSnapshot,
    options: &[lycoris_engine::message::LaidPage],
) -> serde_json::Value {
    let live = balloon.live.as_ref().map(|live| {
        serde_json::json!({
            "record": match live.kind {
                lycoris_engine::message::BalloonKind::Cursor => "choice_cursor",
                lycoris_engine::message::BalloonKind::Balloon => "choice_balloon",
            },
            "dispatch": format!("{:#04x}", live.dispatch),
            "record_offset": live.record_offset,
            "count": live.count,
            "cancel_allowed": live.cancel_allowed,
            "cursor": live.cursor,
            "timer": live.timer,
            "elapsed": live.elapsed,
            "open_clock": live.open_clock,
            "waits_forever": live.waits_forever,
            "accepting_input": live.accepting_input,
            "mirror": live.mirror,
            "halfwords_skipped_on_close": live.halfwords,
            "frame_refused": live.frame_refused,
            "points": live.points,
            "frames": live.frames.iter().map(|frame| serde_json::json!({
                "depth": frame.depth,
                "anchor": frame.anchor,
                "text_colour": format!("{:#010X}", frame.text_colour),
                "jitter": frame.jitter,
                "text_bytes": frame.text,
                "paf_slot": frame.sequence.slot,
                "paf_member": frame.sequence.member,
                "clock": frame.sequence.clock,
                "z": frame.sequence.depth,
                "colour": frame.sequence.colour.map(|c| format!("{c:#010X}")),
            })).collect::<Vec<_>>(),
            "decorations": live.decorations.iter().map(|entry| serde_json::json!({
                "travel": entry.travel,
                "position": entry.position,
                "scale": entry.scale,
                "colour": format!("{:#010X}", entry.colour),
                "paf_member": entry.sequence.member,
                "clock": entry.sequence.clock,
                "z": entry.sequence.depth,
            })).collect::<Vec<_>>(),
        })
    });
    serde_json::json!({
        "answer": balloon.answer,
        "elapsed": balloon.elapsed,
        "opened": balloon.opened,
        "confirmed": balloon.confirmed,
        "cancelled": balloon.cancelled,
        "timed_out": balloon.timed_out,
        "auto_confirms": balloon.auto_confirms,
        "cursor_moves": balloon.moves,
        "inputs_consumed": balloon.inputs_consumed,
        "options_laid": options.len(),
        "option_extents": options.iter().map(|page| page.extent).collect::<Vec<_>>(),
        "live": live,
        "note": "The answer is cursor + 1 on confirm, or 0 on timeout or cancel. Condition 0x05 reads this dialogue result directly; it does not use a global event value.",
    })
}

fn bustup_json(bustup: &lycoris_engine::message::BustupSnapshot) -> serde_json::Value {
    serde_json::json!({
        "created": bustup.created,
        "reinitialised": bustup.reinitialised,
        "hidden": bustup.hidden,
        "erased": bustup.erased,
        "deleted": bustup.deleted,
        "ignored": bustup.ignored,
        "requests": bustup.requests,

        "request_log": bustup.request_log.iter().map(|entry| serde_json::json!({
            "tick": entry.tick,
            "character": entry.character.character,
            "variant": entry.character.variant,
            "slot": entry.slot,
            "mode": entry.mode_raw,
            "applied": entry.applied,
            "call_site": format!("{:#010x}", entry.call_site),
        })).collect::<Vec<_>>(),
        "speaker_modes": bustup.speaker_modes,
        "speaker_modes_note": "Speaker modes 0, 2, and 3 create portraits with mode arguments 0xFF, 0x00, and 0x01; mode 1 creates none. In the English source corpus, opcode 0x8B appears only in event 516/2, with both arguments 0x81 selecting erase mode 2.",
        "refusals": bustup.refusals,
        "camera": bustup.camera.map(|camera| serde_json::json!({
            "field_of_view": camera.field_of_view,
            "aspect": camera.aspect,
            "gs_z_min": format!("{:#010X}", camera.gs_z_min),
            "gs_z_max": format!("{:#010X}", camera.gs_z_max),
            "widescreen": camera.widescreen,
        })),
        "slots": bustup.slots.iter().enumerate().map(|(index, slot)| match slot {
            None => serde_json::json!({"slot": index, "live": false}),
            Some(entry) => serde_json::json!({
                "slot": index,
                "live": true,
                "character": entry.character.character,
                "variant": entry.character.variant,
                "flag_byte": format!("{:#04X}", entry.flags),
                "slot_bits": entry.slot,
                "pose": entry.pose,
                "reinit_variant": entry.variant,
                "visible": entry.visible,
                "fading": entry.fading,
                "erase_delay": entry.erase_delay,
                "erase_fade": entry.erase_fade,
                "fade_clock": entry.fade_clock,
                "offset": entry.offset,
                "camera_nudge": entry.camera_nudge,
                "created_tick": entry.created_tick,
            }),
        }).collect::<Vec<_>>(),
        "note": "The portrait uses a clone of the speaker's character model. This session owns the portrait state but does not create the clone.",
    })
}

fn window_manager_json(world: &lycoris_engine::world::World) -> serde_json::Value {
    use lycoris_engine::message::window::{self, WindowProcessState};
    let manager = &world.messages.windows;
    let processes = manager
        .processes()
        .iter()
        .map(|process| {
            let class = window::class(process.id);
            let mut row = serde_json::json!({
                "window": process.id,
                "class": class.map(|row| row.name),
                "overlay": class.map(|row| row.overlay.argument()),
                "opened_tick": process.opened_tick,
                "result": process.result(),
                "run_simulated": !matches!(process.state, WindowProcessState::Opaque(_)),
            });
            if let WindowProcessState::CampStyle(camp) = &process.state
                && let Some(object) = row.as_object_mut()
            {
                object.insert(
                    "camp_style".to_owned(),
                    serde_json::json!({
                        "manager": camp.program.map(|program| program.manager),
                        "state": camp.state.name(),
                        "stage": camp.stage(),
                        "show": camp.show,
                        "frame": camp.frame,
                        "flags": camp.flags,
                        "elements": camp.manager_elements,
                        "peak": camp.peak,
                        "idle_runs": camp.idle_runs,
                        "card": camp.card.map(|card| serde_json::json!({
                            "clock": card.clock(),
                            "working": card.working,
                            "skipped": card.skipped,
                        })),
                        "finish": camp.program.map(|program| program.finish.name()),

                        "item": camp.item,
                        "count": camp.count,
                        "wants": camp.policy_input().map(lycoris_engine::message::window::WindowInput::name),
                        "session_button": camp.session_input().map(lycoris_engine::message::window::WindowInput::name),
                        "closed_by_policy": camp.closed_by_policy,
                        "paf": camp.program.map(|program| [program.paf_slot, program.paf_id]),
                        "content": camp.program.map(|program| program.content),
                    }),
                );
            }
            if let WindowProcessState::MapName(plate) = &process.state
                && let Some(object) = row.as_object_mut()
            {
                object.insert(
                    "map_name".to_owned(),
                    serde_json::json!({
                        "visible": plate.visible,
                        "hidden": plate.hidden,
                        "map": plate.map,
                        "runs": plate.runs,
                        "plate_x": plate.plate_x,
                        "countdown": plate.countdown,
                        "countdown_owned": plate.countdown_owned(),
                    }),
                );
            }
            if let WindowProcessState::MessageBox(box_window) = &process.state
                && let Some(object) = row.as_object_mut()
            {
                let layout = box_window.layout();
                object.insert(
                    "message_box".to_owned(),
                    serde_json::json!({
                        "stage": box_window.stage,
                        "flags": box_window.flags,
                        "kind": box_window.kind,
                        "cursor": box_window.cursor,
                        "rows": box_window.rows,
                        "rows_owned": box_window.rows_owned(),
                        "clock": box_window.clock(),
                        "elapsed": box_window.elapsed(),
                        "timeout": box_window.timeout(),
                        "open_se": [box_window.open_se_bank, box_window.open_se_id],
                        "points": box_window.points,
                        "idle_runs": box_window.idle_runs,
                        "alternate_clut": box_window.alternate_clut,
                        "emblem_variant": box_window.emblem_variant,
                        "main_block": {
                            "width": box_window.main_block.width,
                            "lines": box_window.main_block.lines,
                            "first_line_height": box_window.main_block.first_line_height,
                        },
                        "option_block": {
                            "width": box_window.option_block.width,
                            "lines": box_window.option_block.lines,
                            "first_line_height": box_window.option_block.first_line_height,
                        },
                        "layout": {
                            "column_width": layout.column_width,
                            "option_text_width": layout.option_text_width,
                            "underline_scale_x": lycoris_engine::message::window::box_underline_scale(
                                layout.option_text_width,
                            ),
                            "text_height": layout.text_height,
                            "frame": layout.frame,
                            "emblem": layout.emblem,
                            "emblem_offset": layout.emblem_offset,
                            "emblem_u_shift": layout.emblem_u_shift,
                            "frame_alternate_clut": layout.frame_alternate_clut,
                            "text_origin": layout.text_origin,
                            "option_origin": layout.option_origin,
                            "decoration_origin": layout.decoration_origin,
                            "cursor_anchor": layout.cursor_anchor,
                        },
                        "text": process
                            .text
                            .iter()
                            .map(|page| {
                                serde_json::json!({
                                    "extent": page.extent,
                                    "lines": page
                                        .lines
                                        .iter()
                                        .map(|line| serde_json::json!({
                                            "x": line.x,
                                            "y": line.y,
                                            "width": line.width,
                                            "glyphs": line.glyph_count,
                                        }))
                                        .collect::<Vec<_>>(),
                                })
                            })
                            .collect::<Vec<_>>(),
                    }),
                );
            }
            row
        })
        .collect::<Vec<_>>();
    serde_json::json!({
        "opened": manager.opened,
        "closed": manager.closed,
        "result": manager.result,
        "live": processes,
        "transitions": manager.transitions.iter().map(|row| serde_json::json!({
            "tick": row.tick, "window": row.window, "from": row.from, "to": row.to,
        })).collect::<Vec<_>>(),
        "transitions_dropped": manager.transitions_dropped,
        "sounds": manager.sounds.iter().map(|(tick, id, request)| serde_json::json!({
            "tick": tick,
            "window": id,
            "bank": request.bank,
            "id": request.id,
            "reason": request.reason.name(),
        })).collect::<Vec<_>>(),
        "sounds_dropped": manager.sounds_dropped,
        "inputs_consumed": manager.inputs_consumed,
        "inputs_dropped": manager.inputs_dropped,
        "inputs_queued": manager.queued_inputs(),
        "auto_confirms": manager.auto_confirms,
        "refusals": manager.refusals().iter().map(|row| serde_json::json!({
            "window": row.window,
            "message": row.message,
            "class": row.class,
            "reason": row.reason.code(),
            "first_tick": row.first_tick,
            "count": row.count,
        })).collect::<Vec<_>>(),
        "refusals_dropped": manager.refusals_dropped,
        "note": "The result is global event value 18. Sending a message to a window that is not running writes -1. Message boxes, character names, map names, and camp windows are simulated, including the five camp manager programs. Other window classes retain their lifecycle and report unsupported execution.",
    })
}

fn parse_event(spec: &str) -> Result<(u32, u32), String> {
    let (file, script) = spec
        .split_once('/')
        .ok_or_else(|| format!("expected FILE/SCRIPT, got {spec:?}"))?;
    Ok((
        file.parse::<u32>().map_err(|error| error.to_string())?,
        script.parse::<u32>().map_err(|error| error.to_string())?,
    ))
}

fn diagnostic_json(event: &DiagnosticEvent) -> serde_json::Value {
    serde_json::json!({
        "severity": format!("{:?}", event.severity),
        "code": event.code,
        "message": event.message,
        "opcode": event.opcode,
        "tick": event.tick.map(|tick| tick.0),
    })
}

fn dependencies_json(dependencies: &Dependencies) -> serde_json::Value {
    let refs = |rows: &[lycoris_engine::session::DependencyRef]| {
        rows.iter()
            .map(|row| {
                serde_json::json!({
                    "opcode": row.opcode,
                    "value": row.value,
                    "disk": row.disk.map(|disk| disk.0),
                })
            })
            .collect::<Vec<_>>()
    };
    serde_json::json!({
        "maps": refs(&dependencies.maps),
        "characters": refs(&dependencies.characters),
        "animations": refs(&dependencies.animations),
        "scripts": dependencies.scripts.iter()
            .map(|(mode, script)| serde_json::json!({"mode": mode, "script": script}))
            .collect::<Vec<_>>(),
        "event_files": dependencies.event_files,
    })
}

struct MessageWindow {
    packet: u16,
    open_tick: u64,
    pages: u32,
    last_page: Option<usize>,
    revealed: usize,
    total: usize,
    typing_done_tick: Option<u64>,
    wait_latched_tick: Option<u64>,
    wait_duration: f32,
    voice_alias: Option<u32>,
    voice_started_tick: Option<u64>,
    voice_body_ticks: u64,
    voice_release_ticks: u64,
    voice_released_tick: Option<u64>,
    hold_runs: u64,

    page_geometry: Vec<serde_json::Value>,
}

/// Pages recorded per window. A shipped packet is a handful; the cap exists so
/// a pathological stream cannot grow the report without limit.
const MAX_PAGE_ROWS: usize = 64;

impl MessageWindow {
    fn open(tick: u64, message: &lycoris_engine::message::MessageSnapshot) -> Self {
        Self {
            packet: message.packet,
            open_tick: tick,
            pages: 0,
            last_page: None,
            revealed: 0,
            total: 0,
            typing_done_tick: None,
            wait_latched_tick: None,
            wait_duration: 0.0,
            voice_alias: None,
            voice_started_tick: None,
            voice_body_ticks: 0,
            voice_release_ticks: 0,
            voice_released_tick: None,
            hold_runs: 0,
            page_geometry: Vec::new(),
        }
    }

    fn step(
        &mut self,
        tick: u64,
        message: &lycoris_engine::message::MessageSnapshot,
        state: &lycoris_engine::world::AudioState,
        page: Option<&lycoris_engine::message::LaidPage>,
    ) {
        if message.page != self.last_page {
            self.last_page = message.page;
            self.pages = self.pages.saturating_add(1);
            if let Some(page) = page
                && self.page_geometry.len() < MAX_PAGE_ROWS
            {
                self.page_geometry.push(serde_json::json!({
                    "page": message.page,
                    "tick": tick,
                    "drawn": page.drawn,
                    "extent": page.extent,
                    "lines": page.lines.iter().map(|line| serde_json::json!({
                        "x": line.x,
                        "y": line.y,

                        "width": line.width,
                        "centre_x": line.centre_x(),
                        "authored_x": line.authored_x,
                        "glyphs": line.glyph_count,
                        "ruby": line.ruby,
                        "measured": line.measured(),
                    })).collect::<Vec<_>>(),
                }));
            }
        }
        self.revealed = message.revealed;
        self.total = message.total;
        if self.typing_done_tick.is_none()
            && message.total != 0
            && message.revealed >= message.total
        {
            self.typing_done_tick = Some(tick);
        }
        if self.wait_latched_tick.is_none() && message.wait_flags != 0 {
            self.wait_latched_tick = Some(tick);
            self.wait_duration = message.wait_remaining;
        }
        if let Some(alias) = state.voice.alias {
            if self.voice_alias != Some(alias) {
                self.voice_alias = Some(alias);
                self.voice_started_tick = Some(state.voice.started_tick);
                self.voice_body_ticks = state.voice.ticks;
                self.voice_release_ticks = state.voice.release_ticks;
                self.voice_released_tick = None;
            }
            if state.voice.playing() {
                self.hold_runs = self.hold_runs.saturating_add(1);
            } else if self.voice_released_tick.is_none() {
                self.voice_released_tick = Some(tick);
            }
        }
    }

    fn finish(self, close_tick: u64) -> serde_json::Value {
        serde_json::json!({
            "packet": self.packet,
            "open_tick": self.open_tick,
            "close_tick": close_tick,
            "runs": close_tick.saturating_sub(self.open_tick),
            "pages": self.pages,
            "tokens": self.total,
            "revealed": self.revealed,
            "typing_done_tick": self.typing_done_tick,
            "wait_latched_tick": self.wait_latched_tick,
            "wait_duration": self.wait_duration,
            "voice_alias": self.voice_alias,
            "voice_started_tick": self.voice_started_tick,
            "voice_body_ticks": self.voice_body_ticks,
            "voice_release_ticks": self.voice_release_ticks,
            "voice_slot_ticks": self.voice_release_ticks.saturating_add(self.voice_body_ticks),
            "voice_released_tick": self.voice_released_tick,
            "hold_runs": self.hold_runs,
            "page_geometry": self.page_geometry,
        })
    }
}

fn audio_request_json(record: &lycoris_engine::world::AudioRequestRecord) -> serde_json::Value {
    use lycoris_engine::world::AudioRequestKind as Kind;
    let mut row = match record.kind {
        Kind::SePlay {
            bank,
            id,
            packed,
            positional,
            spatial,
            params,
        } => serde_json::json!({
            "kind": "se_play", "bank": bank, "id": id,
            "packed": format!("{packed:#010x}"), "positional": positional, "spatial": spatial.map(|v|serde_json::json!({"token":v.token,"left":v.left,"right":v.right})),
            "p5": params.p5, "p6": params.p6, "p7": params.p7, "p8": params.p8,
        }),
        Kind::SeSpatial(v) => {
            serde_json::json!({"kind":"se_spatial", "token":v.token,"left":v.left,"right":v.right})
        }
        Kind::SeStack { pushed, fade } => {
            serde_json::json!({"kind":"se_stack","pushed":pushed,"fade":fade})
        }
        Kind::Room { room } => serde_json::json!({"kind": "room", "room": room}),
        Kind::SeStop { key, mask, fade } => serde_json::json!({
            "kind": "se_stop",
            "key": format!("{key:#010x}"),
            "mask": format!("{mask:#010x}"),
            "fade": fade,
        }),
        Kind::LoadBank { slot, alias } => {
            serde_json::json!({"kind": "load_bank", "slot": slot, "alias": alias})
        }
        Kind::VoiceBase { word, base } => {
            serde_json::json!({"kind": "voice_base", "word": word, "base": base})
        }
        Kind::BgmSet {
            bank,
            music,
            volume,
            field_08,
            field_0c,
            flags,
        } => serde_json::json!({
            "kind": "bgm_set", "bank": bank, "music": music, "volume": volume,
            "field_08": field_08, "field_0c": field_0c, "flags": flags,
        }),
        Kind::BgmPlay { bank } => serde_json::json!({"kind": "bgm_play", "bank": bank}),
        Kind::BgmStop { bank, fade } => {
            serde_json::json!({"kind": "bgm_stop", "bank": bank, "fade": fade})
        }
        Kind::BgmPause { bank, fade } => {
            serde_json::json!({"kind": "bgm_pause", "bank": bank, "fade": fade})
        }
        Kind::BgmVolume { bank, volume, time } => {
            serde_json::json!({"kind": "bgm_volume", "bank": bank, "volume": volume, "time": time})
        }
        Kind::Voice {
            base_word,
            page_voice,
            alias,
            key,
            params,
            spatial,
        } => serde_json::json!({
            "kind": "voice", "base_word": base_word, "page_voice": page_voice, "alias": alias,
            "key": format!("{key:#010x}"),
            "p5": params.p5, "p6": params.p6, "p7": params.p7, "p8": params.p8,
            "surround_pan": spatial.map(|volume| [volume.left, volume.right]),
        }),
    };
    if let Some(map) = row.as_object_mut() {
        map.insert("tick".to_owned(), serde_json::json!(record.tick));
        map.insert(
            "generation".to_owned(),
            serde_json::json!(record.generation),
        );
        map.insert("order".to_owned(), serde_json::json!(record.order));
        map.insert(
            "family".to_owned(),
            serde_json::json!(record.kind.family().name()),
        );
        map.insert(
            "opcode".to_owned(),
            serde_json::json!(record.kind.opcode().map(|code| format!("{code:#04x}"))),
        );
    }
    row
}

fn event_json(event: &SessionEvent) -> serde_json::Value {
    match event {
        SessionEvent::MapLoadRequested {
            tick,
            slot,
            map,
            disk,
        } => serde_json::json!({
            "kind": "map_load_requested", "tick": tick, "slot": slot, "map": map,
            "disk": disk.map(|disk| disk.0)}),
        SessionEvent::MapReleased { tick, slot } => {
            serde_json::json!({"kind": "map_released", "tick": tick, "slot": slot})
        }
        SessionEvent::MapTransitionStarted { tick, transition } => serde_json::json!({
            "kind": "map_transition_started", "tick": tick, "map": transition.map,
            "to_slot": transition.to_slot, "fade_frames": transition.fade_frames}),
        SessionEvent::MapTransitionFinished { tick, map } => {
            serde_json::json!({"kind": "map_transition_finished", "tick": tick, "map": map})
        }
        SessionEvent::EventFileSelected { tick, file } => {
            serde_json::json!({"kind": "event_file_selected", "tick": tick, "file": file})
        }
        SessionEvent::PackageNeeded {
            tick,
            actor,
            entity,
            disk,
        } => serde_json::json!({
            "kind": "package_needed", "tick": tick, "actor_slot": actor.index,
            "actor_generation": actor.generation, "entity": entity,
            "disk": disk.map(|disk| disk.0)}),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn run(
    game_path: &Path,
    event: &str,
    ticks: u32,
    report: Option<&PathBuf>,
    checkpoint_every: u64,
    seek: Option<u64>,
    mode: u8,
    seed: u32,
    schedule_percent: f32,
    current_character: u16,
    particle_fast_seed: u32,
    window_auto_confirm: Option<u32>,
    balloon_auto_row: Option<u32>,
    debug_block: Option<bool>,
    debug_pad_auto_press: Option<u32>,
    debug_pad_row: Option<u32>,
    preload_trigger_map: bool,
    starting_map: Option<u32>,
    rows_from: Option<u64>,
    profile: Option<&PathBuf>,
    world_clock_ticks: Option<i32>,
    window_inputs: &[(u64, lycoris_engine::message::WindowInput)],
    message_auto_advance: bool,
    voice_source_2: Option<&PathBuf>,
    dual_voice_wait: bool,
    accuracy_preview: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(path) = report
        && path.exists()
    {
        return Err(format!("refusing to overwrite {}", path.display()).into());
    }
    let (file, script) = parse_event(event)?;
    let source = open_source(game_path, DEFAULT_READ_LIMIT)?;
    let revision = source.revision()?;
    let build = lycoris_formats::build::identify(source.as_ref())
        .map(|identity| identity.build)
        .unwrap_or(GameBuild::Unknown);
    // The save profile is read from the same source and revision before the
    // session provider opens it. Without `--profile`, no persistent save
    // profile is installed; source-qualified services still use this source.
    let prepared_profile = match profile {
        Some(path) => Some(crate::profile_commands::prepare(
            source.as_ref(),
            build,
            format!("{revision:?}"),
            Some(path.as_path()),
        )?),
        None => None,
    };
    drop(source);
    let (mut assets, session_build, session_revision) = SourceAssets::open(game_path)?;
    if session_build != build || session_revision != format!("{revision:?}") {
        return Err("game source changed while preparing the session profile".into());
    }
    // The dual-language recording mode's second voice source. Attached before
    // the session starts so the first voiced page can already ask it.
    let second_voice_note = match voice_source_2 {
        Some(path) => Some(assets.attach_second_voice_source(path)?),
        None => None,
    };
    if dual_voice_wait && second_voice_note.is_none() {
        return Err(
            "--dual-voice-wait needs --voice-source-2: there is no second lane to wait for".into(),
        );
    }
    let high = file & 0x8000 != 0;
    let payload = assets
        .payload(high, file & 0x7fff, script)?
        .ok_or_else(|| format!("event {file}/{script} has no EVD payload"))?;

    let identity = PreparedIdentity {
        source_revision: format!("{revision:?}"),
        build,
        semantic_version: env!("CARGO_PKG_VERSION"),
        layout_version: LAYOUT_VERSION,
    };
    let entry = EventEntry {
        file: file as i32,
        script,
        mode,
        schedule_percent,
    };
    // Dependency discovery walks the entry script and every nested start it can
    // resolve *statically*. It executes nothing and advances no RNG.
    let discovery_limits = DiscoveryLimits::default();
    let mut prewarm = lycoris_session_assets::PrewarmReport::default();
    let mut prepared = {
        // Map-qualified mode 3 uses the same provider as runtime execution;
        // person modes and an unknown map remain named unresolved inputs.
        let mut resolver =
            |nested: lycoris_engine::session::NestedScript| match (nested.map, nested.mode) {
                (_, 1) => {
                    let (nested_high, nested_file) = match nested.file {
                        Some(id) if id >= 0 => (id & 0x8000 != 0, (id & 0x7fff) as u32),
                        _ => (high, file & 0x7fff),
                    };
                    assets.payload(nested_high, nested_file, nested.script)
                }
                (Some(map), 3) => {
                    prewarm.merge(assets.prepare_map_for_script(map, || false)?);
                    assets.map_script(map, nested.script)
                }
                _ => Ok(None),
            };
        PreparedEvent::discover_with_files(
            identity,
            entry,
            Arc::clone(&payload),
            discovery_limits,
            &mut resolver,
        )?
    };
    // Match GUI Play's preparation contract. Discovery only finds dependencies;
    // their map/effect answers must be resident before PlaybackSession::start.
    // In particular, an authored absence of WorldWind is a prepared answer,
    // not permission to substitute an empty list on a cold runtime cache miss.
    // The map a trigger-launched event enters on is named by no command in the
    // event's own script, so discovery cannot see it
    // (`lycoris_engine::trigger_entry`). It is added to the dependency set here,
    // before the prewarm below, so preparation covers it like any other map.
    if starting_map.is_some() && !preload_trigger_map {
        return Err("a starting-map choice requires --preload-map on".into());
    }
    if preload_trigger_map {
        let row = lycoris_engine::world::EventAssets::trigger_map_entry(
            &mut assets,
            file as i32,
            script,
        )?;
        if starting_map.is_some() && row.is_none() {
            return Err("this event has no starting-map entry to override".into());
        }
        if let Some(row) = row
            && let Some(map) =
                lycoris_engine::trigger_entry::entry_map_with_override(&row, starting_map)?
        {
            prepared.add_map_dependency(map);
        }
    }
    prewarm.merge(assets.prewarm(&prepared.dependencies, || false)?);
    prepared.diagnostics.push(DiagnosticEvent {
        severity: lycoris_core::Severity::Info,
        code: "session.prepare.provider_prewarm".to_owned(),
        message: format!(
            "static provider caches prepared before the first Run: {} packages, {} model chains, \
             {} landscapes, {} map script tables; {} unavailable/error notes; no script or pose replay",
            prewarm.packages, prewarm.models, prewarm.landscapes, prewarm.map_scripts, prewarm.notes.len(),
        ),
        build, source: None, event: u16::try_from(file).ok().map(lycoris_core::EventId),
        script: u16::try_from(script).ok().map(lycoris_core::ScriptId), opcode: None, tick: None,
    });
    for note in prewarm.notes {
        prepared.diagnostics.push(DiagnosticEvent {
            severity: lycoris_core::Severity::Warning,
            code: "session.prepare.provider_prewarm_unavailable".to_owned(),
            message: note,
            build,
            source: None,
            event: u16::try_from(file).ok().map(lycoris_core::EventId),
            script: u16::try_from(script).ok().map(lycoris_core::ScriptId),
            opcode: None,
            tick: None,
        });
    }
    let prepared_diagnostics = prepared.diagnostics.clone();
    let dependencies = dependencies_json(&prepared.dependencies);
    let discovery = &prepared.discovery;
    let discovery_json = serde_json::json!({
        "scripts_walked": discovery.scripts_walked,
        "bytes_walked": discovery.bytes_walked,
        "commands_walked": discovery.commands_walked,
        "truncated": discovery.truncated,
        "unresolved": discovery.unresolved.iter().map(|row| serde_json::json!({
            "opcode": row.opcode, "value": row.value})).collect::<Vec<_>>(),
    });

    let policy = PlaybackPolicy {
        current_character,
        // Independent fast LCG seed; Knuth uses the session --seed.
        particle_fast_seed,

        window_auto_confirm,

        message_auto_advance,
        balloon_auto_row,
        debug_pad_auto_press,
        debug_pad_row,
        // `--preload-map`. On for the same reason the knob's default is on: an
        // event a map trigger launches began on the console with that map
        // already settled and the player already standing on it.
        preload_trigger_map,
        starting_map_override: starting_map,

        world_clock_start_ticks: world_clock_ticks,
        // `--dual-voice-wait`. Off by default and a stated departure from
        // console timing: with it a voiced page holds until **both** lanes'
        // clips have ended.
        dual_voice_wait,
        // `--accuracy preview`: continue past renderer-owned command forms a
        // headless run cannot qualify. Continuation is not native acceptance.
        accuracy: if accuracy_preview {
            lycoris_engine::accuracy::AccuracyPolicy::Preview
        } else {
            lycoris_engine::accuracy::AccuracyPolicy::Strict
        },
        ..PlaybackPolicy::default()
    };
    let policy_json = serde_json::json!({
        "accuracy": if accuracy_preview { "preview" } else { "strict" },
        "unowned_condition_handler_result": policy.unowned_condition_handler_result,
        "unowned_loading_bits_hold": policy.unowned_loading_bits_hold,
        "loading_wait_runs": policy.loading_wait_runs,
        "unresolved_host_triggers_hold": policy.unresolved_host_triggers_hold,
        "message_auto_advance": policy.message_auto_advance,
        "window_auto_confirm": policy.window_auto_confirm,
        "balloon_auto_row": policy.balloon_auto_row,
        "debug_pad_auto_press": policy.debug_pad_auto_press,
        "debug_pad_row": policy.debug_pad_row,
        "time_transition_frames": policy.time_transition_frames,
        "current_character": policy.current_character,
        "world_clock_start_ticks": policy.world_clock_start_ticks,
        "world_clock_running": policy.world_clock_running,
        "change_map_runs_map_script": policy.change_map_runs_map_script,
        "slot_zero_load_enters_settled": policy.slot_zero_load_enters_settled,
        "preload_trigger_map": policy.preload_trigger_map,
        "starting_map_override": policy.starting_map_override,
        "default_armour_modeling_type": policy.default_armour_modeling_type,
        "starting_equipment": policy.starting_equipment,
        "widescreen": policy.widescreen,
        "frame_scale": policy.frame_scale,
        "voice_timing": policy.voice_timing,
        "dual_voice_wait": policy.dual_voice_wait,
        "voice_source_2": voice_source_2.map(|path| path.display().to_string()),
        "voice_source_2_note": second_voice_note,
        "map_load_completes_immediately": policy.map_load_completes_immediately,
        "particle_fast_seed": policy.particle_fast_seed,
        "particle_authored_map_frames": policy.particle_authored_map_frames,
        "particle_unsupported_tree_skip": policy.particle_unsupported_tree_skip,
        "knobs": PlaybackPolicy::knobs().iter().map(|knob| serde_json::json!({
            "name": knob.name, "reason": knob.reason, "default": knob.default,
        })).collect::<Vec<_>>(),
        "note": "actual session policy values, not engine behaviour; knobs lists catalog defaults and reasons, not overrides",
    });

    let mut options = SessionOptions::new(
        EventFlags::from_words([0; 256]),
        EngineRandom::from_seed(seed),
    );
    options.policy = policy;
    options.checkpoints = CheckpointLimits {
        interval: checkpoint_every,
        ..CheckpointLimits::default()
    };
    options.history = HistoryLimits::default();
    options.rate = TickRate::default();

    let profile_json = match &prepared_profile {
        Some(applied) => {
            let ready = applied
                .seed
                .ready()
                .ok_or("the title initializer produced no seed")?;
            serde_json::json!({
                "file": profile.map(|path| path.display().to_string()),
                "format": format!(
                    "{} {}",
                    lycoris_engine::profile::PROFILE_FORMAT,
                    lycoris_engine::profile::PROFILE_VERSION
                ),
                "initializer": crate::profile_commands::initializer_json(&applied.initializer),
                "applied": crate::profile_commands::applied_json(
                    &applied.profile,
                    &applied.applied,
                ),
                "state": crate::profile_commands::state_json(&ready.state),
            })
        }
        None => serde_json::json!({
            "file": serde_json::Value::Null,
            "note": "no --profile: the unseeded compatibility path, all flags clear and no                      personal records, exactly as every earlier headless run",
        }),
    };
    let mut session = match &prepared_profile {
        Some(applied) => {
            PlaybackSession::start_seeded(prepared, Box::new(assets), options, &applied.seed)?
        }
        None => PlaybackSession::start(prepared, Box::new(assets), options)?,
    };

    let debug_block_applied = match debug_block {
        Some(value) => {
            let ok =
                session.set_config_event_flag(lycoris_engine::debug_block::DEBUG_BLOCK_FLAG, value);
            serde_json::json!({
                "requested": if value { "on" } else { "off" },
                "written": ok,
                "flag": lycoris_engine::debug_block::DEBUG_BLOCK_FLAG,
                "writer": "Explicit debug script entry",
            })
        }
        None => serde_json::json!({
            "requested": "profile",
            "written": false,
            "flag": lycoris_engine::debug_block::DEBUG_BLOCK_FLAG,
            "note": "left as the run found it; the unseeded path has every flag clear and the                      fresh profile sets no flag above 1809",
        }),
    };

    let mut rows = Vec::new();
    let mut digests: Vec<(u64, String)> = Vec::new();
    let mut events = Vec::new();
    let mut refusals = 0u64;
    let mut ran = 0u64;
    let mut finished_at = None;
    // Every typed audio request the session published, and the span of every
    // voiced page it held. `TickSnapshot::audio` is the same batch an
    // `AudioRequestSource` yields, so these rows are the report of the
    // contract and not a second decode.
    let mut audio_requests: Vec<serde_json::Value> = Vec::new();
    let mut voice_spans: Vec<serde_json::Value> = Vec::new();
    let mut open_voice: Option<(u32, u64, u64, u64, u64)> = None;

    let mut message_windows: Vec<serde_json::Value> = Vec::new();
    let mut open_window: Option<MessageWindow> = None;

    let mut face_spans: Vec<serde_json::Value> = Vec::new();
    let mut focus_rows: Vec<serde_json::Value> = Vec::new();
    let mut open_faces: Vec<(u16, u32, &'static str, u64, u64, f32)> = Vec::new();
    // `--window-input`, applied exactly where the viewer's transport applies a
    // keyboard press: on the session's own input queue, before the Run whose
    // `World::set_tick` consumes one of them.
    let mut scripted_rows: Vec<serde_json::Value> = Vec::new();
    let mut scripted_cursor = 0usize;
    // The event chain: one row per script slot that started or ended, and the
    // live set the diff is taken against.
    let mut chain_rows: Vec<serde_json::Value> = Vec::new();
    let mut chain_live: Vec<(usize, u8, u32)> = Vec::new();
    for _ in 0..ticks {
        let next_tick = ran + 1;
        while let Some((tick, input)) = window_inputs.get(scripted_cursor).copied() {
            if tick > next_tick {
                break;
            }
            session.push_window_input(input);
            scripted_rows.push(serde_json::json!({
                "requested_tick": tick,
                "delivered_tick": next_tick,
                "key": input.name(),
            }));
            scripted_cursor += 1;
        }
        let outcome = session.run()?;
        ran += 1;
        {
            let tick = outcome.tick.0;
            let publication = session.world().face_publication();
            let mut seen: Vec<(u16, u32, &'static str, f32)> = Vec::new();
            for actor in &publication.actors {
                // The blink channel is `+0x1CC`; every other channel with a
                // live weight is the mouth or the expression, and the two are
                // told apart by that index alone.
                for weight in &actor.weights {
                    if weight.weight == 0.0 {
                        continue;
                    }

                    let bit = u32::from(weight.channel);
                    let spoken = bit < 16 && actor.speak_mask & (1u16 << bit) != 0;
                    let lane = if weight.channel == actor.blink_channel {
                        "blink"
                    } else if spoken {
                        "mouth"
                    } else {
                        "expression"
                    };
                    match seen.iter_mut().find(|row| {
                        row.0 == actor.actor.index
                            && row.1 == actor.actor.generation
                            && row.2 == lane
                    }) {
                        Some(row) => row.3 = row.3.max(weight.weight),
                        None => seen.push((
                            actor.actor.index,
                            actor.actor.generation,
                            lane,
                            weight.weight,
                        )),
                    }
                }
            }
            for open in &mut open_faces {
                if let Some(row) = seen
                    .iter()
                    .find(|row| row.0 == open.0 && row.1 == open.1 && row.2 == open.2)
                {
                    open.4 = tick;
                    open.5 = open.5.max(row.3);
                }
            }
            for row in &seen {
                if !open_faces
                    .iter()
                    .any(|open| open.0 == row.0 && open.1 == row.1 && open.2 == row.2)
                {
                    open_faces.push((row.0, row.1, row.2, tick, tick, row.3));
                }
            }
            let ended: Vec<_> = open_faces
                .iter()
                .filter(|open| open.4 != tick)
                .copied()
                .collect();
            open_faces.retain(|open| open.4 == tick);
            for (slot, generation, lane, start, end, peak) in ended {
                if face_spans.len() < MAX_ROWS {
                    face_spans.push(serde_json::json!({
                        "slot": slot,
                        "generation": generation,
                        "lane": lane,
                        "start_tick": start,
                        "end_tick": end,
                        "runs": end.saturating_sub(start) + 1,
                        "peak_weight": peak,
                    }));
                }
            }
        }
        digests.push((outcome.tick.0, outcome.digest.clone()));

        {
            let file = session.world().event_file;
            let map = session.world().map.displayed;
            let live: Vec<(usize, u8, u32)> = session
                .interpreter()
                .slots()
                .iter()
                .filter(|slot| slot.cursor.0.is_some())
                .map(|slot| (slot.index, slot.defaults.status & 0x0f, slot.script_number))
                .collect();
            for row in &live {
                if !chain_live.contains(row) && chain_rows.len() < MAX_ROWS {
                    chain_rows.push(serde_json::json!({
                        "tick": outcome.tick.0, "kind": "start", "slot": row.0,
                        "mode": row.1, "script": row.2, "event_file": file, "map": map,
                    }));
                }
            }
            for row in &chain_live {
                if !live.contains(row) && chain_rows.len() < MAX_ROWS {
                    chain_rows.push(serde_json::json!({
                        "tick": outcome.tick.0, "kind": "end", "slot": row.0,
                        "mode": row.1, "script": row.2, "event_file": file, "map": map,
                    }));
                }
            }
            chain_live = live;
        }

        if let Some(snapshot) = session.history().peek(outcome.tick) {
            let focus = snapshot.map.focus;
            if focus.behind && focus_rows.len() < MAX_ROWS {
                focus_rows.push(serde_json::json!({
                    "tick": outcome.tick.0,
                    "behind": focus.behind,
                    "front": focus.front,
                    "focus_244": focus.focus_distance,
                    "f_250": focus.f_value,
                    "scale_278": focus.scale_x,
                    "near_298": focus.near_z,
                    "window": focus.window_width,
                }));
            }
        }
        if let Some(snapshot) = session.history().peek(outcome.tick) {
            for record in &snapshot.audio.requests {
                if audio_requests.len() < MAX_ROWS {
                    audio_requests.push(audio_request_json(record));
                }
            }
            let state = &snapshot.audio.state;
            // With the dual-language mode on, a page is still voiced while
            // *either* lane's record is in use, which is the same rule
            // `talk::dual_lane_answer` folds for the wait predicate.
            let playing = state.voice.playing() || state.voice_secondary.playing();
            let alias = state.voice.alias.unwrap_or(0);
            let restart = matches!(open_voice, Some((open, start, ..))
                if playing && (open != alias || start != state.voice.started_tick));
            if let Some((open, start, body, holds, second_body)) = open_voice
                && (!playing || restart)
            {
                voice_spans.push(serde_json::json!({
                    "alias": open,
                    "started_tick": start,
                    "ended_tick": outcome.tick.0,
                    "body_ticks": body,
                    // The dual-language mode's second lane: zero when it is
                    // off or when this line is voiced in one language only.
                    // The page holds to whichever of the two is longer.
                    "secondary_body_ticks": second_body,
                    "longer_lane": if second_body > body { 2 } else { 1 },
                    "held_runs": state.voice_hold_runs.saturating_sub(holds),
                    "cut": state.voice.alias.is_none() && state.voice.elapsed < body,
                }));
                open_voice = None;
            }
            if (playing || state.voice_secondary.playing()) && open_voice.is_none() {
                open_voice = Some((
                    alias,
                    state.voice.started_tick,
                    state.voice.ticks,
                    state.voice_hold_runs,
                    state.voice_secondary.ticks,
                ));
            }
            let message = &snapshot.message;
            let tick = outcome.tick.0;
            let open = message.window_open();

            let ending = open_window
                .as_ref()
                .is_some_and(|window| !open || window.packet != message.packet);
            if ending && let Some(window) = open_window.take() {
                message_windows.push(window.finish(tick));
            }
            if open {
                let window = open_window.get_or_insert_with(|| MessageWindow::open(tick, message));
                // The laid page lives in the world beside the packet bytes,
                // not in the tick snapshot, so it is read from the session at
                // the same Run the snapshot came from.
                window.step(tick, message, &state, session.world().talk.runtime.page());
            }
        }
        if outcome.publication_refused.is_some() {
            refusals += 1;
        }
        for event in &outcome.events {
            if events.len() < MAX_ROWS {
                events.push(event_json(event));
            }
        }
        // `--rows-from` only decides *which* Runs get a row; every counter,
        // digest and end-of-run section above and below is computed on every
        // Run either way, so a windowed report is the same run as an unwindowed
        // one with the earlier rows dropped.
        if rows.len() < MAX_ROWS && outcome.tick.0 >= rows_from.unwrap_or(0) {
            let snapshot = session.history().peek(outcome.tick);
            let visible = snapshot
                .map(|snapshot| snapshot.actors.iter().filter(|actor| actor.visible).count())
                .unwrap_or(0);
            // The animation state per actor, per tick: the clip, the counter
            // and the blend `|T|`. Only actors the animation reaches are listed
            // — an actor with no clip contributes no row, which is what "this
            // session animates nothing for it" looks like.
            let animation: Vec<serde_json::Value> = snapshot
                .map(|snapshot| {
                    snapshot
                        .actors
                        .iter()
                        .filter(|actor| {
                            actor.animation_index.is_some()
                                || actor.animation_parked != 0
                                || actor.sub_animation.is_some()
                        })
                        .map(|actor| {
                            let pose = snapshot.poses.iter().find(|pose| pose.actor == actor.id);

                            let modifier_rows: Vec<serde_json::Value> = pose
                                .into_iter()
                                .flat_map(|pose| pose.tracks.tracks())
                                .filter(|track| {
                                    track.pose.rgba.iter().any(Option::is_some)
                                        || track.pose.uv_shift.iter().any(Option::is_some)
                                })
                                .take(8)
                                .map(|track| {
                                    serde_json::json!({
                                        "track": String::from_utf8_lossy(
                                            track.name.split(|byte| *byte == 0).next()
                                                .unwrap_or(&track.name),
                                        ),
                                        "rgba": track.pose.rgba,
                                        "uv_shift": track.pose.uv_shift,
                                    })
                                })
                                .collect();
                            serde_json::json!({

                                "sub_animation": actor.sub_animation.map(|sub| {
                                    serde_json::json!({
                                        "clip_word": format!("{:#010x}", sub.clip_word),
                                        "clip": sub.clip.map(|clip| clip.to_string()),
                                        "counter": sub.counter,
                                        "frame": sub.frame,
                                        "start_frame": sub.start_frame,
                                        "end_frame": sub.end_frame,
                                        "play_speed": sub.play_speed,
                                        "repeats": sub.repeats,
                                        "tracks": sub.tracks,
                                        "lanes": sub.lanes,
                                        "unbound_tracks": sub.unbound_tracks,
                                        "serial": sub.serial,
                                    })
                                }),
                                "modifier_rows": modifier_rows,
                                "slot": actor.id.index,
                                "character": actor.character,

                                "modelling_selector": actor.modelling_selector,
                                "clip": actor.animation_clip.map(|clip| clip.to_string()),
                                "index": actor.animation_index,
                                "frame": actor.animation_counter,
                                "blend": actor.animation_blend,
                                "serial": actor.animation_serial,
                                "switches": actor.animation_switches,
                                "blends": actor.animation_blends,
                                "parked": actor.animation_parked,
                                "root_delta": actor.root_delta,

                                "position": actor.placement.position.as_array(),
                                "yaw": actor.placement.posture.yaw,
                                "move_state": actor.move_state,
                                "move_index": actor.move_index,
                                "remaining": actor.move_remaining,
                                "floor_height": actor.floor_height,

                                "alpha_58c": actor.camera_alpha,
                                "posed_tracks": pose.map(|pose| pose.tracks.len()),
                                "blended_channels": pose.map(|pose| pose.blended_channels),
                                "refusals": pose.map(|pose| pose.refusals),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();

            let message_row = snapshot.map(|snapshot| {
                serde_json::json!({
                    "file_slot": snapshot.message.file_slot,
                    "packet": snapshot.message.packet,
                    "page": snapshot.message.page,
                    "revealed": snapshot.message.revealed,
                    "total": snapshot.message.total,
                    "signal": snapshot.message.signal,
                    "wait_remaining": snapshot.message.wait_remaining,
                    "wait_flags": snapshot.message.wait_flags,
                    "text_slot": snapshot.message.text_slot,
                    "speaker": snapshot.message.speaker.map(|(index, entry)| {
                        serde_json::json!({"index": index, "character": entry.character})
                    }),

                    "voice_state": snapshot.audio.state.voice_state,
                    "voice_alias": snapshot.audio.state.voice.alias,
                    "voice_remaining_ticks": snapshot.audio.state.voice.remaining(),
                })
            });
            let map_object_frames: Vec<serde_json::Value> = session
                .world()
                .map
                .object_animation
                .frames
                .iter()
                .filter(|frame| frame.written_this_run)
                .map(|frame| {
                    let end = frame
                        .name
                        .iter()
                        .position(|byte| *byte == 0)
                        .unwrap_or(frame.name.len());
                    serde_json::json!({
                        "name": String::from_utf8_lossy(&frame.name[..end]),
                        "frame": frame.frame,
                    })
                })
                .collect();
            rows.push(serde_json::json!({
                "tick": outcome.tick.0,
                "digest": outcome.digest,
                "message": message_row,
                "commands": outcome.report.commands,
                "active_slots": outcome.report.active,
                "blocked_slots": outcome.report.blocked,

                "holds": hold_rows(&outcome.report.holds),

                "script_slots": session
                    .interpreter()
                    .slots()
                    .iter()
                    .filter(|slot| slot.cursor.0.is_some())
                    .map(|slot| serde_json::json!({
                        "slot": slot.index,
                        "script": slot.script_number,
                        "offset": slot.cursor.0,
                    }))
                    .collect::<Vec<_>>(),
                "actors": session.world().actors.live(),
                "visible": visible,
                "map": session.world().map.displayed,

                "map_animation_counter": session.world().map.animation.frame,
                "map_animation_frame": session.world().map.animation.evaluated,

                "map_object_frames": map_object_frames,
                "animation": animation,
                "publication_refused": outcome.publication_refused.map(|error| error.code()),
            }));
            if !session.world().script_sprites.is_pristine()
                && let Some(row) = rows.last_mut().and_then(serde_json::Value::as_object_mut)
            {
                let state = &session.world().script_sprites;
                row.insert(
                    "script_sprites".to_owned(),
                    serde_json::json!({
                        "active_moves": state.active_moves(),
                        "slots": state.published().iter().map(|item| serde_json::json!({
                            "group": item.group, "slot": item.slot,
                            "priority": item.group_priority, "depth": item.depth,
                            "position": item.sprite.position, "size": item.sprite.size,
                            "scale": item.sprite.scale, "corners": item.sprite.corners,
                            "alpha": item.sprite.corners.map(|colour| colour >> 24),
                            "render_support": format!("{:?}", item.render_support),
                        })).collect::<Vec<_>>(),
                    }),
                );
            }
        }
        if outcome.finished {
            finished_at = Some(outcome.tick.0);
            break;
        }
    }

    if let Some(window) = open_window.take() {
        message_windows.push(window.finish(session.world().tick()));
    }
    for (slot, generation, lane, start, end, peak) in open_faces {
        if face_spans.len() < MAX_ROWS {
            face_spans.push(serde_json::json!({
                "slot": slot,
                "generation": generation,
                "lane": lane,
                "start_tick": start,
                "end_tick": end,
                "runs": end.saturating_sub(start) + 1,
                "peak_weight": peak,
                "open_at_end": true,
            }));
        }
    }
    // Everything below the seek describes the *uninterrupted* run, so the
    // counters are read before the seek replays anything into them.
    let stats = session.stats();
    let animation_stats = lycoris_engine::session::animation_stats(session.world());
    // Which clips each actor actually played, and how many switches and blends
    // it took. Read from the live world, so it is the whole run's total rather
    // than the last tick's.
    let mut clips_played: BTreeMap<String, u64> = BTreeMap::new();
    let mut animation_actors = Vec::new();
    for actor in session.world().actors.iter() {
        if actor.animation.switches == 0
            && actor.animation.clips_played.is_empty()
            && actor.animation_sets.iter().all(Option::is_none)
        {
            continue;
        }
        for clip in &actor.animation.clips_played {
            *clips_played.entry(clip.to_string()).or_default() += 1;
        }
        animation_actors.push(serde_json::json!({
            "slot": actor.id.index,
            "character": actor.number,
            "variant": actor.packed & 0xff,
            "modelling_selector": actor.modelling_selector,
            "switches": actor.animation.switches,
            "complement_blends": actor.animation.blends,
            "clips_played": actor.animation.clips_played.iter()
                .map(ClipAddress::to_string).collect::<Vec<_>>(),
            "clip": actor.animation.clip.map(|clip| clip.to_string()),
            "posed_tracks": actor.animation.pose.len(),
            "animation_sets": actor.animation_sets,
            "head_look_requested": actor.animation.head_look_requested,
        }));
    }
    let animation_json = serde_json::json!({
        "parked": animation_stats.parked,
        "switches_taken": animation_stats.switches,
        "complement_blends": animation_stats.complement_blends,
        "blended_ticks": animation_stats.blended_ticks,
        "poses_sampled": animation_stats.poses_sampled,
        "clips_resolved": animation_stats.clips_resolved,
        "root_proxy_clamped": animation_stats.root_proxy_clamped,
        "move_end_differ_edits": animation_stats.move_end_differ_edits,
        "clips_unresolved": animation_stats.clips_unresolved,
        "clips_substituted": animation_stats.clips_substituted,
        "clips_finished": animation_stats.clips_finished,
        "loops": animation_stats.loops,
        "ez_resolved": animation_stats.ez_resolved,
        "ez_unresolved": animation_stats.ez_unresolved,
        "differ_applications": animation_stats.differ_applications,

        "sub_arms": animation_stats.sub_arms,
        "sub_arms_refused_by_gate": animation_stats.sub_arms_refused_by_gate,
        "sub_stops": animation_stats.sub_stops,
        "sub_poses_sampled": animation_stats.sub_poses_sampled,
        "sub_loops": animation_stats.sub_loops,
        "sub_tracks_overlaid": animation_stats.sub_tracks_overlaid,
        "sub_lanes_overlaid": animation_stats.sub_lanes_overlaid,
        "actors": animation_actors,
        "clips_played": clips_played,
        "note": "Animation switches are counted separately from parked selections. A switch with a non-zero complement duration snapshots each animated node's current local transform at the negative duration for blending.",
    });
    // Per-family execution: the three arrays `WorldStats` keeps, so a report
    // states "executed versus diagnosed" per family without a second pass over
    // the diagnostics.
    let family_json: Vec<serde_json::Value> = stats
        .families()
        .into_iter()
        .map(|(family, seen, executed, diagnosed)| {
            serde_json::json!({
                "family": family.as_str(),
                "seen": seen,
                "executed": executed,
                "diagnosed": diagnosed,
            })
        })
        .collect();

    let triggers_json: Vec<serde_json::Value> = (0..16usize)
        .filter(|index| {
            stats.trigger_answered_by_type[*index] != 0
                || stats.trigger_unresolved_by_type[*index] != 0
        })
        .map(|index| {
            serde_json::json!({
                "type": index,
                "name": lycoris_engine::wait::kind_info(index as u8)
                    .map_or("undocumented", |row| row.name),
                "answered": stats.trigger_answered_by_type[index],
                "held": stats.trigger_held_by_type[index],
                "unresolved": stats.trigger_unresolved_by_type[index],
            })
        })
        .collect();

    let visibility = &session.world().map.visibility;
    let background_visibility = serde_json::json!({
        "applied": visibility.applied(),
        "dropped": visibility.dropped(),
        "slot_0_display": visibility.display(0),
        "names": visibility.ops().iter().map(|op| serde_json::json!({
            "slot": op.slot,
            "name": String::from_utf8_lossy(op.prefix()).to_string(),
            "value": op.value,
            "with_children": op.with_children,
        })).collect::<Vec<_>>(),
        "hidden": visibility.hidden(0).iter()
            .map(|name| String::from_utf8_lossy(name).to_string())
            .collect::<Vec<_>>(),
        "note": "Visibility matching compares at most sixteen name bytes, so each row is a prefix. The scene owner replays these rows to update the visibility flag.",
    });
    let camera = session.world().camera_system.stats;
    let camera_frame = session.world().camera_system.frame;

    let camera_slots: Vec<serde_json::Value> = {
        use lycoris_engine::camera_runtime::MoveKind;
        [
            MoveKind::CameraPosition,
            MoveKind::TargetPosition,
            MoveKind::ZoomBase,
            MoveKind::Scale254,
            MoveKind::Roll,
            MoveKind::Fov,
            MoveKind::Field250,
            MoveKind::Field244,
        ]
        .into_iter()
        .filter_map(|kind| {
            session.world().camera_system.system.slot(kind).map(|rate| {
                serde_json::json!({
                    "kind": format!("{kind:?}"),
                    "time": rate.time(),
                    "end": rate.end(),
                    "keys": rate.controller().points().len(),
                    "linear": rate.controller().linear(),
                })
            })
        })
        .collect()
    };
    let camera_json = serde_json::json!({
        "mode": format!("{:?}", session.world().camera_system.system.mode()),
        "frames_produced": camera.frames,
        "requests_applied": camera.requests_applied,
        "requests_reported": camera.requests_reported,
        "rail_poses": camera.rail_poses,
        "animation_poses": camera.animation_poses,
        "capture_resolutions": camera.capture_resolutions,
        "moving": session.world().camera_system.system.moving(),
        "slots": camera_slots,
        "zoom_base": session.world().camera_system.system.zoom_base(),
        "capture_character": session.world().camera_system.capture_character
            .map(|(character, variant)| serde_json::json!({
                "character": character, "variant": variant})),
        "final_frame": camera_frame.map(|frame| serde_json::json!({
            "eye": frame.eye,
            "target": frame.target,
            "roll": frame.roll,
            "angle_260": frame.angle_260,
            "ratio_27c": frame.ratio_27c,
            "scale_254": frame.scale_254,
            "scale_258": frame.scale_258,
            "scale_x": frame.scale_x,
            "scale_y": frame.scale_y,
            "near_z": frame.near_z,
        })),
        // The first Run that produced a pose, so a reader can check that the
        // published `+0x260` is the event's own lens from the first frame it
        // could possibly matter on, not only at the end of the run.
        "focus_rows": focus_rows,
        "first_frame_tick": session.world().camera_system.first_frame_tick,
        "first_frame": session.world().camera_system.first_frame.map(|frame| serde_json::json!({
            "angle_260": frame.angle_260,
            "angle_260_bits": format!("{:#010x}", frame.angle_260.to_bits()),
            "scale_x": frame.scale_x,
            "scale_y": frame.scale_y,
            "near_z": frame.near_z,
            "flag_3dd": frame.flag_3dd,
        })),

        "lens_bound": camera.lens_bound,
        "lens_unbound": camera.lens_unbound,

        "cuts": session.world().camera_system.cuts.iter().map(|cut| serde_json::json!({
            "tick": cut.tick,
            "selector": cut.name.selector,
            "cut": cut.name.cut,
            "bound": cut.bound,
            "angle_260": cut.frame.angle_260,
            "scale_254": cut.frame.scale_254,
            "scale_258": cut.frame.scale_258,
            "ratio_27c": cut.frame.ratio_27c,
            "scale_x": cut.frame.scale_x,
            "scale_y": cut.frame.scale_y,
            "near_z": cut.frame.near_z,
            "eye": cut.frame.eye,
            "target": cut.frame.target,
        })).collect::<Vec<_>>(),
        "bound_lens": session.world().camera_system.bound_lens.map(|bound| serde_json::json!({
            "tick": bound.tick,
            "selector": bound.name.selector,
            "cut": bound.name.cut,
            "name": String::from_utf8_lossy(
                &lycoris_assets::camera::requested_camera_name(
                    u32::from(bound.name.selector), bound.name.cut).unwrap_or(*b"        \0"))
                .trim_end_matches('\0').to_string(),
            "angle_260": bound.lens.angle_260,
            "angle_260_bits": format!("{:#010x}", bound.lens.angle_260.to_bits()),
            "field_274": bound.lens.field_274,
            "use_offsets": bound.lens.use_offsets,
        })),
        "note": "The camera updates each tick after characters. System zoom has already been applied and must not be applied again to the frame.",
    });
    let message = session.world().talk.stats;
    let obi = session.world().messages.obi;
    let snapshot = session.world().talk.snapshot.clone();

    let glyph_metrics = match &session.world().talk.metrics {
        None => serde_json::json!({
            "asked": false,
            "note": "No window opened, so basic font data was not needed.",
        }),
        Some(lycoris_engine::message::FontMetrics::Attached(font)) => serde_json::json!({
            "asked": true,
            "spacing_table": true,
            "build": format!("{:?}", font.build()),
            "spacing_arrays": lycoris_formats::font::SPACING_MEMBERS
                .iter()
                .filter(|((page, half), _)| font.spacing(*page, *half).is_some())
                .count(),
            "fixed_pitch": font.fixed_pitch(),
            "note": "Glyph advances are (size * spacing[index]) >> 12.",
        }),
        Some(lycoris_engine::message::FontMetrics::Unavailable(reason)) => serde_json::json!({
            "asked": true,
            "spacing_table": false,
            "reason": reason,
            "note": "Without spacing data, glyph advances are (size << 5) >> 12.",
        }),
    };
    let message_json = serde_json::json!({
        "glyph_metrics": glyph_metrics,
        "windows_opened": message.windows_opened,
        "packets_unresolved": message.packets_unresolved,
        "pages_shown": message.pages_shown,
        "ticks_stepped": message.ticks_stepped,
        "events_raised": message.events_raised,
        "sounds_requested": message.sounds_requested,
        "face_requests": message.face_requests,
        "requests_applied": message.requests_applied,
        "requests_reported": message.requests_reported,

        "windows": message_windows,

        "obi": {
            "running": obi.running,
            "stage": obi.stage,
            "state": obi.state,
            "ramp": obi.ramp(),
            "visible": obi.visible(),
            "suspended": obi.suspended(),
            "window_result": session.world().messages.obi_window_result,
            "transitions": session.world().messages.obi_transitions
                .iter()
                .map(|(tick, before, after)| serde_json::json!({
                    "tick": tick, "from": before, "to": after}))
                .collect::<Vec<_>>(),
            "transitions_dropped": session.world().messages.obi_transitions_dropped,
            "raised_ticks": session.world().messages.obi_state_changes(3),
            "settled_up_ticks": session.world().messages.obi_state_changes(1),
            "lowered_ticks": session.world().messages.obi_state_changes(2),
            "settled_down_ticks": session.world().messages.obi_state_changes(0),
            "note": "Letterbox messages raise with 0x0B, lower with 0x0C, or snap with 1004. window_result is global event value 18; -1 means the last message targeted a window that was not running. The entity-4014 package loading stages are not simulated here, so the ramp starts on the tick that receives the raise message.",
        },

        "window_manager": window_manager_json(session.world()),

        "balloon": balloon_json(&snapshot.balloon, &snapshot.balloon_options),

        "bustup": bustup_json(&snapshot.bustup),

        "camera_side": {
            "table": snapshot.camera_side,
            "slots": snapshot.camera_side.iter()
                .map(|side| lycoris_engine::message::bustup::slot_from_camera_side(*side))
                .collect::<Vec<_>>(),
            "release_counts": snapshot.portraits.iter()
                .map(|state| state.release_count).collect::<Vec<_>>(),
            "note": "Dialogue startup assigns +100 and -100 to speakers at opposite extremes of the camera axis. Non-negative values select slot 1 on screen right; negative values select slot 0 on screen left. A release value of 65535 keeps the portrait active indefinitely.",
        },
        "final_snapshot": {
            "file_slot": snapshot.file_slot,
            "packet": snapshot.packet,
            "page": snapshot.page,
            "revealed": snapshot.revealed,
            "total": snapshot.total,
            "signal": snapshot.signal,
            "wait_remaining": snapshot.wait_remaining,
            "wait_flags": snapshot.wait_flags,
            "waiting": snapshot.waiting,
            "window_open": snapshot.window_open(),
            "speaker": snapshot.speaker.map(|(index, entry)| serde_json::json!({
                "index": index, "character": entry.character, "variant": entry.variant})),
            "box_extent": snapshot.box_extent,
        },
        "note": "Dialogue processing and text layout follow character updates. MessageSnapshot::blocking is trigger type 4.",
    });
    let audio_state = &session.world().audio;
    let audio_json = serde_json::json!({
        "requests_seen": audio_state.requests_seen,
        "requests_published": audio_state.requests_published,
        "unresolved_commands": audio_state.unresolved_commands,
        "last_request_tick": audio_state.last_request_tick,
        "by_family": {
            "se_plays": audio_state.se_plays,
            "se_stops": audio_state.se_stops,
            "bgm": audio_state.bgm_requests,
            "residency": audio_state.bank_loads,
            "voice": audio_state.voice_requests,
        },
        "voice_base": audio_state.voice_base,
        "voice_base_word": audio_state.voice_base_word,
        "event_bank_alias": audio_state.event_bank_alias,
        "bgm_playing_bank": audio_state.bgm_playing_bank,
        "voice": {
            "started": audio_state.voices_started,
            "completed": audio_state.voices_completed,
            "cut": audio_state.voices_cut,
            "lengths_unavailable": audio_state.voice_lengths_unavailable,
            "hold_runs": audio_state.voice_hold_runs,
            "final_state_2b": audio_state.voice_state,
            "spans": voice_spans,
        },
        "requests": audio_requests,
        "requests_dropped": session.world().audio_requests_dropped(),
        "note": "Audio opcodes 0x70-0x76 and dialogue sound requests publish typed records in TickSnapshot::audio. Opcodes 0x78-0x7A are reported without playback. Voice holds end when the sound body finishes because this session does not own the source playback-slot status.",
    });
    let head_look_json: Vec<serde_json::Value> = session
        .world()
        .actors
        .iter()
        .filter(|actor| actor.head_look.flags != 0 || actor.animation.head_look_requested)
        .map(|actor| {
            serde_json::json!({
                "slot": actor.id.index,
                "character": actor.number,
                "flags": actor.head_look.flags,
                "raw": actor.head_look.raw,
                "target": actor.head_look.target,
                "current": actor.head_look.current,
                "counters": actor.head_look.counters,
                "duration": actor.head_look.duration,
                "continuous": actor.head_look.continuous,
                "gaze": actor.head_look_output.gaze,
                "joints": actor.head_look_output.joints().len(),
                "look_record": actor.look_attributes.map(|attributes| serde_json::json!({
                    "joints": attributes.joints,
                    "axis_z": attributes.axis_z,
                    "pitch_min": attributes.limits.pitch_min,
                    "pitch_max": attributes.limits.pitch_max,
                    "yaw": attributes.limits.yaw,
                })),
            })
        })
        .collect();

    let face_stats = session.world().faces.stats;
    let face_publication = session.world().face_publication();
    let face_json = serde_json::json!({
        "faces_initialised": face_stats.faces_initialised,
        "faces_unresolved": face_stats.faces_unresolved,
        "processed": face_stats.processed,
        "flaps": face_stats.flaps,
        "blinks": face_stats.blinks,
        "voices_attached": face_stats.voices_attached,
        "requests_applied": face_stats.requests_applied,
        "requests_unrouted": face_stats.requests_unrouted,
        "ticks_with_weights": face_stats.ticks_with_weights,
        "actors": face_publication
            .actors
            .iter()
            .map(|actor| {
                let speaking_cycle = session
                    .world()
                    .faces
                    .get(actor.actor)
                    .map(lycoris_engine::face::FaceControl::speaking_cycle);
                serde_json::json!({
                    "slot": actor.actor.index,
                    "face_number": actor.face_number,
                    "pending_face": actor.pending_face,
                    "flags": actor.flags,
                    "blink_channel": actor.blink_channel,
                    "speak_mask": actor.speak_mask,
                    "speaking_cycle": speaking_cycle.map(|(base, range)| serde_json::json!({
                        "base": base,
                        "range": range,
                    })),
                    "blink_timer": actor.blink_timer,
                    "speak_timer": actor.speak_timer,
                    "weights": actor.weights
                        .iter()
                        .map(|weight| serde_json::json!({
                            "channel": weight.channel,
                            "morph_id": weight.morph_id,
                            "weight": weight.weight,
                        }))
                        .collect::<Vec<_>>(),
                })
            })
            .collect::<Vec<_>>(),
        "spans": face_spans,
        "note": "Each tick updates blinking, random speech, then channels 1 through 15. Morph weights range from 0 to 100. Voice playback arms mouth movement, gated by expression flag bit 5; blinking uses bit 4.",
    });

    let eye_json: Vec<serde_json::Value> = session
        .world()
        .actors
        .iter()
        .filter(|actor| actor.head_look.eye.bound)
        .map(|actor| {
            let eye = &actor.head_look.eye;
            serde_json::json!({
                "slot": actor.id.index,
                "character": actor.number,
                "eyeball_number": eye.eyeball_number(),
                "move_type": eye.move_type(),
                "saved_move_type": eye.saved_move_type(),
                "goal": eye.goal,
                "current": eye.current,
                "step": eye.step,
                "gaze": eye.gaze,
                "uv_shift_7d0": eye.uv_shift(),
                "halt": eye.halt,

                "published_uv_shift_rows": (0..actor.animation.pose.len())
                    .filter(|track| {
                        actor.animation.pose.name(*track)
                            == Some(lycoris_engine::head_look::eye::EYE_OBJECT_NAME)
                            && actor
                                .animation
                                .pose
                                .row(*track)
                                .is_some_and(|row| row.uv_shift[0].is_some())
                    })
                    .count(),
            })
        })
        .collect();
    let movement_json: Vec<serde_json::Value> = session
        .world()
        .actors
        .iter()
        .filter(|actor| actor.movement.state() != 0 || actor.floor.landscape_follow)
        .map(|actor| {
            serde_json::json!({
                "slot": actor.id.index,
                "character": actor.number,
                "state": actor.movement.state(),
                "index": actor.movement.index(),
                "remaining": actor.movement.remaining(),
                "total_distance": actor.movement.total_distance(),
                "points": actor.movement.points().len(),
                "landscape_follow": actor.floor.landscape_follow,
                "collision_attribute": actor.floor.attribute,
                "last_height": actor.floor.last_height,

                "flags": actor.movement.flags(),
                "last": actor.movement.last(),
                "transition_frames": actor.movement.transition_frames(),
                "last_root_speed": actor.movement.last_root_speed(),
                "position": actor.placement.position.as_array(),
                "posture_yaw": actor.placement.posture.yaw,
                "root_delta": actor.animation.root_delta,
                "point_records": actor
                    .movement
                    .points()
                    .iter()
                    .map(|point| {
                        serde_json::json!({
                            "x": point.x,
                            "y": point.y,
                            "z": point.z,
                            "leg": point.leg,
                            "speed": point.speed,
                            "radius": point.radius,
                            "motion": point.motion,
                            "point_type": point.point_type,
                        })
                    })
                    .collect::<Vec<_>>(),
            })
        })
        .collect();
    let actors_live = session.world().actors.live();
    let chara_put_records = session.world().chara_put.len();
    // The world clock the run ended on. `lycoris_engine::world::clock`
    // transcribes every writer; the counters are ticks of 1/60 in-game second
    // and the day frame is what the ambient day channel would be sampled at.
    let world_clock = {
        use lycoris_engine::world::clock::TimeParts;
        let clock = session.world().map.world_clock;
        let parts = TimeParts::split(clock.current());
        serde_json::json!({
            "counters": clock.counters,
            "selected": clock.selected,
            "running": clock.running,
            "enabled": clock.enabled,
            "current_ticks": clock.current(),
            "day_frame": clock.day_frame(),
            "day": parts.day,
            "hour": parts.hour,
            "minute": parts.minute,
            "second": parts.second,
            "frame": parts.frame,
            "note": "Time counters use ticks of 1/60 in-game second. Each running counter advances by the integer part of 60 * frame duration and wraps at 365 days. The initial value is a session input.",
        })
    };

    let map_animation = {
        let clock = session.world().map.animation;
        serde_json::json!({
            "counter": clock.frame,
            "evaluated_frame": clock.evaluated,
            "speed": clock.speed,
            "halt": clock.halt,
            "settled": clock.settled,
            "note": "The map animation counter advances by frame duration * speed each tick and wraps to 0 above 160704000.0. Evaluation uses the value before the advance, so evaluated_frame is one advance behind the counter. Map changes reset the counter and restart it at speed 1.0; time transitions freeze it.",
        })
    };

    let map_object_animation = {
        let state = &session.world().map.object_animation;
        let name = |bytes: &[u8; 16]| {
            let len = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
            String::from_utf8_lossy(&bytes[..len]).into_owned()
        };
        let objects = state.pack.as_ref().map(|pack| pack.objects.len());
        let duration = state.pack.as_ref().map(|pack| pack.duration);
        let entries: Vec<serde_json::Value> = state
            .entries
            .iter()
            .enumerate()
            .filter_map(|(slot, entry)| entry.map(|entry| (slot, entry)))
            .map(|(slot, entry)| {
                serde_json::json!({
                    "slot": slot,
                    "node": entry.node,
                    "name": state
                        .pack
                        .as_ref()
                        .and_then(|pack| pack.objects.get(entry.node))
                        .map(|object| name(&object.name)),
                    "flags": format!("{:#06x}", entry.flags),
                    "loops": entry.loops,
                    "frame": entry.frame,
                    "start": entry.start,
                    "end": entry.end,
                    "speed": entry.speed,

                    "sections": state
                        .pack
                        .as_ref()
                        .and_then(|pack| pack.objects.get(entry.node))
                        .map(|object| object.sections.clone()),
                })
            })
            .collect();
        let frames: Vec<serde_json::Value> = state
            .frames
            .iter()
            .map(|frame| {
                serde_json::json!({
                    "node": frame.node,
                    "name": name(&frame.name),
                    "frame": frame.frame,
                    "written_this_run": frame.written_this_run,
                })
            })
            .collect();
        serde_json::json!({
            "map": state.pack.as_ref().map(|pack| pack.map),
            "objects": objects,
            "duration": duration,
            "entries": entries,
            "frames": frames,
            "note": "The map holds 63 playback records. Each active record advances before applying its frame; completion emits END once and releases the record. The last applied frame remains on the node after release or a halted track.",
        })
    };

    let time_transition = match session.world().map.time_transition {
        None => serde_json::Value::Null,
        Some(transition) => serde_json::json!({
            "mode": transition.mode,
            "target_hour": transition.target_hour,
            "target_minute": transition.target_minute,
            "step": transition.step,
            "sub_state": transition.sub_state,
            "arm": format!("{:#010x}", transition.arm()),
            "started_tick": transition.started_tick,
            "applied_tick": transition.applied_tick,
            "load_hold": transition.load_hold,
            "note": "The time-transition state combines global status, configuration flags, and two step values. Its thirteen states include setting the requested hour and minute, then adding one day. Both time counters remain frozen while a transition is active.",
        }),
    };
    let history = session.history().stats();
    let history_entries = session.history().len();
    let history_bytes = session.history().retained_bytes();
    let checkpoints = session.checkpoints().stats();
    let checkpoint_ticks = session.checkpoints().ticks();
    let checkpoints_retained = session.checkpoints().len();
    let checkpoint_bytes = session.checkpoints().retained_bytes();
    let mut diagnostic_codes: BTreeMap<String, u64> = BTreeMap::new();
    for event in session.diagnostics() {
        *diagnostic_codes.entry(event.code.clone()).or_default() += 1;
    }
    let diagnostics: Vec<serde_json::Value> = session
        .diagnostics()
        .iter()
        .take(400)
        .map(diagnostic_json)
        .collect();
    let state = format!("{:?}", session.state());

    // The floor follow: which actors the landscape actually re-grounded, and
    // over how many groups. `last_height` is `[col+0x64]`; the follow-off
    // sentinel is -1.0e7, so a row with anything else is an actor the cast
    // answered for.
    let ground_json = {
        let regrounded: Vec<serde_json::Value> = session
            .world()
            .actors
            .iter()
            .filter(|actor| actor.floor.landscape_follow)
            .map(|actor| {
                serde_json::json!({
                    "slot": actor.id.index,
                    "character": actor.number,
                    "collision_attribute": actor.floor.attribute,
                    "group": actor.floor.group,

                    "land_normal": actor.floor.land_normal,
                    "land_event": actor.floor.land_event,
                    "land_event_scripts": lycoris_engine::movement::check_land_event(
                        actor.floor.attribute,
                        actor.floor.land_event,
                    )
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>(),
                    "last_height": actor.floor.last_height,
                    "climb_limit": actor.floor.climb_limit,
                    "position": actor.placement.position.as_array(),
                    "cast_hit": actor.floor_hit,
                    "regrounded": actor.floor_regrounded,
                })
            })
            .collect();
        serde_json::json!({
            "displayed_map": session.world().map.displayed,
            "actors_following": regrounded.len(),
            "casts": session.world().subsystems.ground_casts,
            "cast_hits": session.world().subsystems.ground_hits,
            "regroundings": session.world().subsystems.ground_regroundings,
            "height_changes": session.world().subsystems.ground_height_changes,
            "actors_regrounded": regrounded
                .iter()
                .filter(|row| row["regrounded"] == serde_json::json!(true))
                .count(),
            "actors": regrounded,
            "note": "Field updates use the displayed map's slot-5 RLF2. Group states start at authored origins because this headless session does not evaluate the live world matrices needed for scene binding.",
        })
    };

    let models_json = {
        let resolved = session.model_packages();
        let actors: Vec<serde_json::Value> = session
            .world()
            .actors
            .iter()
            .map(|actor| {
                let disk = actor.file.map(|file| file.disk.0);
                let row = resolved.iter().find(|package| {
                    Some(package.disk) == disk && package.selector == actor.modelling_selector
                });
                serde_json::json!({
                    "slot": actor.id.index,
                    "character": actor.number,
                    "variant": actor.packed & 0xff,
                    "disk": disk,
                    "modelling_selector": actor.modelling_selector,
                    "data_attached": actor.data_attached,
                    "render": {
                        "drawn": actor.render.drawn(actor.data_attached),
                        "no_render": actor.render.no_render,
                        "no_render_with_child": actor.render.no_render_with_child,
                        "inhibited": actor.render.inhibited,
                        "display_halt": actor.render.display_halt,
                    },
                    "position": actor.placement.position.as_array(),
                    "yaw": actor.placement.posture.yaw,
                    "camera_alpha": actor.auto_rate.transparency(2),
                    // Script and camera collision share programmable slot 2;
                    // `+0x58C` is the product of the three physical slots.
                    "alpha_58c": actor.auto_rate.transparency_product(),
                    "camera_walk": actor.camera_walk.map(|walk| serde_json::json!({
                        "height": walk.height, "radius": walk.radius,
                        "half_x": walk.half_x, "half_z": walk.half_z,
                        "kind": walk.kind,
                    })),
                    "kind0_entry": row.map(|package| package.entry),
                    "package_address": row.map(|package| package.address.clone()),
                    "animation_sets": actor.animation_sets,
                    "pose_frame": actor.animation.pose.frame(),
                    "pose_blend": actor.animation.pose.blend(),
                    "pose_sample": actor.animation.pose.sample_serial(),
                    "hierarchy_root": actor.hierarchy_root(),
                    "pose_tracks": (0..actor.animation.pose.len()).filter_map(|index| {
                        let pose = &actor.animation.pose;
                        let track = pose.row(index)?;
                        Some(serde_json::json!({
                            "track": index,
                            "name": String::from_utf8_lossy(&pose.raw_name(index)).trim_end_matches('\0'),
                            "position": track.position,
                            "rotation": track.rotation,
                            "scale": track.scale,
                            "visibility": track.visibility,
                            "colour_rate": track.colour_rate,
                            "colour_rate_written": track.colour_rate_written,
                            "rgba": track.rgba,
                            "uv_modifier": track.uv_modifier,
                        }))
                    }).collect::<Vec<_>>(),
                    "billboards": actor.billboards.rotations().map(|node| serde_json::json!({
                        "node": node.node,
                        "name": String::from_utf8_lossy(&node.name).trim_end_matches('\0'),
                        "rotation": node.rotation,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();
        serde_json::json!({
            "actors": actors,
            "resolved": resolved
                .iter()
                .map(|package| serde_json::json!({
                    "disk": package.disk,
                    "selector": package.selector,
                    "kind0_entry": package.entry,
                    "address": package.address,
                }))
                .collect::<Vec<_>>(),
            "note": "A package is identified by character and model selector. Residency compares both values separately, and the selector indexes the kind-0 data entry. If no modeling command supplied a selector, the package resolves its first non-empty entry.",
        })
    };

    let attachments_json = {
        let rows: Vec<serde_json::Value> = session
            .world()
            .actors
            .iter()
            .filter_map(|actor| match actor.attachment {
                Some(lycoris_engine::placement::Attachment::CharacterBone {
                    parent,
                    bone,
                    transform,
                }) => {
                    let end = bone
                        .iter()
                        .position(|byte| *byte == 0)
                        .unwrap_or(bone.len());
                    let owner = session.world().actors.get(parent);
                    Some(serde_json::json!({
                        "slot": actor.id.index,
                        "character": actor.number,
                        "variant": actor.packed & 0xff,
                        "disk": actor.file.map(|file| file.disk.0),
                        "parent_slot": parent.index,
                        "parent_character": owner.map(|owner| owner.number),
                        "parent_variant": owner.map(|owner| owner.packed & 0xff),
                        "node": String::from_utf8_lossy(&bone[..end]),
                        "keep_world": transform.keep_world,
                        "resolved": transform.resolved,
                        "local_position": transform.local.position.as_array(),
                        "local_posture": [
                            transform.local.posture.pitch,
                            transform.local.posture.yaw,
                            transform.local.posture.roll,
                        ],
                        "world_position": transform.world.position.as_array(),
                        "world_posture": [
                            transform.world.posture.pitch,
                            transform.world.posture.yaw,
                            transform.world.posture.roll,
                        ],
                        "published_position": actor.placement.position.as_array(),
                        "parent_position": owner.map(|owner| owner.placement.position.as_array()),
                    }))
                }
                Some(lycoris_engine::placement::Attachment::BackgroundRoot { name, transform }) => {
                    Some(serde_json::json!({
                        "slot": actor.id.index,
                        "character": actor.number,
                        "variant": actor.packed & 0xff,
                        "disk": actor.file.map(|file| file.disk.0),
                        "background_root": true,
                        "name": String::from_utf8_lossy(&name).trim_end_matches(char::from(0)),
                        "local_position": transform.local.position.as_array(),
                        "resolved": transform.resolved,
                        "published_position": actor.placement.position.as_array(),
                    }))
                }
                None => None,
            })
            .collect();
        serde_json::json!({
            "rows": rows,
            "folded_last_run": session.world().subsystems.attached_placements,
            "node_graphs": session.world().attach_graphs.len(),
            "note": "Opcode 0x26 attaches a child to a resolved parent node. Each tick computes child world = attachment-node world * child local. An empty node name attaches to the parent root object.",
        })
    };
    let dynamics_json = {
        let actors: Vec<serde_json::Value> = session
            .world()
            .actors
            .iter()
            .filter(|actor| actor.dynamics.is_some())
            .map(|actor| {
                let rig = actor.dynamics.as_ref();

                let manager_rows: Vec<serde_json::Value> = rig.map_or_else(Vec::new, |rig| {
                    (0..rig.rig.active_managers())
                        .map(|manager| {
                            let node = rig.rig.manager_node(manager);
                            let count = rig.rig.manager_joint_count(manager).unwrap_or(0);
                            let joints: Vec<serde_json::Value> = (0..count.min(ANCHOR_ROWS))
                                .map(|joint| {
                                    let at = rig.rig.joint_node(manager, joint);
                                    serde_json::json!({
                                        "joint": joint,
                                        "node": at,
                                        "name": at.and_then(|at| {
                                            rig.node_names.get(at as usize).map(|name| {
                                                let end = name
                                                    .iter()
                                                    .position(|byte| *byte == 0)
                                                    .unwrap_or(name.len());
                                                String::from_utf8_lossy(&name[..end]).into_owned()
                                            })
                                        }),
                                        "fixed": rig.rig.joint_fixed(manager, joint),
                                        "position": rig.rig.joint_position(manager, joint),
                                        "group": rig.rig.joint_group(manager, joint),
                                    })
                                })
                                .collect();
                            serde_json::json!({
                                "manager": manager,
                                "node": node,
                                "name": node.and_then(|node| {
                                    rig.node_names.get(node as usize).map(|name| {
                                        let end = name
                                            .iter()
                                            .position(|byte| *byte == 0)
                                            .unwrap_or(name.len());
                                        String::from_utf8_lossy(&name[..end]).into_owned()
                                    })
                                }),
                                "joints": count,
                                "reported_joints": joints.len(),
                                "blend": rig.rig.manager_blend(manager),
                                "anchors": joints,
                            })
                        })
                        .collect()
                });
                serde_json::json!({
                    "slot": actor.id.index,
                    "character": actor.number,
                    "managers": rig.map_or(0, |rig| rig.rig.active_managers()),
                    "runtime_root_nodes": rig.map_or(0, |rig| {
                        (0..rig.rig.skeleton().nodes())
                            .filter(|index| rig.rig.skeleton().is_runtime_root(*index))
                            .count()
                    }),
                    "manager_rows": manager_rows,
                    "joints": rig.map_or(0, |rig| rig.rig.joints()),
                    "nodes": rig.map_or(0, |rig| rig.rig.skeleton().nodes()),
                    "bound_tracks": rig.map_or(0, |rig| {
                        rig.track_nodes.iter().filter(|node| node.is_some()).count()
                    }),
                    "overrides": actor.dynamics_overrides,
                    "applied": actor.dynamics_applied,
                    "strong_blend_requests": actor.dynamics_blend_serial,
                    "diagnostics": rig.map_or_else(Vec::new, |rig| {
                        rig.rig
                            .diagnostics()
                            .iter()
                            .map(|diagnostic| format!("{diagnostic:?}"))
                            .collect::<Vec<_>>()
                    }),
                })
            })
            .collect();
        let stats = session.world().subsystems;
        serde_json::json!({
            "rigs_live": stats.dynamics_rigs,
            "rigs_unresolved": stats.dynamics_rigs_unresolved,
            "ticks": stats.dynamics_ticks,
            "joints_integrated": stats.dynamics_joints,
            "pose_writes": stats.dynamics_pose_writes,
            "pose_misses": stats.dynamics_pose_misses,
            "actors": actors,
            "anchor_row_limit": ANCHOR_ROWS,
            "runtime_root_rule": lycoris_engine::dynamics::runtime_root_rule_enabled(),
            "note": "Connected dynamics run in the Dynamics engine stage. A solved joint reaches the published pose through its track node name; overrides without matching tracks are counted.",
        })
    };
    let particles_json = {
        let world = session.world();
        let emitters: Vec<serde_json::Value> = world
            .particle_owners
            .iter()
            .map(|owner| {
                let emitter = world.particles.emitters.get(owner.emitter);
                let engine =
                    emitter.and_then(|emitter| world.particles.engines.get(emitter.engine));
                let name = String::from_utf8_lossy(
                    owner
                        .node_name
                        .split(|byte| *byte == 0)
                        .next()
                        .unwrap_or_default(),
                )
                .into_owned();
                serde_json::json!({
                    "actor_slot": owner.actor.index,
                    "emitter": owner.emitter,
                    "node": name,
                    "id": owner.id,
                    "rate": emitter.map(|emitter| emitter.parameters.rate),
                    "rate_percent": emitter.map(|emitter| emitter.parameters.rate_percent),
                    "pool": engine.map(|engine| engine.pool.capacity()),
                    "live": engine.map(|engine| engine.pool.live()),
                    "layer": engine.map(|engine| engine.layer),
                    "sprites": engine.map(|engine| engine.sequence.len()),
                    "age": emitter.map(|emitter| emitter.age),
                    "alive": emitter.map(|emitter| emitter.alive),
                })
            })
            .collect();
        let stats = world.subsystems;
        serde_json::json!({
            "requests_seen": stats.particle_requests,
            "emitters_created": stats.particle_emitters,
            "requests_unrouted": stats.particle_requests_unrouted,
            "engines": world.particles.engines.len(),
            "elements_live": world.particles.live_elements(),
            "births": stats.particle_births,
            "deaths": stats.particle_deaths,
            "dropped": stats.particle_drops,
            "fast_draws": stats.particle_fast_draws,
            "knuth_draws": stats.particle_knuth_draws,

            "shared_fast_seed_final": world.particles.random().parts().0.seed(),
            // Emitter rate writes the animation made: one per emitter per Run
            // whose bound track carried a property id 91/92 or 93/94 channel.
            "rate_writes": stats.particle_rate_writes,
            "seeds": {
                "fast": particle_fast_seed,
                "shared_knuth": seed,
                "provenance": "explicit session inputs: nothing on the particle path \
                               seeds gdwFastRandomSeed, and the Knuth table's position depends \
                               on two boot spin-waits, so neither is recoverable from the disc",
            },
            "emitter_rows": emitters,

            "actor_trees": world
                .actor_particle_owners
                .iter()
                .map(|owner| {
                    let tree = owner.pack.as_ref();
                    let engines: Vec<serde_json::Value> = owner
                        .emitters
                        .iter()
                        .enumerate()
                        .filter_map(|(entry, emitter)| {
                            let node = tree?.tree.get(entry)?;
                            let index = world.particles.emitters.get(*emitter)?.engine;
                            let engine = world.particles.engines.get(index);
                            let name = owner.names.get(node.node_index).map(|name| {
                                String::from_utf8_lossy(
                                    name.split(|byte| *byte == 0).next().unwrap_or_default(),
                                )
                                .into_owned()
                            });
                            Some(serde_json::json!({
                                "record": entry,
                                "fss_node": node.node_index,
                                "node": name,
                                "emitter": emitter,
                                "engine": index,
                                "together": node.parameters.together,
                                "follows_node": node.parameters.follow_node,
                                "layer": node.parameters.layer,
                                "renderer": node.parameters.renderer,

                                "authored_rate": node.parameters.rate,
                                "rate": world.particles.emit_rate(*emitter),
                                "driven_rate": owner
                                    .drives
                                    .get(entry)
                                    .and_then(|drive| drive.rate),
                                "driven_percent": owner
                                    .drives
                                    .get(entry)
                                    .and_then(|drive| drive.percent),
                                "live": engine.map(|engine| engine.pool.live()),
                                "pool": engine.map(|engine| engine.pool.capacity()),
                                "material": tree
                                    .and_then(|pack| pack.materials.get(entry))
                                    .map(Option::is_some),
                            }))
                        })
                        .collect();
                    serde_json::json!({
                        "actor_slot": owner.actor.index,
                        "actor_generation": owner.actor.generation,
                        "disk": owner.disk.0,
                        "selector": owner.selector,
                        "source": tree.map(|pack| pack.source_address.clone()),
                        "digest": tree.map(|pack| pack.content_digest.clone()),
                        "nodes": tree.map_or(0, |pack| pack.tree.len()),
                        "live": engines
                            .iter()
                            .filter_map(|row| row.get("live").and_then(serde_json::Value::as_u64))
                            .sum::<u64>(),
                        "driven_engines": owner
                            .drives
                            .iter()
                            .filter(|drive| drive.is_driven())
                            .count(),
                        "engine_rows": engines,
                    })
                })
                .collect::<Vec<_>>(),

            "map_tree": world.map_particle_owner.as_ref().map(|owner| {
                let rows: Vec<serde_json::Value> = owner
                    .emitters
                    .iter()
                    .enumerate()
                    .map(|(entry, emitter)| {
                        let node = owner.pack.tree.get(entry);
                        let live = world.particles.emitters.get(*emitter);
                        let engine =
                            live.and_then(|emitter| world.particles.engines.get(emitter.engine));
                        let name = owner.pack.names.get(entry).map(|name| {
                            String::from_utf8_lossy(
                                name.split(|byte| *byte == 0).next().unwrap_or_default(),
                            )
                            .into_owned()
                        });
                        serde_json::json!({
                            "record": entry,
                            "node": node.map(|node| node.node_index),
                            "name": name,
                            "emitter": emitter,
                            "together": node.map(|node| node.parameters.together),
                            "renderer": node.map(|node| node.parameters.renderer),
                            "layer": node.map(|node| node.parameters.layer),
                            "authored_rate": node.map(|node| node.parameters.rate),

                            "rate": world.particles.emit_rate(*emitter),
                            "rate_percent": live.map(|live| live.parameters.rate_percent),
                            "hidden": owner.hidden.get(entry).copied(),
                            "engine": live.map(|live| live.engine),
                            "live": engine.map(|engine| engine.pool.live()),
                            "pool": engine.map(|engine| engine.pool.capacity()),
                            "sprites": engine.map(|engine| engine.sequence.len()),
                            "material": owner.pack.materials.get(entry).map(Option::is_some),
                        })
                    })
                    .collect();
                serde_json::json!({
                    "map": owner.pack.map,
                    "source": owner.pack.source_address.clone(),
                    "digest": owner.pack.content_digest.clone(),
                    "nodes": owner.pack.tree.len(),
                    "diagnostics": owner.pack.diagnostics.clone(),
                    "engine_rows": rows,
                })
            }),
            "actor_trees_note": "Character and map model trees create particles for node type 0x0A when the model attaches. Opcode 0x38 locates existing particles and requests emission.",
            "note": "Task level 6 emits particles before task level 7 integrates them, so all emitters run before any particle engine advances.",
        })
    };

    // Seek verification: restore the nearest retained checkpoint, replay
    // silently, and compare the destination digest with the one uninterrupted
    // execution produced at that tick.
    let seek_json = match seek {
        Some(target) => {
            let expected = digests
                .iter()
                .find(|(tick, _)| *tick == target)
                .map(|(_, digest)| digest.clone());
            match session.seek(lycoris_core::Tick(target), |_| false) {
                Ok(report) => serde_json::json!({
                    "target": target,
                    "restored_from": report.from.0,
                    "replayed_runs": report.replayed,
                    "landed_on": report.target.0,
                    "expected_digest": expected,
                    "replayed_digest": report.digest,
                    "matches": expected.as_deref() == Some(report.digest.as_str()),
                }),
                Err(error) => serde_json::json!({
                    "target": target,
                    "error": error.to_string(),
                }),
            }
        }
        None => serde_json::Value::Null,
    };

    // The trigger-map row this run took, if any. It is the option's whole
    // per-event input, so a report that used it prints it: the rule is
    // `lycoris_engine::trigger_entry`'s and general, the row is data.
    let own_map_path = lycoris_engine::trigger_entry::own_map_path(
        &session.prepared().payload,
        lycoris_engine::trigger_entry::DECODE_LIMIT,
        lycoris_engine::trigger_entry::MARKER_LIMIT,
    );
    let own_map_json = match &own_map_path {
        lycoris_engine::trigger_entry::OwnMapPath::None => serde_json::json!({
            "verdict": "none",
            "note": "no displayed-map source: neither a slot-0 load nor promotion of an owned slot-1 load",
        }),
        lycoris_engine::trigger_entry::OwnMapPath::DebugOnly { commands } => serde_json::json!({
            "verdict": "debug_only",
            "commands": commands.len(),
            "first_offset": commands.first().map(|command| command.offset),
            "first_command": commands.first().map(|command| command.name()),
            "first_map": commands.first().and_then(|command| command.map),
            "note": "Every map-display command is inside a flag-8000 debug block, so ordinary source execution does not enter these commands.",
        }),
        lycoris_engine::trigger_entry::OwnMapPath::ConsolePath {
            first,
            outside,
            total,
        } => serde_json::json!({
            "verdict": "console_path",
            "outside_debug_blocks": outside,
            "commands": total,
            "first_offset": first.offset,
            "first_command": first.name(),
            "first_map": first.map,
            "note": "the body contains a map source outside debug blocks; this does not \
                     replace the field map present before the event starts",
        }),
    };
    let entered_map = session
        .checkpoints()
        .initial()
        .and_then(|checkpoint| checkpoint.world.displayed_map);
    let trigger_entry = match lycoris_session_assets::trigger_maps::table()
        .get(file & 0x7fff, script)
    {
        Some(row) => serde_json::json!({
            "policy": preload_trigger_map,
            "map": row.map,
            "own_map_chain": row.own_map,
            "own_map_payload": own_map_json,
            "entered": entered_map,
            "selected_origin": entered_map.and_then(|map| row.origin(map)).map(|origin| serde_json::json!({
                "map": origin.map,
                "kinds": origin.kinds.iter().map(|kind| kind.as_str()).collect::<Vec<_>>(),
                "triggers": origin.triggers,
                "selected_trigger": origin.selected_trigger,
                "alternative_count": origin.alternative_count,
                "stand": origin.stand,
                "stand_source": origin.stand_source.as_str(),
                "clock_ticks": origin.clock_ticks,
                "clock_window": origin.clock_window,
                "flags_set": origin.flags_set,
                "flags_clear": origin.flags_clear,
                "context_ambiguous": origin.context_ambiguous,
            })),
            "starting_map_override": starting_map,
            "entry_source": row.entry_source.as_str(),
            "candidates": row.candidates,
            "kinds": row.kinds.iter().map(|kind| kind.as_str()).collect::<Vec<_>>(),
            "triggers": row.triggers,
            "stand": row.stand,
            "stand_source": row.stand_source.as_str(),
            "clock_ticks": row.clock_ticks,
            "clock_window": row.clock_window,
            "flags_set": row.flags_set,
            "flags_clear": row.flags_clear,
            "verdict": row.verdict,
            "stand_pending_at_end": session.world().entry_stand.is_some(),
            "source": "crates/lycoris-session-assets/data/trigger_maps.tsv",
        }),
        None => serde_json::json!({
            "policy": preload_trigger_map,
            "row": serde_json::Value::Null,
            "own_map_payload": own_map_json,
            "note": "no starting-map entry is retained for this event; see the entry corpus \
                     coverage ledger for its source classification",
        }),
    };

    let value = serde_json::json!({
        "tool": "session-run",
        "game_path": game_path.display().to_string(),
        "build": format!("{build:?}"),
        "event": file,
        "script": script,
        "mode": mode,
        "rng_seed": seed,
        "rng_seed_provenance":
            "Explicit session input; the source runtime seeds its random generator from timer 0 during boot.",
        "schedule_percent": schedule_percent,
        "identity": {
            "source_revision": format!("{revision:?}"),
            "semantic_version": env!("CARGO_PKG_VERSION"),
            "layout_version": LAYOUT_VERSION,
        },
        "rate": {"numerator": 60, "denominator": 1,
                 "note": "engine Runs per second; display refresh never advances a Run"},
        "run_order": RUN_ORDER.iter().map(|phase| format!("{phase:?}")).collect::<Vec<_>>(),
        "policy": policy_json,
        "debug_block": debug_block_json(
            &debug_block_applied,
            session.world(),
            serde_json::json!({
                "requested": window_inputs.iter().map(|(tick, input)| serde_json::json!({
                    "tick": tick, "key": input.name()})).collect::<Vec<_>>(),
                "delivered": scripted_rows,
                "queue": "PlaybackSession::push_window_input, the TransportCommand::Window path",
            }),
        ),
        "profile": profile_json,
        "dependencies": dependencies,
        "discovery": discovery_json,
        "ticks_requested": ticks,
        "ticks_run": ran,
        "finished_at": finished_at,
        "state": state,
        "counters_measured": "at the end of the uninterrupted run, before any --seek replay",
        "world": {
            "requests_seen": stats.requests_seen,
            "requests_executed": stats.requests_executed,
            "requests_diagnosed": stats.requests_diagnosed,
            "actors_created": stats.actors_created,
            "actors_removed": stats.actors_removed,
            "actors_live": actors_live,
            "animation_switches": stats.animation_switches,
            "nested_starts_resolved": stats.nested_starts_resolved,
            "nested_starts_unresolved": stats.nested_starts_unresolved,
            "triggers_answered": stats.triggers_answered,
            "chara_put_records": chara_put_records,
            "world_clock": world_clock,
            "map_animation": map_animation,
            "map_object_animation": map_object_animation,
            "time_transition": time_transition,
            "background_visibility": background_visibility,
        },
        "memory": {
            "history_entries": history_entries,
            "history_retained_bytes": history_bytes,
            "history_peak_entries": history.peak_entries,
            "history_peak_bytes": history.peak_bytes,
            "history_limit_ticks": session.history().limits().ticks,
            "history_limit_bytes": session.history().limits().bytes,
            "history_appended": history.appended,
            "history_evicted": history.evicted,
            "history_refused_leased": history.refused_leased,
            "publication_refusals": refusals,
            "checkpoints_retained": checkpoints_retained,
            "checkpoint_ticks": checkpoint_ticks,
            "checkpoint_retained_bytes": checkpoint_bytes,
            "checkpoint_peak_bytes": checkpoints.peak_bytes,
            "checkpoint_limit_bytes": session.checkpoints().limits().bytes,
            "checkpoint_interval": session.checkpoints().limits().interval,
            "checkpoints_evicted": checkpoints.evicted,
        },
        "seek": seek_json,
        "loading": loading_json(session.world()),
        "ticks": rows,
        "tick_rows_capped_at": MAX_ROWS,
        "tick_rows_from": rows_from,
        "session_events": events,

        "event_chain": chain_rows,
        "diagnostic_codes": diagnostic_codes,
        "diagnostics": diagnostics,
        "prepare_diagnostics": prepared_diagnostics.iter().map(diagnostic_json)
            .collect::<Vec<_>>(),
    });

    let mut auto_rate_json = serde_json::json!({
        "actors": session
            .world()
            .actors
            .iter()
            .map(|actor| serde_json::json!({
                "character": actor.number,
                "palette_morphs": actor
                    .auto_rate
                    .palette_morphs()
                    .iter()
                    .map(|channel| serde_json::json!({
                        "index": channel.index,
                        "value": channel.value,
                        "running": channel.ramp.is_some(),
                    }))
                    .collect::<Vec<_>>(),

                "colour_rates": actor
                    .auto_rate
                    .colour_rates()
                    .iter()
                    .map(|channel| serde_json::json!({
                        "index": channel.index,
                        "value": channel.value,
                        "running": channel.ramp.is_some(),

                        "alpha": channel.alpha,
                        "alpha_running": channel.alpha_ramp.is_some(),
                    }))
                    .collect::<Vec<_>>(),
                "colour_rate_580": actor.auto_rate.colour_rate_product(),

                "transparency_58c": actor.auto_rate.transparency_product(),
            }))
            .collect::<Vec<_>>(),
        "note": "Opcode 0x32 animates the palette blend parameter consumed by lycoris_formats::palette_morph::apply_with_parameter. No picture consumes the animation yet: package palettes are decoded once at their authored parameter, so animation needs a palette rebuild each tick.",
    });

    auto_rate_json["background"] = serde_json::json!({
        "colour_rates": session
            .world()
            .map
            .auto_rate
            .colour_rates()
            .iter()
            .map(|channel| serde_json::json!({
                "index": channel.index,
                "value": channel.value,
                "running": channel.ramp.is_some(),
            }))
            .collect::<Vec<_>>(),
        "colour_rate_580": session.world().map.auto_rate.colour_rate_product(),
        "note": "The background maintains its own colour-rate animation channels, updated each tick and started by opcode 0x4D. The output is the map package's ScenePackage::colour_rate.",
    });
    // Inserted rather than written into the literal above: `serde_json::json!`
    // expands one macro level per key and the object is already at the
    // expander's recursion limit, so a new finding goes in here.
    let mut value = value;
    annotate_execution_count(&mut value);
    // The trigger-map row this run took, for the same reason.
    value["trigger_entry"] = trigger_entry;
    // The whole config event flag array, inserted here for the same reason.
    value["config_event_flags"] = config_event_flags_json(&session.interpreter().flags);
    value["memory"]["particle_cache"] = session.particle_cache_stats().map(|stats| {
        serde_json::json!({
            "maps": stats.maps,
            "active_bytes": stats.active_bytes,
            "evictable_bytes": stats.evictable_bytes,
            "scope": "map particle source cache only; active shared packs cannot be evicted; world/history/checkpoint charges may overlap, so these are not additive RSS",
        })
    }).unwrap_or(serde_json::Value::Null);
    value["memory"]["parsed_clip_cache"] = session.parsed_clip_cache_stats().map(|stats| {
        serde_json::json!({
            "retained_bytes": stats.retained_bytes,
            "clips": stats.clips,
            "fallbacks": stats.fallbacks,
            "allocation_refusals": stats.allocation_refusals,
            "budget_bytes": stats.budget_bytes,
            "scope": "additional owned parsed animation storage; excludes raw clip bytes and other provider caches",
        })
    }).unwrap_or(serde_json::Value::Null);
    if let Some(map) = value.as_object_mut() {
        map.insert("animation".to_owned(), animation_json);
        map.insert(
            "animation_stage_order".to_owned(),
            serde_json::json!(
                ANIMATION_STAGES
                    .iter()
                    .map(|stage| format!("{stage:?}"))
                    .collect::<Vec<_>>()
            ),
        );
        map.insert("families".to_owned(), serde_json::json!(family_json));
        map.insert("triggers".to_owned(), serde_json::json!(triggers_json));
        map.insert("camera".to_owned(), camera_json);
        map.insert("message".to_owned(), message_json);
        map.insert("face".to_owned(), face_json);
        map.insert("auto_rate".to_owned(), auto_rate_json);
        map.insert("audio".to_owned(), audio_json);
        map.insert("head_look".to_owned(), serde_json::json!(head_look_json));
        map.insert("eye_control".to_owned(), serde_json::json!(eye_json));
        map.insert("movement".to_owned(), serde_json::json!(movement_json));
        map.insert("ground".to_owned(), ground_json);
        map.insert("models".to_owned(), models_json);
        map.insert("attachments".to_owned(), attachments_json);
        map.insert("dynamics".to_owned(), dynamics_json);
        map.insert("particles".to_owned(), particles_json);

        map.insert(
            "animation_stage_order_note".to_owned(),
            serde_json::json!(
                "Animation updates publish character transforms before movement reads them. Remaining movement managers run in movement::SUBMANAGER_ORDER, ordered by masked priority."
            ),
        );
    }
    let text = serde_json::to_string_pretty(&value)?;
    match report {
        Some(path) => {
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(path, text)?;
        }
        None => println!("{text}"),
    }
    Ok(())
}

pub fn particle_source(
    game_path: &Path,
    map: Option<u32>,
    actor: Option<(u32, Option<u8>)>,
    report: Option<&PathBuf>,
    image_out: Option<&PathBuf>,
    simulate_ticks: Option<u32>,
) -> Result<(), Box<dyn std::error::Error>> {
    let (mut assets, _, _) = SourceAssets::open(game_path)?;

    let pack = match (map, actor) {
        (_, Some((disk, selector))) => assets
            .actor_particle_pack(lycoris_core::DiskIndex(disk), selector)?
            .ok_or_else(|| {
                format!("disk {disk} selector {selector:?} declares no particle tree")
            })?,
        (Some(map), None) => assets
            .map_particle_pack(map)?
            .ok_or_else(|| format!("map {map} declares no slot-3 particle package"))?,
        (None, None) => return Err("particle-source needs --map or --actor-disk".into()),
    };
    let mut nodes = Vec::new();
    for (index, entry) in pack.tree.iter().enumerate() {
        let parameters = &entry.parameters;
        let material = pack.materials.get(index).and_then(Option::as_ref);
        if let (Some(dir), Some(material)) = (image_out, material) {
            std::fs::create_dir_all(dir)?;
            let image = lycoris_formats::fis::parse(&pack.package, material.fis_offset, 1 << 26)?;
            let decoded = match image.psm {
                0 => image.direct_rgba(&pack.package, 1 << 22)?,
                0x13 => image.indexed_rgba(&pack.package, 0, 1 << 22, 1 << 22)?,
                0x14 => image.indexed_rgba(
                    &pack.package,
                    usize::from(material.csa),
                    1 << 22,
                    1 << 22,
                )?,
                psm => {
                    return Err(format!("particle image PSM {psm:#x} has no decoder here").into());
                }
            };
            let mut bytes = Vec::with_capacity(decoded.pixels.len() * 4);
            for pixel in &decoded.pixels {
                bytes.extend_from_slice(pixel);
            }
            std::fs::write(
                dir.join(format!(
                    "node{}-{}x{}.rgba",
                    entry.node_index, decoded.dimensions[0], decoded.dimensions[1]
                )),
                &bytes,
            )?;
        }
        let material_json = material.map(|material| {
            let sequences: Vec<_> = material
                .sequences
                .iter()
                .map(|sequence| {
                    sequence
                        .iter()
                        .map(|record| {
                            serde_json::json!({
                                "p0": record.p0,
                                "p1": record.p1,
                                "st0": record.st0,
                                "st1": record.st1,
                                "rgba": record.rgba,
                                "corners": record.corners(),
                                "uvs": record.uvs(),
                                "duration_ticks": record.duration_ticks(),
                            })
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
            serde_json::json!({
                "fis_offset": material.fis_offset,
                "csa": material.csa,
                "tex0": material.tex0.map(|word| format!("{word:#018x}")),
                "alpha": material.alpha.iter().map(|word| format!("{word:#x}")).collect::<Vec<_>>(),
                "sequences": sequences,
            })
        });
        let mut fields = serde_json::Map::new();
        fields.insert(
            "partner_node".to_owned(),
            serde_json::json!(parameters.partner_node),
        );

        for (key, block) in [
            ("inherit", parameters.inherit),
            ("repeat_inherit", parameters.repeat_inherit),
        ] {
            fields.insert(
                key.to_owned(),
                serde_json::json!({
                    "node": block.node,
                    "count": block.count,
                    "flags": block.flags,
                }),
            );
        }
        fields.insert(
            "repeat_cycle".to_owned(),
            serde_json::json!(parameters.repeat_cycle),
        );
        fields.insert(
            "repeat_speed_rate".to_owned(),
            serde_json::json!(parameters.repeat_speed_rate),
        );
        fields.insert("node".to_owned(), serde_json::json!(parameters.node));
        fields.insert(
            "pool_size".to_owned(),
            serde_json::json!(parameters.pool_size),
        );
        fields.insert(
            "connection".to_owned(),
            serde_json::json!(parameters.connection),
        );
        fields.insert(
            "renderer".to_owned(),
            serde_json::json!(parameters.renderer),
        );

        fields.insert(
            "microprogram".to_owned(),
            serde_json::json!(
                lycoris_engine::particles::parameters::Renderer::from_byte(parameters.renderer)
                    .map(|renderer| renderer.microprogram())
            ),
        );
        fields.insert("width".to_owned(), serde_json::json!(parameters.width));
        fields.insert(
            "extend_line".to_owned(),
            serde_json::json!(parameters.extend_line),
        );
        fields.insert(
            "tail_alpha_step".to_owned(),
            serde_json::json!(parameters.tail_alpha_step),
        );
        fields.insert("kind".to_owned(), serde_json::json!(parameters.kind));
        fields.insert(
            "together".to_owned(),
            serde_json::json!(parameters.together),
        );
        fields.insert(
            "texture_id".to_owned(),
            serde_json::json!(parameters.texture_id),
        );
        fields.insert("life".to_owned(), serde_json::json!(parameters.life.name()));
        fields.insert(
            "life_param".to_owned(),
            serde_json::json!(parameters.life_param),
        );
        fields.insert(
            "follow_node".to_owned(),
            serde_json::json!(parameters.follow_node),
        );
        fields.insert("layer".to_owned(), serde_json::json!(parameters.layer));
        fields.insert(
            "volume".to_owned(),
            serde_json::json!(parameters.volume.name()),
        );
        fields.insert(
            "angle_radius_enabled".to_owned(),
            serde_json::json!(parameters.angle_radius_enabled),
        );
        fields.insert("rate".to_owned(), serde_json::json!(parameters.rate));
        fields.insert(
            "rate_percent".to_owned(),
            serde_json::json!(parameters.rate_percent),
        );
        fields.insert("extent".to_owned(), serde_json::json!(parameters.extent));
        fields.insert("falloff".to_owned(), serde_json::json!(parameters.falloff));
        fields.insert(
            "launch".to_owned(),
            serde_json::json!(parameters.launch.name()),
        );
        fields.insert(
            "launch_base".to_owned(),
            serde_json::json!(parameters.launch_base),
        );
        fields.insert(
            "launch_range".to_owned(),
            serde_json::json!(parameters.launch_range),
        );
        fields.insert(
            "launch_scalars".to_owned(),
            serde_json::json!(parameters.launch_scalars),
        );
        fields.insert(
            "acceleration".to_owned(),
            serde_json::json!(parameters.acceleration.name()),
        );
        fields.insert(
            "accel_base".to_owned(),
            serde_json::json!(parameters.accel_base),
        );
        fields.insert(
            "accel_range".to_owned(),
            serde_json::json!(parameters.accel_range),
        );
        fields.insert(
            "accel_increase".to_owned(),
            serde_json::json!(parameters.accel_increase),
        );
        fields.insert(
            "colour_mode".to_owned(),
            serde_json::json!(format!("{:?}", parameters.colour_mode)),
        );
        fields.insert("colour".to_owned(), serde_json::json!(parameters.colour));
        fields.insert(
            "colour_range".to_owned(),
            serde_json::json!(parameters.colour_range),
        );
        fields.insert(
            "colour_speed_mode".to_owned(),
            serde_json::json!(format!("{:?}", parameters.colour_speed_mode)),
        );
        fields.insert(
            "colour_speed".to_owned(),
            serde_json::json!(parameters.colour_speed),
        );
        fields.insert(
            "colour_speed_range".to_owned(),
            serde_json::json!(parameters.colour_speed_range),
        );
        fields.insert(
            "colour_accel".to_owned(),
            serde_json::json!(parameters.colour_accel),
        );
        fields.insert(
            "rotation_mode".to_owned(),
            serde_json::json!(format!("{:?}", parameters.rotation_mode)),
        );
        fields.insert(
            "rotation".to_owned(),
            serde_json::json!(parameters.rotation),
        );
        fields.insert(
            "rotation_speed_mode".to_owned(),
            serde_json::json!(format!("{:?}", parameters.rotation_speed_mode)),
        );
        fields.insert(
            "rotation_speed".to_owned(),
            serde_json::json!(parameters.rotation_speed),
        );
        fields.insert(
            "scale_mode".to_owned(),
            serde_json::json!(format!("{:?}", parameters.scale_mode)),
        );
        fields.insert("scale".to_owned(), serde_json::json!(parameters.scale));
        fields.insert(
            "scale_speed_mode".to_owned(),
            serde_json::json!(format!("{:?}", parameters.scale_speed_mode)),
        );
        fields.insert(
            "scale_speed".to_owned(),
            serde_json::json!(parameters.scale_speed),
        );
        fields.insert(
            "emitter_life_enabled".to_owned(),
            serde_json::json!(parameters.emitter_life_enabled),
        );
        fields.insert(
            "emitter_life".to_owned(),
            serde_json::json!(parameters.emitter_life),
        );
        fields.insert("record".to_owned(), serde_json::json!(parameters.record));
        nodes.push(serde_json::json!({
            "node_index": entry.node_index,
            "loop_mode": entry.loop_mode.name(),
            "sequence_len": entry.sequence.len(),
            "emitter_matrix": entry.emitter_matrix,
            "engine_matrix": entry.engine_matrix,
            "parameters": serde_json::Value::Object(fields),
            "material": material_json,
        }));
    }
    let mut simulation = serde_json::Value::Null;
    if let Some(ticks) = simulate_ticks {
        let mut world = lycoris_engine::particles::ParticleWorld::new(0, 0);
        let created = world.add_tree(&pack.tree)?;
        for _ in 0..ticks {
            world.tick(lycoris_engine::particles::step::FRAME_DT);
        }
        let mut sprites = Vec::new();
        world.sprite_elements(4096, &mut sprites);
        let engines: Vec<_> = world
            .engines
            .iter()
            .enumerate()
            .map(|(index, engine)| {
                let rows: Vec<_> = sprites
                    .iter()
                    .filter(|element| element.engine == index)
                    .map(|element| {
                        serde_json::json!({
                            "slot": element.slot,
                            "position": element.position,
                            "quad": element.quad,
                            "element_colour": element.element_colour,
                            "colour": element.colour,
                            "record": element.record,
                        })
                    })
                    .collect();
                serde_json::json!({
                    "engine": index,
                    "capacity": engine.pool.capacity(),
                    "live": engine.pool.live(),
                    "emitters": engine.emitters.clone(),
                    "elements": rows,
                })
            })
            .collect();
        simulation = serde_json::json!({
            "ticks": ticks,
            "emitters": created,
            "live": world.live_elements(),
            "engines": engines,
        });
    }
    let value = serde_json::json!({
        "simulation": simulation,
        "map": pack.map,
        "source_address": pack.source_address,
        "content_digest": pack.content_digest,
        "package_bytes": pack.package.len(),
        "diagnostics": pack.diagnostics,
        "nodes": nodes,
    });
    let text = serde_json::to_string_pretty(&value)?;
    match report {
        Some(path) => {
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(path, text)?;
        }
        None => println!("{text}"),
    }
    Ok(())
}

fn config_event_flags_json(flags: &lycoris_engine::flags::EventFlags) -> serde_json::Value {
    let words = flags.words();
    let set: Vec<u32> = (0..lycoris_engine::flags::FLAG_LIMIT)
        .filter(|index| flags.get(*index))
        .collect();
    serde_json::json!({
        "bound": lycoris_engine::flags::FLAG_LIMIT,
        "words": words.iter().map(|word| format!("{word:#010x}")).collect::<Vec<_>>(),
        "set_count": set.len(),
        "set": set,
    })
}

fn inventory_characters(seed: &lycoris_engine::game_state::ReadySessionSeed) -> Vec<u32> {
    let mut out = vec![u32::from(seed.state.config.current_character())];
    for member in seed.state.config.party() {
        let member = u32::from(member);
        if member != 0 && !out.contains(&member) {
            out.push(member);
        }
    }
    out
}

fn debug_block_json(
    applied: &serde_json::Value,
    world: &lycoris_engine::world::World,
    scripted: serde_json::Value,
) -> serde_json::Value {
    let text = &world.debug_text;
    let pad = &world.pad;
    serde_json::json!({
        "flag": applied,
        "text": {
            "text_id": lycoris_engine::debug_text::TEXT_ID,
            "layouts": text.stats.layouts,
            "literals": text.stats.literals,
            "numbers": text.stats.numbers,
            "clears": text.stats.clears,
            "no_arm": text.stats.no_arm,
            "lines_dropped": text.dropped,
            "origin": [text.origin.0, text.origin.1],
            "colour": format!("{:#010x}", text.colour),
            "priority": text.priority,
            "lines": text.lines().iter().map(|line| serde_json::json!({
                "tick": line.tick,
                "x": line.x,
                "y": line.y,
                "colour": format!("{:#010x}", line.colour),
                "submode": line.submode,
                "ascii": line.ascii,
                "codes": line.codes.iter().map(|code| format!("{code:#06x}"))
                    .collect::<Vec<_>>(),
                "bytes": line.bytes.iter().map(|byte| format!("{byte:02x}"))
                    .collect::<Vec<_>>().join(""),
                "number": line.number.map(|(id, value, digits)| serde_json::json!({
                    "value_id": id, "value": value, "digits": digits})),
            })).collect::<Vec<_>>(),
        },

        "inventory": {
            "result_event_value": lycoris_engine::inventory::COMMAND_19_RESULT_VALUE,
            "operations_applied": world.stats().inventory_operations,
            "characters": world.session_seed.as_ref().map(|seed| {
                let mut rows = Vec::new();
                for character in inventory_characters(seed) {
                    rows.push(crate::profile_commands::character_json(seed, character));
                }
                rows
            }),
        },
        "pad": {
            "held_address": format!("{:#010x}", lycoris_engine::world::pad::HELD_ADDRESS),
            "edge_address": format!("{:#010x}", lycoris_engine::world::pad::EDGE_ADDRESS),
            "tests_answered": pad.answered,
            "session_inputs": pad.inputs,
            "policy_presses": pad.policy_presses,
            "policy_rows_walked": pad.policy_rows_walked,
            "policy_committed": pad.policy_committed,

            "decisions_last_run": format!("{:#06x}", pad.last_decisions),
            "confirm_presses": format!("{:#06x}", pad.decide_bits()),
            "cancel_presses": format!("{:#06x}", pad.cancel_bits()),
            "note": "the pad word is a stated session input, never a console reading",
        },
        "scripted_input": scripted,

        "live_session_state": world.session_seed.as_ref().map(|seed| serde_json::json!({
            "gate_flag": lycoris_engine::debug_block::DEBUG_BLOCK_FLAG,
            "gate_flag_now": seed.state.flags.get(lycoris_engine::debug_block::DEBUG_BLOCK_FLAG),
            "flags_set_now": (0..=lycoris_engine::debug_block::LAST_EVENT_FLAG)
                .filter(|index| seed.state.flags.get(*index))
                .count(),
            "joined_by": "World::sync_session_seed, every Run's Publication phase",
        })),
    })
}

/// `--window-input TICK:KEY`, repeatable: one session button delivered at an
/// executed tick through the very queue `TransportCommand::Window` fills
/// (`PlaybackSession::push_window_input`). It exists so the chooser a debug
/// block draws can be **exercised** headlessly instead of reasoned about; it
/// writes nothing a keyboard could not write.
pub fn parse_window_inputs(
    specs: &[String],
) -> Result<Vec<(u64, lycoris_engine::message::WindowInput)>, String> {
    use lycoris_engine::message::WindowInput;
    let mut out = Vec::new();
    for spec in specs {
        for part in spec.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let (tick, key) = part
                .split_once(':')
                .ok_or_else(|| format!("expected TICK:KEY, got {part:?}"))?;
            let tick: u64 = tick
                .trim()
                .parse()
                .map_err(|_| format!("{tick:?} is not a tick"))?;
            if tick == 0 {
                return Err("tick 0 is before the first Run; ticks start at 1".to_owned());
            }
            let input = match key.trim().to_ascii_lowercase().as_str() {
                "up" | "arrowup" => WindowInput::Up,
                "down" | "arrowdown" => WindowInput::Down,
                "confirm" | "enter" | "return" => WindowInput::Confirm,
                "cancel" | "escape" | "esc" => WindowInput::Cancel,
                other => {
                    return Err(format!(
                        "{other:?} is not a session button; use up, down, confirm or cancel"
                    ));
                }
            };
            out.push((tick, input));
        }
    }
    out.sort_by_key(|(tick, _)| *tick);
    Ok(out)
}

/// Mark the aggregate request counter's limit explicitly. Individual World
/// subsystems can report applied/refused details, but this total has no
/// mutually exclusive native-effect outcome ledger.
fn annotate_execution_count(value: &mut serde_json::Value) {
    value["execution_counts_are_native_completion"] = serde_json::json!(false);
    value["execution_count_note"] = serde_json::json!(
        "requests_executed acknowledges a routed request; inspect each form, state mutation, consumer, and completion before claiming native support"
    );
    value["world"]["requests_executed_outcome"] = serde_json::json!("routed_only");
    value["world"]["effect_outcome_counts"] = serde_json::Value::Null;
}

#[cfg(test)]
#[path = "../tests/unit/session_commands/report_tests.rs"]
mod report_tests;
