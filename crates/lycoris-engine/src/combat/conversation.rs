//! USA battle banter owner: GetConversationParam 0x3BC940, AddRequest
//! 0x3BDE30, Process 0x3BE210 and request lifetime 0x3BCC40..0x3BD7F4.
//! Scripts, voice, portrait clones and projection remain with their existing
//! World owners. In particular a line does not complete on a guessed voice or
//! animation timer: its actual mode-13 script and action state are observed.
use crate::actors::ActorId;
use std::io;

pub const REQUEST_LIMIT: usize = 4096;
const FAST_GAP: f32 = f32::from_bits(0x3c23_d70a);
const GAP: f32 = 60.0;
const PARAMS: [u32; 27] = [
    0x00b41003, 0x00b41004, 0x00b41805, 0x00b41806, 0x00b41807, 0x00b41008, 0x00b41809, 0x00b4180a,
    0x00b4180b, 0x00b4180c, 0x00b4100d, 0x00b4180e, 0x00b4180f, 0x00b41810, 0x00b41011, 0x00b41012,
    0x00b41013, 0x00b41014, 0x00b41806, 0x00b44201, 0x00b44201, 0x00b44201, 0x00b41064, 0x00b41064,
    0x001e3101, 0x00b41415, 0x00b41416,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ConversationParam {
    /// The native list sorts ascending: a smaller number is nearer its head.
    pub priority: u8,
    pub flags: u8,
    pub duration: u16,
}

impl ConversationParam {
    pub fn for_id(id: u16) -> Option<Self> {
        let word = match id {
            0xc8..=0xe2 => PARAMS[usize::from(id - 0xc8)],
            0..=30 | 300..=330 => 0xffff7002,
            100..=110 => 0x00b41007,
            _ => return None,
        };
        Some(Self {
            priority: word as u8,
            flags: (word >> 8) as u8,
            duration: (word >> 16) as u16,
        })
    }
    pub fn droppable(self) -> bool {
        self.flags & 8 != 0
    }
    pub fn tactics(id: u16) -> bool {
        id < 31 || (300..=330).contains(&id)
    }
}

/// Native CBtlChrQueerControl::IsCanSpeak, USA table 0x3F23A0.
pub fn ailment_can_speak(ailment: u8) -> bool {
    matches!(ailment, 0 | 1 | 4 | 6 | 7 | 8 | 9 | 10)
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct SpeakerFacts {
    pub team: u8,
    pub attached: bool,
    pub prohibit_mode: u8,
    pub action_status: u8,
    pub ailment: u8,
    pub hp_percent: f32,
    pub tactics_starting: bool,
    pub fake_death: bool,
    pub targeting_non_effect: usize,
    pub last_bustup_base_signal: f32,
    /// The speaker is the current hero's instance 0: the request destructor
    /// (USA 0x3BD684..0x3BD6C4) compares character+A4 with Radi+164 +830.
    pub current_hero: bool,
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ConversationFrame {
    pub sync: f32,
    pub paused: bool,
    pub tactics_list_open: bool,
    pub tactics_window_open: bool,
    pub formation_pause: bool,
    pub camp_active: bool,
    pub volty_break: bool,
    pub battle_loop: bool,
    pub battle_elapsed: f32,
}

pub trait ConversationHost {
    fn speaker(&self, actor: ActorId) -> Option<SpeakerFacts>;
    fn team_zero_non_effect(&self) -> Vec<ActorId>;
    fn random(&mut self, upper: u32) -> io::Result<u32>;
    /// IsInForbiddenArea tests the hero and its current target, not the speaker.
    fn forbidden_area(&self) -> io::Result<bool>;
    fn rmf_exit(&mut self) -> io::Result<()>;
    /// Start real mode13/script0 and write the conversation id to local 1000.
    /// None is a native failed SetScriptNumber receipt, not fabricated success.
    fn start_script(&mut self, speaker: ActorId, id: u16) -> io::Result<Option<usize>>;
    fn script_live(&self, speaker: ActorId, slot: usize) -> bool;
    fn stop_script(&mut self, slot: usize) -> io::Result<()>;
    fn display_portrait(&mut self, speaker: ActorId, flags: u8, fade: f32) -> io::Result<()>;
    fn erase_portrait(&mut self, speaker: ActorId, fade: f32) -> io::Result<()>;
    fn portrait_exists(&self, speaker: ActorId) -> bool;
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ConversationRequest {
    pub speaker: ActorId,
    pub id: u16,
    pub script_slot: Option<usize>,
    pub waiting: bool,
    pub portrait_countdown: u8,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ConversationManager {
    requests: Vec<ConversationRequest>,
    pub showing_time: f32,
    pub gap: f32,
    pub ending: bool,
    interrupt_guard: bool,
    pub long_battle_requested: bool,
    pub chatter_time: f32,
    pub remembered_portrait: Option<ActorId>,
}

impl Default for ConversationManager {
    fn default() -> Self {
        Self {
            requests: Vec::new(),
            showing_time: -1.0,
            gap: 0.0,
            ending: false,
            interrupt_guard: false,
            long_battle_requested: false,
            chatter_time: 0.0,
            remembered_portrait: None,
        }
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn qualified_param(id: u16) -> io::Result<ConversationParam> {
    ConversationParam::for_id(id)
        .ok_or_else(|| invalid("unqualified native battle conversation ID"))
}

impl ConversationManager {
    pub fn requests(&self) -> &[ConversationRequest] {
        &self.requests
    }
    pub fn showing(&self) -> Option<&ConversationRequest> {
        (self.showing_time >= 0.0)
            .then(|| self.requests.first())
            .flatten()
    }
    pub fn search(
        &self,
        speaker: Option<ActorId>,
        id: Option<u16>,
    ) -> Option<&ConversationRequest> {
        self.requests.iter().find(|request| {
            speaker.is_none_or(|speaker| request.speaker == speaker)
                && id.is_none_or(|id| request.id == id)
        })
    }
    pub fn set_ending(&mut self, ending: bool) {
        self.ending = ending;
    }

    /// Native AddRequest returns zero on insertion and -1 for a refusal.
    pub fn add_request(
        &mut self,
        host: &mut impl ConversationHost,
        speaker: ActorId,
        id: u16,
    ) -> io::Result<i32> {
        let Some(facts) = host.speaker(speaker) else {
            return Ok(-1);
        };
        if facts.team != 0
            || !facts.attached
            || self.ending
            || facts.prohibit_mode == 1
            || (facts.prohibit_mode == 2
                && !matches!(id, 0xc9..=0xcc | 0xda)
                && !ConversationParam::tactics(id))
        {
            return Ok(-1);
        }
        let param = qualified_param(id)?;
        if param.flags & 4 == 0 && self.search(Some(speaker), Some(id)).is_some() {
            return Ok(-1);
        }
        // USA3BDFC0..3BE01C: a droppable line is refused whenever a line is
        // showing, or when the waiting head's priority is <= the new one.
        if param.droppable()
            && (self.showing_time >= 0.0
                || match self.requests.first() {
                    Some(request) => qualified_param(request.id)?.priority <= param.priority,
                    None => false,
                })
        {
            return Ok(-1);
        }
        match param.flags & 3 {
            1 => self.delete_showing(host, false)?,
            2 => self.delete_all(host)?,
            _ => {}
        }
        let mut index = 0;
        while index < self.requests.len() {
            let request = &self.requests[index];
            let old = qualified_param(request.id)?;
            if request.waiting {
                if old.priority < param.priority {
                    break;
                }
                if old.droppable() {
                    self.delete_request(host, index, true)?;
                    continue;
                }
            }
            index += 1;
        }
        if self.requests.len() >= REQUEST_LIMIT {
            return Err(invalid("battle conversation request budget exceeded"));
        }
        self.requests.try_reserve(1).map_err(io::Error::other)?;
        // A live request remains the first node. Equal-priority arrivals are
        // appended after earlier equal-priority requests, matching 3BDD78.
        let start = usize::from(self.showing_time >= 0.0 && !self.requests.is_empty());
        let mut insert = self.requests.len();
        for (index, request) in self.requests.iter().enumerate().skip(start) {
            if param.priority < qualified_param(request.id)?.priority {
                insert = index;
                break;
            }
        }
        self.requests.insert(
            insert,
            ConversationRequest {
                speaker,
                id,
                script_slot: None,
                waiting: true,
                portrait_countdown: 0,
            },
        );
        if insert == 0 {
            self.gap = FAST_GAP;
        }
        Ok(0)
    }

    fn delete_request(
        &mut self,
        host: &mut impl ConversationHost,
        index: usize,
        now: bool,
    ) -> io::Result<()> {
        let showing = index == 0;
        let request = self.requests.remove(index);
        // DeleteRequest calls FinishShow for the list head, even if it has not
        // started; this is distinct from DeleteShowing's showing-time guard.
        if showing {
            if let Some(slot) = request.script_slot {
                host.stop_script(slot)?;
            }
            host.rmf_exit()?;
            host.erase_portrait(request.speaker, if now { 0.0 } else { 5.0 })?;
            self.showing_time = -1.0;
            if host.portrait_exists(request.speaker) {
                self.remembered_portrait = Some(request.speaker);
            }
        }
        // The node is unlinked and FinishShow has run; its destructor follows
        // (vtable+8 at 0x3BD970).
        self.request_destroyed(host, &request)
    }

    /// ~CBtlConversationRequest (USA 0x3BD530). A 0xCD line, or a 0xC8 line
    /// whose speaker is not the current hero (0x3BD684..0x3BD6C4), that
    /// actually showed (+0x21 cleared by StartShow 0x3BD508) and leaves the
    /// list empty (manager+0xC, the CManager count) asks one teammate to
    /// answer with 0xDE / 0xDF. The searcher keeps team 0, non-effect
    /// characters other than the speaker whose HP rate is not below one half
    /// (0x3BD5E0..0x3BD614; SieveByHpLowerRate 0x3B85D0 with the invert byte
    /// set), and draws only when one remains (0x3BD618..0x3BD64C).
    fn request_destroyed(
        &mut self,
        host: &mut impl ConversationHost,
        request: &ConversationRequest,
    ) -> io::Result<()> {
        let reply = match request.id {
            0xcd => 0xde,
            0xc8 => 0xdf,
            _ => return Ok(()),
        };
        if request.waiting
            || !self.requests.is_empty()
            || (reply == 0xdf
                && host
                    .speaker(request.speaker)
                    .is_some_and(|facts| facts.current_hero))
        {
            return Ok(());
        }
        let candidates: Vec<ActorId> = host
            .team_zero_non_effect()
            .into_iter()
            .filter(|&candidate| {
                candidate != request.speaker
                    && host
                        .speaker(candidate)
                        .is_some_and(|facts| facts.hp_percent >= 0.5)
            })
            .collect();
        if candidates.is_empty() {
            return Ok(());
        }
        let index = host.random(candidates.len() as u32)? as usize;
        let speaker = *candidates
            .get(index)
            .ok_or_else(|| invalid("conversation reply random result outside roster"))?;
        self.add_request(host, speaker, reply).map(|_| ())
    }

    pub fn delete_showing(
        &mut self,
        host: &mut impl ConversationHost,
        now: bool,
    ) -> io::Result<()> {
        if self.interrupt_guard {
            return Ok(());
        }
        if now
            && let Some(speaker) = self.remembered_portrait
            && host.portrait_exists(speaker)
        {
            host.erase_portrait(speaker, 0.0)?;
            self.remembered_portrait = None;
        }
        if self.showing_time >= 0.0 && !self.requests.is_empty() {
            self.delete_request(host, 0, now)?;
            self.gap = GAP;
        }
        Ok(())
    }

    pub fn delete_all(&mut self, host: &mut impl ConversationHost) -> io::Result<()> {
        // DeleteAllRequest (USA 0x3BDB10..0x3BDB30) saves each node's next
        // pointer before DeleteRequest, so a reply the last node's destructor
        // queues lands after the walk and survives it.
        for _ in 0..self.requests.len() {
            self.delete_request(host, 0, false)?;
        }
        self.gap = GAP;
        self.showing_time = -1.0;
        Ok(())
    }

    pub fn delete_waiting(
        &mut self,
        host: &mut impl ConversationHost,
        speaker: ActorId,
        id: u16,
    ) -> io::Result<()> {
        if let Some(index) = self
            .requests
            .iter()
            .position(|request| request.waiting && request.speaker == speaker && request.id == id)
        {
            self.delete_request(host, index, false)?;
        }
        Ok(())
    }

    pub fn character_deleted(
        &mut self,
        host: &mut impl ConversationHost,
        speaker: ActorId,
    ) -> io::Result<()> {
        let previous_head = self.requests.first().map(|request| request.speaker);
        let mut index = 0;
        while index < self.requests.len() {
            if self.requests[index].speaker == speaker {
                self.delete_request(host, index, true)?;
            } else {
                index += 1;
            }
        }
        if previous_head.is_some()
            && previous_head != self.requests.first().map(|request| request.speaker)
        {
            self.gap = GAP;
        }
        if self.remembered_portrait == Some(speaker) {
            self.remembered_portrait = None;
        }
        Ok(())
    }

    pub fn add_win_message(
        &mut self,
        host: &mut impl ConversationHost,
        speaker: ActorId,
        elapsed: f32,
    ) -> io::Result<i32> {
        let Some(facts) = host.speaker(speaker) else {
            return Ok(-1);
        };
        let id = if facts.ailment != 0 {
            // USA3BDB88 places the getter's low byte in a0 before IsCanSpeak.
            if !ailment_can_speak(facts.ailment) {
                return Ok(-1);
            }
            0xdc
        } else if elapsed >= 3600.0 || facts.hp_percent <= 0.15 {
            0xdb
        } else {
            0xdd
        };
        self.add_request(host, speaker, id)
    }

    pub(crate) fn can_show(
        &self,
        host: &impl ConversationHost,
        request: &ConversationRequest,
        frame: ConversationFrame,
    ) -> io::Result<bool> {
        let Some(facts) = host.speaker(request.speaker) else {
            return Ok(false);
        };
        if !matches!(request.id, 0xc8 | 0xe0) && matches!(facts.action_status, 10 | 11) {
            return Ok(false);
        }
        let param = qualified_param(request.id)?;
        if param.flags & 0x40 == 0 && host.forbidden_area()? {
            return Ok(false);
        }
        Ok(ailment_can_speak(facts.ailment) && !frame.tactics_window_open)
    }

    fn start_show(&mut self, host: &mut impl ConversationHost) -> io::Result<bool> {
        let request = &self.requests[0];
        let Some(facts) = host.speaker(request.speaker) else {
            return Ok(false);
        };
        let passes = match request.id {
            0xe0 => !matches!(facts.action_status, 10 | 11),
            0xd7 => facts.action_status == 16,
            0xd6 => facts.action_status == 14,
            0xd2 => facts.targeting_non_effect >= 3,
            0xcd => facts.hp_percent <= 0.15,
            100..=111 => request.id - 100 == u16::from(facts.ailment),
            _ => true,
        };
        if !passes {
            return Ok(false);
        }
        host.rmf_exit()?;
        let slot = host.start_script(request.speaker, request.id)?;
        let request = &mut self.requests[0];
        request.script_slot = slot;
        request.portrait_countdown = u8::from(qualified_param(request.id)?.flags & 0x10 != 0);
        request.waiting = false;
        Ok(true)
    }

    fn showing_done(&mut self, host: &mut impl ConversationHost) -> io::Result<bool> {
        let Some(request) = self.requests.first().cloned() else {
            return Ok(false);
        };
        let Some(facts) = host.speaker(request.speaker) else {
            return Ok(true);
        };
        if !ailment_can_speak(facts.ailment) {
            return Ok(true);
        }
        let param = qualified_param(request.id)?;
        if self.showing_time >= GAP {
            if matches!(facts.action_status, 9 | 12) {
                if !facts.fake_death {
                    self.interrupt_guard = true;
                    let added = self.add_request(host, request.speaker, 0xe0);
                    self.interrupt_guard = false;
                    added?;
                }
                return Ok(true);
            }
            if param.flags & 0x40 == 0 && host.forbidden_area()? {
                return Ok(true);
            }
        }
        if ConversationParam::tactics(request.id) && !facts.tactics_starting {
            return Ok(true);
        }
        let mut limit = if param.duration == u16::MAX {
            f32::MAX
        } else {
            f32::from(param.duration)
        };
        if self
            .requests
            .get(1)
            .is_some_and(|next| ConversationParam::tactics(next.id))
        {
            limit = GAP;
        }
        if self.showing_time > limit {
            return Ok(true);
        }
        if let Some(slot) = request.script_slot
            && !host.script_live(request.speaker, slot)
        {
            self.requests[0].script_slot = None;
            host.rmf_exit()?;
            return Ok(true);
        }
        if request.portrait_countdown != 0 {
            self.requests[0].portrait_countdown -= 1;
            if self.requests[0].portrait_countdown == 0 {
                let flags = 0x81
                    | if facts.last_bustup_base_signal >= 1.0 {
                        0x20
                    } else {
                        0
                    };
                host.display_portrait(request.speaker, flags, 5.0)?;
            }
        }
        Ok(false)
    }

    pub fn process(
        &mut self,
        host: &mut impl ConversationHost,
        frame: ConversationFrame,
    ) -> io::Result<()> {
        if !frame.sync.is_finite() || frame.sync < 0.0 || !frame.battle_elapsed.is_finite() {
            return Err(invalid("non-finite battle conversation frame"));
        }
        if frame.paused || frame.tactics_list_open || frame.formation_pause {
            return Ok(());
        }
        if frame.camp_active || frame.volty_break {
            return self.delete_showing(host, true);
        }
        if frame.battle_loop {
            if !self.long_battle_requested && frame.battle_elapsed >= 3600.0 {
                self.long_battle_requested = true;
                self.random_request(host, 0xd8)?;
            }
            // USA Process 3BE458..3BE470: `add.s` sync, `c.lt.s` 600 < time,
            // `sub.s` 600, then Random(300) < 10.
            use crate::fall_control::ee;
            self.chatter_time = ee::add(self.chatter_time, frame.sync);
            if ee::lt(600.0, self.chatter_time) {
                self.chatter_time = ee::sub(self.chatter_time, 600.0);
                if host.random(300)? < 10 {
                    self.random_request(host, 0xd9)?;
                }
            }
        }
        if self.showing_time >= 0.0 && self.showing_done(host)? {
            self.delete_request(host, 0, false)?;
            self.showing_time = -1.0;
            self.gap = match self.requests.first() {
                Some(next) if qualified_param(next.id)?.flags & 0x20 != 0 => FAST_GAP,
                _ => GAP,
            };
        }
        if self.gap > 0.0 {
            self.gap -= frame.sync;
            if self.gap <= 0.0 {
                self.gap = 0.0;
                while let Some(request) = self.requests.first() {
                    if !self.can_show(host, request, frame)? {
                        if qualified_param(request.id)?.droppable() {
                            self.delete_request(host, 0, false)?;
                            continue;
                        }
                        self.gap = FAST_GAP;
                        break;
                    }
                    if !self.start_show(host)? {
                        self.delete_request(host, 0, false)?;
                        continue;
                    }
                    self.showing_time = 0.0;
                    break;
                }
            }
        }
        if self.showing_time >= 0.0 {
            self.showing_time += frame.sync;
        }
        Ok(())
    }

    fn random_request(&mut self, host: &mut impl ConversationHost, id: u16) -> io::Result<()> {
        let eligible = host.team_zero_non_effect();
        if !eligible.is_empty() {
            let index = host.random(eligible.len() as u32)? as usize;
            let speaker = *eligible
                .get(index)
                .ok_or_else(|| invalid("conversation random result outside roster"))?;
            self.add_request(host, speaker, id)?;
        }
        Ok(())
    }

    pub fn retained_bytes(&self) -> usize {
        self.requests.capacity() * std::mem::size_of::<ConversationRequest>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for value in [
            self.showing_time.to_bits(),
            self.gap.to_bits(),
            u32::from(self.ending),
            u32::from(self.interrupt_guard),
            u32::from(self.long_battle_requested),
            self.chatter_time.to_bits(),
        ] {
            fold(value);
        }
        fold(u32::from(self.remembered_portrait.is_some()));
        if let Some(actor) = self.remembered_portrait {
            super::character::fold_actor(Some(actor), fold);
        }
        fold(self.requests.len() as u32);
        for request in &self.requests {
            super::character::fold_actor(Some(request.speaker), fold);
            fold(u32::from(request.id));
            fold(request.script_slot.map_or(u32::MAX, |slot| slot as u32));
            fold(u32::from(request.waiting));
            fold(u32::from(request.portrait_countdown));
        }
    }
}

/// IsInForbiddenArea's inclusive overlap test, USA3BCBA0..3BCC04. Points use
/// primitive-group logical 640x480 centered coordinates, not host window pixels.
pub fn overlaps_forbidden_area(points: [[f32; 2]; 2]) -> bool {
    let xmin = points[0][0].min(points[1][0]);
    let xmax = points[0][0].max(points[1][0]);
    let ymin = points[0][1].min(points[1][1]);
    let ymax = points[0][1].max(points[1][1]);
    !(xmax < -320.0 || xmin > -320.0 / 3.0 || ymax < 240.0 / 3.0 || ymin > 240.0)
}

#[cfg(test)]
#[path = "../../tests/unit/combat/conversation.rs"]
mod tests;
