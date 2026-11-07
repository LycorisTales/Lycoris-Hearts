//! Bounded USA native title controller. Authored title event owns menu/movie/BGM
//! timing; no desktop clock or replacement idle timeout lives here.
use crate::pad::{CROSS, Ps2PadState};

pub const TITLE_MAP: u16 = 990;

pub const TITLE_SCRIPT: u16 = 256;
/// Compatibility name; this is a map-local script selector.
pub const TITLE_EVENT: u16 = TITLE_SCRIPT;
pub const TITLE_ENTRY: u16 = 0;
pub const LOGO_TEXTURE_ADDRESS_USA: u32 = 0x0039_0580;
pub const LOGO_TEXTURE_BYTES: usize = 0x0e54;
pub const LOGO_SPRITE_SIZE: [u16; 2] = [398, 62];
pub const LOGO_HOLD_FRAMES: u16 = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BootState {
    Init,

    ReturnTitle,
    LogoFadeIn,
    LogoHold,
    LogoFadeOut,
    LogoRelease,
    LoadTitle,
    ChangeTitle,
    TitleScript,
    TitleFadeOut,
    Endpoint,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TitleEndpoint {
    NewGame,
    ContinueSelectionRequired,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BootRequest {
    InitializeTitle,
    LoadMap { slot: u8, map: u16 },
    ShowLogo,
    Fade { to_black: bool, frames: u16 },
    ReleaseLogo,
    ChangeMap { slot: u8, flags: u32 },
    ConfigureTitleCamera,
    StartTitleScript { kind: u8, event: u16, entry: u16 },
    CleanupTitle,
    Endpoint(TitleEndpoint),
}
/// Feedback is sampled by the host after its native workers run. Flags 930/931
/// and 928/929 must come from the authored event, never a fabricated menu timer.
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BootFeedback {
    pub fade_working: bool,
    pub logo_released: bool,
    pub map_loading: bool,
    pub font_loading: bool,
    pub map_changing: bool,
    pub title_script_running: bool,

    pub field_task_readiness: Option<u8>,
    pub flags_930_931: u8,
    pub flags_928_929: u8,
}
/// Authored flag pairs, available even when the title has no persistent field seed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TitleScriptFlags {
    pub progress: u8,
    pub selection: u8,
}
impl TitleScriptFlags {
    /// USA OpeningTitleEnd383484..34C8 consumes script progress3 and
    /// writes1 before dispatching Continue/New Game/Options. Other exits
    /// write2 at3835A8..35E0. This caller write precedes title teardown.
    #[must_use]
    pub fn after_opening_title_end(self) -> Self {
        Self {
            progress: if self.progress == 3 { 1 } else { 2 },
            ..self
        }
    }
    pub fn from_event_flags(flags: &crate::flags::EventFlags) -> Self {
        Self {
            progress: u8::from(flags.get(930)) | (u8::from(flags.get(931)) << 1),
            selection: u8::from(flags.get(928)) | (u8::from(flags.get(929)) << 1),
        }
    }

    pub fn development_entry(self, held: u16) -> Option<crate::game_state::SeedSource> {
        if self.progress != 1 {
            None
        } else if held & crate::pad::R1 != 0 {
            Some(crate::game_state::SeedSource::FreshR1)
        } else if held & crate::pad::R2 != 0 {
            Some(crate::game_state::SeedSource::DebugR2)
        } else {
            None
        }
    }
}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BootController {
    state: BootState,
    logo_frames: u16,
    endpoint: Option<TitleEndpoint>,
}
impl Default for BootController {
    fn default() -> Self {
        Self {
            state: BootState::Init,
            logo_frames: 0,
            endpoint: None,
        }
    }
}
impl BootController {
    /// MemoryCardLoadRun386A60 returns to title state0x31, not startup logos.
    /// The host must restore the captured authored flag pairs in the new title session.
    pub fn return_from_load_menu() -> Self {
        Self {
            state: BootState::ReturnTitle,
            logo_frames: 0,
            endpoint: None,
        }
    }

    /// Host-only title controller fields, saved alongside the engine transcript.
    pub fn snapshot(&self) -> (BootState, u16, Option<TitleEndpoint>) {
        (self.state, self.logo_frames, self.endpoint)
    }
    pub fn from_snapshot(
        state: BootState,
        logo_frames: u16,
        endpoint: Option<TitleEndpoint>,
    ) -> Self {
        Self {
            state,
            logo_frames,
            endpoint,
        }
    }

    pub fn state(&self) -> BootState {
        self.state
    }
    pub fn endpoint(&self) -> Option<TitleEndpoint> {
        self.endpoint
    }
    /// One native frame unit per call. Requests are emitted once on transitions.
    /// The host must apply emitted requests before supplying the next feedback.
    pub fn tick(&mut self, pad: &Ps2PadState, feedback: BootFeedback) -> Vec<BootRequest> {
        let mut out = Vec::new();
        let cross = pad.held & CROSS != 0;
        match self.state {
            BootState::ReturnTitle => {
                out.extend([
                    BootRequest::InitializeTitle,
                    BootRequest::LoadMap {
                        slot: 0,
                        map: TITLE_MAP,
                    },
                ]);
                self.state = BootState::LoadTitle;
            }
            BootState::Init => {
                out.extend([
                    BootRequest::InitializeTitle,
                    BootRequest::LoadMap {
                        slot: 0,
                        map: TITLE_MAP,
                    },
                    BootRequest::ShowLogo,
                    BootRequest::Fade {
                        to_black: false,
                        frames: if cross { 15 } else { 30 },
                    },
                ]);
                self.state = BootState::LogoFadeIn;
            }
            BootState::LogoFadeIn if !feedback.fade_working => {
                self.state = BootState::LogoHold;
                // Native hold processing starts on this same fade-complete Run.
                if cross {
                    out.push(BootRequest::Fade {
                        to_black: true,
                        frames: 15,
                    });
                    self.state = BootState::LogoFadeOut;
                }
                self.logo_frames = self.logo_frames.saturating_add(1);
            }
            BootState::LogoHold => {
                if self.logo_frames >= LOGO_HOLD_FRAMES || cross {
                    out.push(BootRequest::Fade {
                        to_black: true,
                        frames: if self.logo_frames >= LOGO_HOLD_FRAMES {
                            30
                        } else {
                            15
                        },
                    });
                    self.state = BootState::LogoFadeOut;
                }
                self.logo_frames = self.logo_frames.saturating_add(1);
            }
            BootState::LogoFadeOut if !feedback.fade_working => {
                out.push(BootRequest::ReleaseLogo);
                self.state = BootState::LogoRelease;
            }
            BootState::LogoRelease if feedback.logo_released => {
                out.push(BootRequest::LoadMap {
                    slot: 0,
                    map: TITLE_MAP,
                });
                self.state = BootState::LoadTitle;
            }
            BootState::LoadTitle if !feedback.map_loading && !feedback.font_loading => {
                out.push(BootRequest::ChangeMap { slot: 0, flags: 32 });
                self.state = BootState::ChangeTitle;
            }
            BootState::ChangeTitle if !feedback.map_changing => {
                out.push(BootRequest::ConfigureTitleCamera);
                out.push(BootRequest::StartTitleScript {
                    kind: 3,
                    event: TITLE_EVENT,
                    entry: TITLE_ENTRY,
                });
                self.state = BootState::TitleScript;
            }
            BootState::TitleScript if !feedback.title_script_running => {
                if !feedback.fade_working {
                    out.push(BootRequest::Fade {
                        to_black: true,
                        frames: if feedback.flags_930_931 == 3 { 20 } else { 90 },
                    });
                }
                self.state = BootState::TitleFadeOut;
            }
            BootState::TitleFadeOut
                if !feedback.fade_working
                    && feedback
                        .field_task_readiness
                        .is_some_and(|ready| ready >= 2) =>
            {
                if feedback.flags_930_931 == 3 {
                    let endpoint = match feedback.flags_928_929 {
                        1 => Some(TitleEndpoint::ContinueSelectionRequired),
                        0 | 3 => Some(TitleEndpoint::NewGame),
                        _ => None,
                    };
                    if let Some(endpoint) = endpoint {
                        self.endpoint = Some(endpoint);
                        out.extend([BootRequest::CleanupTitle, BootRequest::Endpoint(endpoint)]);
                        self.state = BootState::Endpoint;
                    }
                } else {
                    out.push(BootRequest::CleanupTitle);
                    self.logo_frames = 0;
                    self.state = BootState::Init;
                }
            }
            _ => {}
        }
        out
    }
}

#[cfg(test)]
#[path = "../tests/unit/boot/tests.rs"]
mod tests;
