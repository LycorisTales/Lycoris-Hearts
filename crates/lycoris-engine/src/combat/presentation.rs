//! USA battle presentation state. Native fades wait for a captured picture;
//! animation and window completion remain separate from that capture gate.

use crate::rng::EngineRandom;
use lycoris_formats::paf::{self, Paf};
use std::{io, sync::Arc};

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BattleInVertex {
    pub position: [f32; 2],
    pub uv: [f32; 2],
    /// GS neutral RGB 128, alpha in the native 0..128 blend range.
    pub alpha: u8,
}

/// CrossFaderBase::PrepareForRendering_Blur (USA 0x27E8D0). The renderer
/// keeps the captured picture and previous completed blur output separately.
/// `restore_scene` selects the live incoming scene instead of the capture.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BattleInFrame {
    pub id: u64,
    pub sequence: u64,
    pub capture_pending: bool,
    pub state: u8,
    pub capture_size: [u16; 2],
    pub display_size: [u16; 2],
    pub center: [f32; 2],
    pub uv_center: [f32; 2],
    pub rotation: f32,
    pub zoom: f32,
    pub fan_scale: f32,
    pub capture_scale: f32,
    pub center_alpha: u8,
    pub edge_alpha: u8,
    pub clut_low: u8,
    pub clut_high: u8,
    pub previous_color: u32,
    pub plane_color: u32,
    pub restore_scene: bool,
}

impl BattleInFrame {
    /// CalcFan USA 0x27E1B0 and MakeTag_TexBltFan 0x27E3A0. UVs wrap;
    /// the fan samples resident ucMaskSif with a black CLUT. Additive
    /// Cs*As/128 + Cd preserves RGB and writes the destination alpha used
    /// by the subsequent captured/live-scene blit (ALPHA=0x54).
    ///
    /// EE order: MakeTag 27E4F0..27E554 forms the radius from the integer
    /// w*w + h*h (`cvt.s.w`, `sqrt.s`, `mul.s` +0x698) and the UV radius by
    /// two `div.s` (cvt(h), then 1.5). CalcFan steps `div.s` 2pi / cvt(12 - 2)
    /// and per vertex calls precious_cosf 1E8F70 / precious_sinf 1E9140 (VU0;
    /// the port's `precious_sincos` lanes) of the angle and of `add.s` angle +
    /// rotation; XY are `adda.s` cvt(origin) + centre, `madd.s` + c * radius;
    /// UV `add.s` uv + `mul.s` c * uv radius; then `sub.s` the step. MakeTag
    /// writes every vertex, the centre too, as `cvt.w.s`(0.5 + XY)
    /// (27E630..27E648, 27E714..27E730).
    pub fn fan_vertices(&self) -> [BattleInVertex; 12] {
        use crate::fall_control::ee;
        const COUNT: i32 = 12;
        let [width, height] = self.display_size.map(i32::from);
        let radius = ee::mul(
            ee::sqrt(ee::cvt_s_w(
                width
                    .wrapping_mul(width)
                    .wrapping_add(height.wrapping_mul(height)),
            )),
            self.fan_scale,
        );
        let uv_radius = ee::div(ee::div(radius, ee::cvt_s_w(height)), 1.5);
        let angle_step = ee::div(f32::from_bits(0x40c9_0fdb), ee::cvt_s_w(COUNT - 2));
        // 27E214..27E24C: 0x800 - lh / 2 (toward zero).
        let origin = [0x800 - width / 2, 0x800 - height / 2];
        let base = origin.map(ee::cvt_s_w);
        let pixel = |lane: usize, value: f32| {
            (ee::cvt_w_s(ee::add(0.5, value)).wrapping_sub(origin[lane])) as f32
        };
        let sincos = |angle: f32| crate::head_look::precious_sincos(angle).unwrap_or([0.0, 0.0]);
        let mut vertices = [BattleInVertex {
            position: self.center,
            uv: self.uv_center,
            alpha: self.edge_alpha,
        }; COUNT as usize];
        vertices[0].alpha = self.center_alpha;
        vertices[0].position = [
            pixel(0, ee::add(base[0], self.center[0])),
            pixel(1, ee::add(base[1], self.center[1])),
        ];
        let mut angle = 0.0_f32;
        for vertex in &mut vertices[1..] {
            let [cosine, sine] = sincos(angle);
            let [uv_cosine, uv_sine] = sincos(ee::add(angle, self.rotation));
            vertex.position = [
                pixel(
                    0,
                    ee::add(ee::add(base[0], self.center[0]), ee::mul(cosine, radius)),
                ),
                pixel(
                    1,
                    ee::add(ee::add(base[1], self.center[1]), ee::mul(sine, radius)),
                ),
            ];
            vertex.uv = [
                ee::add(self.uv_center[0], ee::mul(uv_cosine, uv_radius)),
                ee::add(self.uv_center[1], ee::mul(uv_sine, uv_radius)),
            ];
            angle = ee::sub(angle, angle_step);
        }
        vertices
    }

    /// CalcClut USA 0x27E110. This transforms each original ucMaskSif
    /// palette alpha, before texture filtering, into the black CLUT alpha.
    pub fn clut_alpha(&self, alpha: u8) -> u8 {
        if alpha < self.clut_low {
            0
        } else if alpha < self.clut_high {
            let low = u32::from(self.clut_low);
            let delta = u32::from(alpha) - low;
            (low + (delta << 7) / u32::from(self.clut_high - self.clut_low)).min(128) as u8
        } else {
            128
        }
    }
}

/// CRadiBattleInFade / CrossFaderBase. `SetParam(kind & 3 != 0)` releases
/// the existing hold, while kind zero captures a new outgoing picture.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BattleInFade {
    id: u64,
    sequence: u64,
    flags: u32,
    ready: bool,
    active: bool,
    release: bool,
    timer: f32,
    drift: [f32; 2],
    frame: BattleInFrame,
}

impl BattleInFade {
    pub fn new(id: u64, display_size: [u16; 2]) -> io::Result<Self> {
        Self::with_flags(id, display_size, 0)
    }

    fn with_flags(id: u64, display_size: [u16; 2], flags: u32) -> io::Result<Self> {
        if display_size.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "battle fade requires nonzero native display dimensions",
            ));
        }
        Ok(Self {
            id,
            sequence: 0,
            flags,
            ready: false,
            active: true,
            release: false,
            timer: 0.0,
            drift: [0.0; 2],
            frame: BattleInFrame {
                id,
                sequence: 0,
                capture_pending: true,
                state: 0,
                capture_size: [640, 224],
                display_size,
                center: display_size.map(|value| f32::from(value / 2)),
                uv_center: [0.5, 0.5],
                rotation: 0.0,
                zoom: f32::from_bits(0x3f81_eb85),
                fan_scale: 1.0,
                capture_scale: 1.0,
                center_alpha: 128,
                edge_alpha: 128,
                clut_low: 0,
                clut_high: 0,
                previous_color: 0x8086_8686,
                plane_color: 0x047e_97b1,
                restore_scene: false,
            },
        })
    }

    pub fn capture_ready(&mut self, id: u64) {
        if self.active && self.id == id {
            self.ready = true;
        }
    }
    pub fn release(&mut self) {
        self.release = true;
    }
    pub fn stop(&mut self) {
        self.active = false;
    }
    pub fn working(&self) -> u8 {
        if !self.active {
            0
        } else if self.ready {
            1
        } else {
            5
        }
    }
    /// USA27B140/27B120 and manager2B1368: capture readiness admits the
    /// exclusive stop once, then ResetExclusive clears only flag0x10.
    pub fn take_exclusive(&mut self) -> bool {
        let exclusive = self.flags & 0x10 != 0 && self.working() & 5 == 1;
        if exclusive {
            self.flags &= !0x10;
        }
        exclusive
    }
    pub fn frame(&self) -> Option<BattleInFrame> {
        self.active.then_some(BattleInFrame {
            capture_pending: !self.ready,
            sequence: self.sequence,
            ..self.frame
        })
    }
    pub fn state(&self) -> u8 {
        self.frame.state
    }
    pub fn timer(&self) -> f32 {
        self.timer
    }

    /// USA Run_Blur 0x27B150. A readiness wait consumes neither time nor RNG.
    pub fn run(
        &mut self,
        sync: f32,
        random: &mut EngineRandom,
    ) -> io::Result<Option<BattleInFrame>> {
        if !sync.is_finite() || sync < 0.0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid battle fade sync",
            ));
        }
        if !self.active || !self.ready {
            return Ok(self.frame());
        }
        match self.frame.state {
            0 | 1 => {
                self.frame.zoom = f32::from_bits(0x3f6c_cccd);
                self.frame.previous_color = 0x8085_8585;
                self.frame.plane_color = 0x037e_97b1;
                self.frame.uv_center = [0.5, 0.5];
                let pi = f32::from_bits(0x4049_0fdb);
                self.frame.rotation = (2.0 * random.draw_float()) * pi;
                let angle = 2.0 * (pi * random.draw_float());
                self.drift = [(0.1 * angle.cos()) / 30.0, (0.1 * angle.sin()) / 30.0];
                // Native states 0 -> 1 -> 2 execute in the same Run.
                self.timer = 15.0;
                self.frame.state = 3;
            }
            2 => {
                // USA27B27C writes timer0 before entering state2, then
                // 27B2A8/2B8 publish timer15/state3 in that same Run. Neither
                // SetParam nor any later native state can persist state2 with
                // a positive timer; that pair indicates invalid owned state.
                if self.timer > 0.0 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "battle blur state2 cannot retain a positive timer",
                    ));
                }
                self.timer = 15.0;
                self.frame.state = 3;
            }
            3 => {
                if self.timer <= 0.0 {
                    self.timer = 90.0;
                    self.frame.state = 4;
                }
                self.frame.center_alpha = 64;
                self.frame.edge_alpha = 0;
                self.frame.clut_high = 128;
            }
            4 => {
                if self.timer <= 0.0 {
                    self.frame.state = 5;
                } else {
                    let ratio = 1.0 - self.timer / 90.0;
                    // USA27B434..27B4F4: +694 = 64 - 37*r,
                    // +697 = 128 + 62*r. This state does not write +695;
                    // retain the zero edge alpha from the preceding state.
                    self.frame.center_alpha = native_byte(64.0 + -37.0 * ratio);
                    self.frame.clut_high = native_byte(128.0 + 62.0 * ratio);
                }
            }
            5 => {
                if self.release {
                    self.timer = 24.0;
                    self.frame.state = 6;
                    self.frame.restore_scene = true;
                }
                self.frame.center_alpha = 27;
                self.frame.clut_high = 190;
            }
            6 => {
                if self.timer <= 0.0 {
                    self.timer = 15.0;
                    self.frame.state = 7;
                }
                self.frame.fan_scale = 0.5;
                self.frame.center_alpha = 56;
                self.frame.edge_alpha = 8;
                self.frame.clut_low = 0;
                self.frame.clut_high = 0;
                self.frame.center = self.frame.display_size.map(|value| f32::from(value / 2));
                self.frame.previous_color = 0x8083_8383;
            }
            7 => {
                if self.timer <= 0.0 {
                    self.frame.state = 8;
                    self.frame.clut_high = 0;
                }
                let ratio = 1.0 - self.timer / 15.0;
                self.frame.center_alpha = native_byte(56.0 + 72.0 * ratio);
                self.frame.edge_alpha = native_byte(8.0 + 120.0 * ratio);
            }
            8 => {
                self.stop();
                return Ok(None);
            }
            state => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid battle blur state {state}"),
                ));
            }
        }
        self.frame.zoom =
            (self.frame.zoom + f32::from_bits(0x3a20_32f9) * sync).min(f32::from_bits(0x3f90_0000));
        for index in 0..2 {
            self.frame.uv_center[index] += self.drift[index];
            if self.frame.uv_center[index] > 1.0 {
                self.frame.uv_center[index] -= 1.0;
            }
            if self.frame.uv_center[index] < 0.0 {
                self.frame.uv_center[index] += 1.0;
            }
        }
        self.timer = (self.timer - sync).max(0.0);
        self.sequence = self.sequence.wrapping_add(1);
        Ok(self.frame())
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for value in [
            self.id as u32,
            (self.id >> 32) as u32,
            self.sequence as u32,
            (self.sequence >> 32) as u32,
            self.flags,
            u32::from(self.ready),
            u32::from(self.active),
            u32::from(self.release),
            self.timer.to_bits(),
            self.drift[0].to_bits(),
            self.drift[1].to_bits(),
        ] {
            fold(value);
        }
        self.frame.fold_digest(fold);
    }
}

impl BattleInFrame {
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for value in [
            self.id as u32,
            (self.id >> 32) as u32,
            self.sequence as u32,
            (self.sequence >> 32) as u32,
            u32::from(self.capture_pending),
            u32::from(self.state),
            u32::from(self.capture_size[0]),
            u32::from(self.capture_size[1]),
            u32::from(self.display_size[0]),
            u32::from(self.display_size[1]),
            self.center[0].to_bits(),
            self.center[1].to_bits(),
            self.uv_center[0].to_bits(),
            self.uv_center[1].to_bits(),
            self.rotation.to_bits(),
            self.zoom.to_bits(),
            self.fan_scale.to_bits(),
            self.capture_scale.to_bits(),
            u32::from(self.center_alpha),
            u32::from(self.edge_alpha),
            u32::from(self.clut_low),
            u32::from(self.clut_high),
            self.previous_color,
            self.plane_color,
            u32::from(self.restore_scene),
        ] {
            fold(value);
        }
    }
}

fn native_byte(value: f32) -> u8 {
    (value.trunc() as i32) as u8
}

/// Independent state retained by the World battle owner.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BattlePresentation {
    pub battle_in: Option<BattleInFade>,
    generation: u64,
    pub cursors: Option<[TargetCursor; 2]>,
    pub tactics_result: i32,
    pub tactics: Option<super::tactics_presentation::TacticsWindowManager>,
    pub tactics_pause: Option<crate::world::battle_tactics::TacticsPause>,
    pub analysis_result: i32,
    pub analysis: Option<super::tactics_presentation::AnalysisWindowManager>,
    pub analysis_pause: Option<crate::world::battle_tactics::TacticsPause>,
    pub results: Option<super::results_presentation::ResultsWindowManager>,
    pub countdown: Option<super::countdown::CountdownWindow>,
    /// End clears the manager immediately; its native child exits remain in
    /// the global window handler independently of a later manager Start.
    pub hud: Option<HeroHud>,
    /// Native manager+2B4..2C8 survives FrameOut while the HUD pointer is null.
    pub hud_meters: HeroHudMeters,
    /// Clear releases the manager pointer immediately; the window handler
    /// retains each exiting HUD until its own PAF handles have finished.
    pub retiring_huds: Vec<HeroHud>,
    pub damage_windows: [BattleDamageSlot; 14],
    pub status_icons: [Option<BattleStatusIcon>; 14],
    pub volty_parameter: BattleVoltyParameter,
    pub volty_damage: Option<BattleVoltyDamage>,
    pub retiring_volty_damage: Vec<BattleVoltyDamage>,
    pub colour_controllers:
        std::collections::BTreeMap<crate::actors::ActorId, BattleColourController>,
    pub windows: std::collections::BTreeMap<u16, BattleWindow>,
    pub screen_flash: ScreenFlash,
    pub fence: ConversationFence,
    sync: f32,
}

impl Default for BattlePresentation {
    fn default() -> Self {
        Self {
            battle_in: None,
            generation: 0,
            cursors: None,
            tactics_result: -1,
            tactics: None,
            tactics_pause: None,
            analysis_result: -1,
            analysis: None,
            analysis_pause: None,
            results: None,
            countdown: None,
            hud: None,
            hud_meters: HeroHudMeters::default(),
            retiring_huds: Vec::new(),
            damage_windows: std::array::from_fn(|_| BattleDamageSlot::default()),
            status_icons: std::array::from_fn(|_| None),
            volty_parameter: BattleVoltyParameter::default(),
            volty_damage: None,
            retiring_volty_damage: Vec::new(),
            colour_controllers: Default::default(),
            windows: Default::default(),
            screen_flash: Default::default(),
            fence: Default::default(),
            sync: 0.0,
        }
    }
}

impl BattlePresentation {
    pub fn set_sync(&mut self, sync: f32) -> io::Result<()> {
        if !sync.is_finite() || sync < 0.0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid battle presentation sync",
            ));
        }
        self.sync = sync;
        Ok(())
    }
    pub fn sync(&self) -> f32 {
        self.sync
    }
    pub fn set_battle_in(&mut self, kind: u32, display_size: [u16; 2]) -> io::Result<()> {
        if kind & 3 == 0 {
            let generation = self.generation.wrapping_add(1);
            let fade = BattleInFade::with_flags(generation, display_size, kind)?;
            self.generation = generation;
            self.battle_in = Some(fade);
        } else if let Some(fade) = self.battle_in.as_mut() {
            fade.release();
        }
        Ok(())
    }
    pub fn capture_ready(&mut self, id: u64) {
        if let Some(fade) = self.battle_in.as_mut() {
            fade.capture_ready(id);
        }
    }
    pub fn battle_in_frame(&self) -> Option<BattleInFrame> {
        self.battle_in.as_ref().and_then(BattleInFade::frame)
    }
    pub fn stop_battle_in(&mut self) {
        if let Some(fade) = self.battle_in.as_mut() {
            fade.stop();
        }
    }
    /// Native entry predicates test IsWorkingFade(1)&5 == 1, which is
    /// capture readiness; the held blur animation may still be advancing.
    pub fn battle_fade_at_hold(&self) -> bool {
        self.battle_in
            .as_ref()
            .is_some_and(|fade| fade.working() & 5 == 1)
    }
    pub fn cursors_running(&self) -> bool {
        self.cursors.as_ref().is_some_and(|cursors| {
            cursors
                .iter()
                .all(|cursor| cursor.state == TargetCursorState::Run)
        })
    }
    pub fn tactics_window_open(&self) -> bool {
        self.tactics_result == 1
    }
    pub fn tactics_list_open(&self) -> bool {
        self.tactics_result == 2 || self.analysis_result == 0
    }
    pub fn set_attack_lock(&mut self, target: Option<crate::actors::ActorId>, locked: bool) {
        if let Some(cursors) = self.cursors.as_mut() {
            cursors[1].target = target;
            cursors[1].locked = locked;
        }
    }
    pub fn attack_lock(&self) -> Option<crate::actors::ActorId> {
        self.cursors
            .as_ref()
            .and_then(|cursors| cursors[1].locked.then_some(cursors[1].target).flatten())
    }
    pub fn run_fade(&mut self, sync: f32, random: &mut EngineRandom) -> io::Result<()> {
        self.set_sync(sync)?;
        if let Some(fade) = self.battle_in.as_mut() {
            fade.run(sync, random)?;
        }
        Ok(())
    }
    pub fn conversation_fence_in(&mut self) {
        self.fence.request_in();
    }
    pub fn conversation_fence_out(&mut self, duration: f32) {
        self.fence.request_out(duration);
    }
    /// Global CPrimitiveAnimation::Run precedes the SceneAfter window bodies.
    /// StopWindowProcess pauses its manager, not these animation handles.
    pub fn run_primitives(&mut self, sync: f32) -> io::Result<()> {
        self.set_sync(sync)?;
        for hud in self.retiring_huds.iter_mut().chain(self.hud.iter_mut()) {
            hud.window.run(sync);
        }
        // Damage is a direct CPrimAnim owner: SetHalt3E4700 explicitly
        // changes each current handle's halt flags. Its body still captures
        // and projects existing children while the animation clock is frozen.
        if !self.windows.get(&0xe).is_some_and(|window| window.stopped) {
            for window in self
                .damage_windows
                .iter_mut()
                .filter_map(|slot| slot.live.as_mut())
            {
                window.window.run(sync);
            }
        }
        for icon in self.status_icons.iter_mut().flatten() {
            icon.window.run(sync);
        }
        for damage in self
            .retiring_volty_damage
            .iter_mut()
            .chain(self.volty_damage.iter_mut())
        {
            damage.window.run(sync);
        }
        if let Some(tactics) = self.tactics.as_mut() {
            tactics.run_primitives(sync);
        }
        if let Some(analysis) = self.analysis.as_mut() {
            analysis.run_primitives(sync);
        }
        if let Some(results) = self.results.as_mut() {
            results.run_primitives(sync);
        }
        self.fence.run_primitives(sync);
        Ok(())
    }
    pub fn retained_bytes(&self) -> usize {
        let analysis_bytes = self.analysis.as_ref().map_or(
            0,
            super::tactics_presentation::AnalysisWindowManager::retained_bytes,
        ) + self.analysis_pause.as_ref().map_or(
            0,
            crate::world::battle_tactics::TacticsPause::retained_bytes,
        );
        self.hud.as_ref().map_or(0, HeroHud::retained_bytes)
            + self.results.as_ref().map_or(
                0,
                super::results_presentation::ResultsWindowManager::retained_bytes,
            )
            + analysis_bytes
            + self.tactics.as_ref().map_or(
                0,
                super::tactics_presentation::TacticsWindowManager::retained_bytes,
            )
            + self.tactics_pause.as_ref().map_or(
                0,
                crate::world::battle_tactics::TacticsPause::retained_bytes,
            )
            + self.retiring_huds.capacity() * std::mem::size_of::<HeroHud>()
            + self
                .retiring_huds
                .iter()
                .map(HeroHud::retained_bytes)
                .sum::<usize>()
            + self.fence.retained_bytes()
            + self.windows.len() * std::mem::size_of::<(u16, BattleWindow)>()
            + self.colour_controllers.len()
                * std::mem::size_of::<(crate::actors::ActorId, BattleColourController)>()
            + self
                .damage_windows
                .iter()
                .map(|slot| {
                    slot.live
                        .as_ref()
                        .map_or(0, |window| window.window.retained_bytes())
                })
                .sum::<usize>()
            + self
                .status_icons
                .iter()
                .flatten()
                .map(|icon| icon.window.retained_bytes())
                .sum::<usize>()
            + self
                .volty_damage
                .as_ref()
                .map_or(0, |damage| damage.window.retained_bytes())
            + self.retiring_volty_damage.capacity() * std::mem::size_of::<BattleVoltyDamage>()
            + self
                .retiring_volty_damage
                .iter()
                .map(|damage| damage.window.retained_bytes())
                .sum::<usize>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.generation as u32);
        fold((self.generation >> 32) as u32);
        fold(u32::from(self.battle_in.is_some()));
        if let Some(fade) = &self.battle_in {
            fade.fold_digest(fold);
        }
        fold(self.tactics_result as u32);
        fold(u32::from(self.tactics.is_some()));
        if let Some(tactics) = &self.tactics {
            tactics.fold_digest(fold);
        }
        fold(u32::from(self.tactics_pause.is_some()));
        if let Some(pause) = &self.tactics_pause {
            pause.fold_digest(fold);
        }
        fold(self.analysis_result as u32);
        fold(u32::from(self.results.is_some()));
        if let Some(results) = &self.results {
            results.fold_digest(fold);
        }
        fold(u32::from(self.countdown.is_some()));
        if let Some(countdown) = &self.countdown {
            countdown.fold_digest(fold);
        }
        fold(u32::from(self.analysis.is_some()));
        if let Some(analysis) = &self.analysis {
            analysis.fold_digest(fold);
        }
        fold(u32::from(self.analysis_pause.is_some()));
        if let Some(pause) = &self.analysis_pause {
            pause.fold_digest(fold);
        }
        fold(u32::from(self.cursors.is_some()));
        if let Some(cursors) = &self.cursors {
            for cursor in cursors {
                cursor.fold_digest(fold);
            }
        }
        fold(self.sync.to_bits());
        self.hud_meters.fold_digest(fold);
        fold(u32::from(self.hud.is_some()));
        if let Some(hud) = &self.hud {
            hud.fold_digest(fold);
        }
        fold(self.retiring_huds.len() as u32);
        for hud in &self.retiring_huds {
            hud.fold_digest(fold);
        }
        fold(self.windows.len() as u32);
        for (&number, window) in &self.windows {
            fold(u32::from(number));
            window.fold_digest(fold);
        }
        self.screen_flash.fold_digest(fold);
        for slot in &self.damage_windows {
            slot.fold_digest(fold);
        }
        for icon in &self.status_icons {
            fold(u32::from(icon.is_some()));
            if let Some(icon) = icon {
                icon.fold_digest(fold);
            }
        }
        fold(u32::from(self.volty_parameter.amount));
        fold(u32::from(self.volty_parameter.style));
        fold(u32::from(self.volty_damage.is_some()));
        if let Some(damage) = &self.volty_damage {
            damage.fold_digest(fold);
        }
        fold(self.retiring_volty_damage.len() as u32);
        for damage in &self.retiring_volty_damage {
            damage.fold_digest(fold);
        }
        fold(self.colour_controllers.len() as u32);
        for (id, controller) in &self.colour_controllers {
            fold(u32::from(id.index));
            fold(id.generation);
            controller.fold_digest(fold);
        }
        self.fence.fold_digest(fold);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum TargetCursorState {
    Create,
    Load,
    Run,
}

/// CBtlTargetCursor's flags are inverted: hidden=true is native +14/+15=1.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TargetCursor {
    pub number: u32,
    pub actor: Option<crate::actors::ActorId>,
    pub state: TargetCursorState,
    pub hidden: bool,
    pub model_hidden: bool,
    pub locked: bool,
    pub target: Option<crate::actors::ActorId>,
}
impl TargetCursor {
    pub fn new(number: u32) -> Self {
        Self {
            number,
            actor: None,
            state: TargetCursorState::Create,
            hidden: true,
            model_hidden: false,
            locked: false,
            target: None,
        }
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.number);
        fold(self.state as u32);
        fold(u32::from(self.hidden));
        fold(u32::from(self.model_hidden));
        fold(u32::from(self.locked));
        for id in [self.actor, self.target] {
            fold(u32::from(id.is_some()));
            if let Some(id) = id {
                fold(u32::from(id.index));
                fold(id.generation);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BattleWindow {
    pub shown: bool,
    pub stopped: bool,
    pub framing: i8,
    pub result: i32,
    /// Readiness param+4 bit2; only a subclass that writes it may set it.
    pub native_busy: bool,
}
impl BattleWindow {
    pub fn status(&self) -> i32 {
        i32::from(self.shown) | (i32::from(self.stopped) << 1) | (i32::from(self.native_busy) << 2)
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.status() as u32);
        fold(self.framing as u32);
        fold(self.result as u32);
    }
}

/// CBattleMain::RunScreenFlash USA3CEBA0. A blocked request is consumed.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ScreenFlash {
    pub color: u32,
    pub duration: f32,
    pub timer: f32,
    pub requested: bool,
}
impl Default for ScreenFlash {
    fn default() -> Self {
        Self {
            color: 0x80ff_ffff,
            duration: 0.0,
            timer: 0.0,
            requested: false,
        }
    }
}
impl ScreenFlash {
    pub fn request(&mut self, color: u32, duration: f32) -> io::Result<()> {
        self.request_with_cooldown(color, duration, duration)
    }
    pub fn request_with_cooldown(
        &mut self,
        color: u32,
        duration: f32,
        cooldown: f32,
    ) -> io::Result<()> {
        if !duration.is_finite() || !cooldown.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "nonfinite screen flash duration",
            ));
        }
        self.color = color;
        self.duration = duration;
        self.timer = cooldown;
        self.requested = true;
        Ok(())
    }
    pub fn run(&mut self, sync: f32, fade0_working: u8) -> Option<(u32, f32)> {
        self.timer -= sync;
        if !self.requested {
            return None;
        }
        self.requested = false;
        (fade0_working == 0).then_some((self.color, self.duration))
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.color);
        fold(self.duration.to_bits());
        fold(self.timer.to_bits());
        fold(u32::from(self.requested));
    }
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct PafTrack {
    id: u16,
    #[serde_as(as = "crate::snapshot::Shared")]
    source: Arc<Paf>,
    clock: f32,
    next: Option<usize>,
    backwards: bool,
    finished: bool,
    /// CPafSeqInfo+20 -> CPrimAnim_Base+34; None is native -1.
    remaining_repeats: Option<u32>,
}
impl PafTrack {
    fn new(id: u16, source: Arc<Paf>, remaining_repeats: Option<u32>) -> Self {
        let backwards = source.attribute & 0x2000 != 0;
        Self {
            id,
            source,
            clock: 0.0,
            next: Some(0),
            backwards,
            finished: false,
            remaining_repeats,
        }
    }
}

/// Battle CCampWindow primitive pool; warning tracks may restart/pingpong.
/// Slots and boundary sampling match CPrimAnim_Seq/BaseRun, and Play executes
/// the first Run immediately. Sixteen native handles bound concurrent tracks.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BattlePafWindow {
    pool: paf::Sequence,
    tracks: Vec<PafTrack>,
}
impl BattlePafWindow {
    pub fn new(layout: Arc<Paf>, sync: f32) -> Self {
        Self::from_sequence(0x50, layout, sync)
    }
    pub fn from_sequence(member: u16, layout: Arc<Paf>, sync: f32) -> Self {
        Self::from_sequence_at(member, layout, sync, [0; 2])
    }
    /// Direct damage windows set CPafSeqInfo+20=0 (USA3E4D40), even
    /// when the authored PAF requests restart. CCampWindow uses -1.
    pub fn from_sequence_once(member: u16, layout: Arc<Paf>, sync: f32) -> Self {
        Self::from_sequence_with_repeats(member, layout, sync, [0; 2], false, Some(0))
    }
    /// Initial authored records receive the window's construction offset.
    pub fn from_sequence_at(member: u16, layout: Arc<Paf>, sync: f32, offset: [i16; 2]) -> Self {
        Self::from_sequence_at_wide(member, layout, sync, offset, false)
    }
    /// CCampWindow::Setup32119C seeds the native wide primitive bit before
    /// Play samples its first layout records. Authored masks can override it.
    pub fn from_sequence_at_wide(
        member: u16,
        layout: Arc<Paf>,
        sync: f32,
        offset: [i16; 2],
        wide: bool,
    ) -> Self {
        Self::from_sequence_with_repeats(member, layout, sync, offset, wide, None)
    }
    fn from_sequence_with_repeats(
        member: u16,
        layout: Arc<Paf>,
        sync: f32,
        offset: [i16; 2],
        wide: bool,
        remaining_repeats: Option<u32>,
    ) -> Self {
        let mut result = Self::seeded(layout.primitive_count, offset, wide);
        result.play_with_repeats(member, layout, sync, remaining_repeats);
        result
    }
    fn seeded(primitive_count: u16, offset: [i16; 2], wide: bool) -> Self {
        let mut result = Self {
            pool: paf::Sequence {
                clock: 0.0,
                offset,
                primitives: vec![paf::Primitive::default(); usize::from(primitive_count)],
                scratch_records: 0,
            },
            tracks: Vec::new(),
        };
        // CSprite::Init2C7230 / CSpriteGX::Init2C6DE0 start hidden.
        // CCampWindow layout masks preserve that bit unless an authored
        // record or populated object owner explicitly unhides the sprite.
        for primitive in &mut result.pool.primitives {
            primitive.masked_word = 0x8000_0000;
            primitive.attribute_mask = 0x8000_0000;
            primitive.masked_word_written = true;
            if wide {
                primitive.masked_word |= 0x0800_0000;
                primitive.attribute_mask |= 0x0800_0000;
            }
        }
        result
    }
    /// The sequence offset later absolute records receive (CPafSeqInfo+2C).
    pub fn offset(&self) -> [i16; 2] {
        self.pool.offset
    }
    /// Port-only display renewal: the host can switch the aspect mid-battle,
    /// retail only in Camp Config. This re-derives in place what creation read
    /// from the mode: Setup32119C's sprite bit 27, rewritten as
    /// CConfigSettingWindowBase::Renewal 419B88..C08 does, and the GetPafAlias
    /// part of the sequence offset (Setup321210..258). Only placed sprites
    /// move, so the pool matches one created in the new mode; handles keep
    /// their sources and clocks.
    pub fn renew_display(&mut self, wide: bool, offset: [i16; 2]) {
        let delta = std::array::from_fn::<_, 2, _>(|lane| {
            offset[lane].wrapping_sub(self.pool.offset[lane])
        });
        for primitive in &mut self.pool.primitives {
            if wide {
                primitive.masked_word |= paf::ATTRIBUTE_WIDE_SCALE;
                primitive.attribute_mask |= paf::ATTRIBUTE_WIDE_SCALE;
            } else {
                // A 4:3 Setup leaves bit 27 to the draw seed (zero).
                primitive.masked_word &= !paf::ATTRIBUTE_WIDE_SCALE;
                primitive.attribute_mask &= !paf::ATTRIBUTE_WIDE_SCALE;
            }
            if let Some(position) = primitive.position.as_mut() {
                for lane in 0..2 {
                    position[lane] = position[lane].wrapping_add(delta[lane]);
                }
            }
        }
        self.pool.offset = offset;
    }
    /// Port-only renewal for a window whose creation member follows the mode
    /// (FenceIn 2ED1D0..24C plays member 6 over 5). Like Config's Renewal
    /// 418920 (ClearObjects, then Init), the pool is rebuilt from `layout`,
    /// but each live handle keeps its clock: it is replayed up to that clock,
    /// and a creation handle that already finished is settled to its end.
    pub fn renew_layout(&mut self, member: u16, layout: Arc<Paf>, offset: [i16; 2], wide: bool) {
        let tracks = std::mem::take(&mut self.tracks);
        let mut renewed = Self::seeded(layout.primitive_count, offset, wide);
        if !tracks.iter().any(|track| track.id == member) {
            let mut track = PafTrack::new(member, layout.clone(), None);
            let sync = f32::from(layout.duration) + 1.0;
            // A dropped handle stopped (BaseRun309A30); its blocks all ran.
            for _ in 0..64 {
                if !Self::run_track(&mut renewed.pool, &mut track, sync) {
                    break;
                }
            }
        }
        for mut track in tracks {
            if track.id == member {
                track.source = layout.clone();
            }
            track.next = if track.backwards {
                track.source.blocks.len().checked_sub(1)
            } else {
                Some(0)
            };
            Self::apply_blocks(&mut renewed.pool, &mut track);
            renewed.tracks.push(track);
        }
        *self = renewed;
    }
    pub fn pose(&self) -> Paf {
        self.pool.snapshot()
    }
    pub fn primitives(&self) -> &[paf::Primitive] {
        &self.pool.primitives
    }
    pub fn primitive_mut(&mut self, index: usize) -> Option<&mut paf::Primitive> {
        self.pool.primitives.get_mut(index)
    }
    /// CPrimAnim_Seq::SetOffset (USA3081E0) updates every existing primitive
    /// by the signed-short delta and retains the new offset for later records.
    pub fn set_offset(&mut self, offset: [i16; 2]) {
        let delta = std::array::from_fn::<_, 2, _>(|lane| {
            offset[lane].wrapping_sub(self.pool.offset[lane])
        });
        for primitive in &mut self.pool.primitives {
            let mut position = primitive.position.unwrap_or([0; 2]);
            for lane in 0..2 {
                position[lane] = position[lane].wrapping_add(delta[lane]);
            }
            primitive.position = Some(position);
        }
        self.pool.offset = offset;
    }
    /// CCampWindow may reset the offset for subsequent animation records
    /// without translating primitives already placed by its layout source.
    pub fn set_source_offset(&mut self, offset: [i16; 2]) {
        self.pool.offset = offset;
    }
    pub fn idle(&self) -> bool {
        self.tracks.is_empty()
    }
    pub fn contains(&self, id: u16) -> bool {
        self.tracks.iter().any(|track| track.id == id)
    }
    pub fn stop(&mut self, id: u16) {
        self.tracks.retain(|track| track.id != id);
    }
    pub fn stop_all(&mut self) {
        self.tracks.clear();
    }
    pub fn play(&mut self, id: u16, source: Arc<Paf>, sync: f32) -> bool {
        self.play_with_repeats(id, source, sync, None)
    }
    fn play_with_repeats(
        &mut self,
        id: u16,
        source: Arc<Paf>,
        sync: f32,
        remaining_repeats: Option<u32>,
    ) -> bool {
        if self.tracks.len() >= 16 {
            return false;
        }
        let mut track = PafTrack::new(id, source, remaining_repeats);
        Self::run_track(&mut self.pool, &mut track, sync);
        self.tracks.push(track);
        true
    }
    pub fn run(&mut self, sync: f32) {
        self.tracks
            .retain_mut(|track| Self::run_track(&mut self.pool, track, sync));
    }
    fn apply_blocks(pool: &mut paf::Sequence, track: &mut PafTrack) {
        while let Some(index) = track.next {
            let Some(block) = track.source.blocks.get(index) else {
                track.next = None;
                break;
            };
            if (!track.backwards && track.clock < f32::from(block.timestamp))
                || (track.backwards && track.clock > f32::from(block.timestamp))
            {
                break;
            }
            for record in &block.records {
                if let Some(primitive) = pool.primitives.get_mut(usize::from(record.primitive)) {
                    for command in &record.commands {
                        paf::apply_command(primitive, command, pool.offset);
                    }
                } else {
                    pool.scratch_records += 1;
                }
            }
            track.next = if track.backwards {
                index.checked_sub(1)
            } else if index + 1 < track.source.blocks.len() {
                Some(index + 1)
            } else {
                None
            };
        }
    }
    fn run_track(pool: &mut paf::Sequence, track: &mut PafTrack, sync: f32) -> bool {
        Self::apply_blocks(pool, track);
        if track.finished {
            return false;
        }
        let duration = f32::from(track.source.duration);
        let next = track.clock + if track.backwards { -sync } else { sync };
        if next < duration && next > 0.0 {
            track.clock = next;
            return true;
        }
        // BaseRun309A30..64 consumes the per-handle count before the
        // authored loop mode. Count zero clears both loop bits at the end.
        let mode = if track.remaining_repeats == Some(0) {
            paf::LoopMode::Stop
        } else {
            if let Some(remaining) = &mut track.remaining_repeats {
                *remaining -= 1;
            }
            paf::LoopMode::from_flags((track.source.attribute >> 8) as u8)
        };
        match mode {
            paf::LoopMode::Stop => {
                track.clock = if track.backwards { 0.0 } else { duration };
                track.finished = true;
            }
            paf::LoopMode::Hold => track.clock = next,
            mode => {
                let reverse = track.backwards;
                track.clock = if reverse { 0.0 } else { duration };
                if mode == paf::LoopMode::PingPong {
                    track.backwards = !reverse;
                }
                Self::apply_blocks(pool, track);
                track.clock = if mode == paf::LoopMode::Restart {
                    let remainder = if duration > 0.0 {
                        next.abs() % duration
                    } else {
                        0.0
                    };
                    if reverse {
                        duration - remainder
                    } else {
                        remainder
                    }
                } else if reverse {
                    -next
                } else {
                    duration - (next - duration)
                };
                track.next = if track.backwards {
                    track.source.blocks.len().checked_sub(1)
                } else {
                    Some(0)
                };
            }
        }
        true
    }
    pub fn retained_bytes(&self) -> usize {
        self.pool.primitives.capacity() * std::mem::size_of::<paf::Primitive>()
            + self.tracks.capacity() * std::mem::size_of::<PafTrack>()
            + self
                .tracks
                .iter()
                .map(|track| paf_heap(&track.source))
                .sum::<usize>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.pool.clock.to_bits());
        for offset in self.pool.offset {
            fold(offset as u16 as u32);
        }
        fold(self.pool.scratch_records as u32);
        fold(self.tracks.len() as u32);
        for track in &self.tracks {
            fold(u32::from(track.id));
            fold(track.clock.to_bits());
            fold(track.next.map_or(u32::MAX, |next| next as u32));
            fold(u32::from(track.backwards));
            fold(u32::from(track.finished));
            fold(track.remaining_repeats.unwrap_or(u32::MAX));
            fold_paf(&track.source, fold);
        }
        fold(self.pool.primitives.len() as u32);
        for primitive in &self.pool.primitives {
            fold_primitive(primitive, fold);
        }
    }
}

fn fold_primitive(p: &paf::Primitive, fold: &mut impl FnMut(u32)) {
    fold(p.masked_word);
    fold(u32::from(p.masked_word_written));
    fold(p.attribute_mask);
    for present in [
        p.depth.is_some(),
        p.position.is_some(),
        p.source_uv.is_some(),
        p.origin.is_some(),
        p.size.is_some(),
        p.scale.is_some(),
        p.colours.is_some(),
        p.texture_page.is_some(),
        p.angle.is_some(),
        p.byte_pair.is_some(),
        p.bit_pair.is_some(),
    ] {
        fold(u32::from(present));
    }
    fold(p.depth.unwrap_or(0));
    for value in p.position.unwrap_or([0, 0]) {
        fold(value as u16 as u32);
    }
    for pair in [p.source_uv, p.origin, p.size] {
        for value in pair.unwrap_or([0, 0]) {
            fold(u32::from(value));
        }
    }
    for value in p.scale.unwrap_or([1.0, 1.0]) {
        fold(value.to_bits());
    }
    for value in p.colours.unwrap_or([0x8080_8080; 4]) {
        fold(value);
    }
    fold(p.texture_page.unwrap_or(0));
    fold(p.angle.unwrap_or(0.0).to_bits());
    for pair in [p.byte_pair, p.bit_pair] {
        for value in pair.unwrap_or([0; 2]) {
            fold(u32::from(value));
        }
    }
}
fn fold_paf(paf: &Paf, fold: &mut impl FnMut(u32)) {
    fold(u32::from(paf.primitive_count));
    fold(u32::from(paf.duration));
    fold(u32::from(paf.attribute));
    fold(paf.blocks.len() as u32);
    for block in &paf.blocks {
        fold(u32::from(block.timestamp));
        fold(block.records.len() as u32);
        for record in &block.records {
            fold(u32::from(record.primitive));
            fold(record.mask);
            fold(record.commands.len() as u32);
            for command in &record.commands {
                fold(command.slot as u32);
                fold(match command.kind {
                    paf::CommandKind::Absolute => 0,
                    paf::CommandKind::Relative(value) => 1 + u32::from(value),
                });
                fold(command.operand.len() as u32);
                for bytes in command.operand.chunks(4) {
                    let mut word = [0; 4];
                    word[..bytes.len()].copy_from_slice(bytes);
                    fold(u32::from_le_bytes(word));
                }
            }
        }
    }
}
fn paf_heap(paf: &Paf) -> usize {
    paf.blocks.capacity() * std::mem::size_of::<paf::FrameBlock>()
        + paf
            .blocks
            .iter()
            .map(|block| {
                block.records.capacity() * std::mem::size_of::<paf::Record>()
                    + block
                        .records
                        .iter()
                        .map(|record| {
                            record.commands.capacity() * std::mem::size_of::<paf::Command>()
                                + record
                                    .commands
                                    .iter()
                                    .map(|command| command.operand.capacity())
                                    .sum::<usize>()
                        })
                        .sum::<usize>()
            })
            .sum::<usize>()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HeroHudData {
    pub hp: u32,
    pub hp_max: u32,
    pub volty: u32,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum HeroHudAnimation {
    Play(u16),
    Stop(u16),
}

/// CbtlChrStatusWindowManager owns the six values separately from the
/// CHeroStatusWindow. Closing and recreating the HUD does not reset trails.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct HeroHudMeters {
    pub hp: u32,
    pub hp_before: u32,
    pub hp_max: u32,
    pub volty: u32,
    pub volty_before: u32,
    pub volty_max: u32,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct HeroHudChanges {
    pub hp_damage: bool,
    pub volty_damage: bool,
}
impl HeroHudMeters {
    pub fn update(&mut self, hero: Option<HeroHudData>) -> HeroHudChanges {
        let mut changes = HeroHudChanges::default();
        let Some(hero) = hero else {
            self.hp_before = self.hp;
            self.hp = 0;
            changes.hp_damage = self.hp_before != 0;
            return changes;
        };
        self.hp_max = hero.hp_max;
        self.volty_max = 100;
        if hero.hp != self.hp {
            changes.hp_damage = hero.hp < self.hp;
            self.hp_before = self.hp;
            self.hp = hero.hp;
        }
        if hero.volty != self.volty {
            changes.volty_damage = hero.volty < self.volty;
            self.volty_before = self.volty;
            self.volty = hero.volty;
        }
        changes
    }
    fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for value in [
            self.hp,
            self.hp_before,
            self.hp_max,
            self.volty,
            self.volty_before,
            self.volty_max,
        ] {
            fold(value);
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HeroHud {
    pub window: BattlePafWindow,
    pub hp: u32,
    pub hp_before: u32,
    pub hp_max: u32,
    pub volty: u32,
    pub volty_before: u32,
    pub volty_max: u32,
    pub hp_warning: bool,
    pub volty_warning: bool,
    pub volty_full: bool,
    pub visible: bool,
    pub exit_requested: bool,
    pub exiting: bool,
    /// SetGauge caches the first nonzero sprite width before inspecting the
    /// value; later PAF width writes do not reset that original width.
    pub gauge_widths: [Option<u16>; 4],
    original_colors: [Option<[u32; 4]>; 4],
}
impl HeroHud {
    pub fn new(layout: Arc<Paf>, sync: f32) -> Self {
        Self::new_at(layout, sync, [0; 2])
    }
    /// CCampWindow::Setup installs the chosen layout's alias offset before
    /// its first sequence Run; all subsequent HUD tracks retain that offset.
    pub fn new_at(layout: Arc<Paf>, sync: f32, offset: [i16; 2]) -> Self {
        Self::new_at_wide(layout, sync, offset, false)
    }
    pub fn new_at_wide(layout: Arc<Paf>, sync: f32, offset: [i16; 2], wide: bool) -> Self {
        let window = BattlePafWindow::from_sequence_at_wide(0x50, layout, sync, offset, wide);
        let original_colors =
            [2, 15, 5, 1].map(|index| window.primitives().get(index).and_then(|p| p.colours));
        Self {
            window,
            hp: 0,
            hp_before: 0,
            hp_max: 0,
            volty: 0,
            volty_before: 0,
            volty_max: 100,
            hp_warning: false,
            volty_warning: false,
            volty_full: false,
            visible: true,
            exit_requested: false,
            exiting: false,
            gauge_widths: [None; 4],
            original_colors,
        }
    }
    /// CHeroStatusWindow::Init captures these colours after its entry
    /// sequence and first Update, before any warning animation starts.
    pub fn capture_original_colors(&mut self) {
        self.original_colors =
            [2, 15, 5, 1].map(|index| self.window.primitives().get(index).and_then(|p| p.colours));
    }
    pub fn update(&mut self, hero: Option<HeroHudData>) -> Vec<HeroHudAnimation> {
        let mut meters = HeroHudMeters {
            hp: self.hp,
            hp_before: self.hp_before,
            hp_max: self.hp_max,
            volty: self.volty,
            volty_before: self.volty_before,
            volty_max: self.volty_max,
        };
        let changes = meters.update(hero);
        self.apply_meter_update(meters, hero, changes)
    }
    pub fn copy_meters(&mut self, meters: HeroHudMeters) {
        self.hp = meters.hp;
        self.hp_before = meters.hp_before;
        self.hp_max = meters.hp_max;
        self.volty = meters.volty;
        self.volty_before = meters.volty_before;
        self.volty_max = meters.volty_max;
    }
    pub fn apply_meter_update(
        &mut self,
        meters: HeroHudMeters,
        hero: Option<HeroHudData>,
        changes: HeroHudChanges,
    ) -> Vec<HeroHudAnimation> {
        let mut out = Vec::with_capacity(5);
        self.copy_meters(meters);
        if changes.hp_damage {
            out.push(HeroHudAnimation::Play(0x56));
        }
        let Some(hero) = hero else {
            return out;
        };
        self.warning(
            0xf2,
            native_unsigned_float(hero.hp) / native_unsigned_float(hero.hp_max)
                < f32::from_bits(0x3e99_999a),
            &mut out,
        );
        if changes.volty_damage {
            out.push(HeroHudAnimation::Play(0x58));
        }
        self.warning(0xe2, (hero.volty as i32) < 10, &mut out);
        self.warning(0xe4, hero.volty == 100, &mut out);
        out
    }
    fn warning(&mut self, id: u16, enabled: bool, out: &mut Vec<HeroHudAnimation>) {
        let flag = match id {
            0xf2 => &mut self.hp_warning,
            0xe2 => &mut self.volty_warning,
            _ => &mut self.volty_full,
        };
        if *flag == enabled {
            return;
        }
        *flag = enabled;
        out.push(if enabled {
            HeroHudAnimation::Play(id)
        } else {
            HeroHudAnimation::Stop(id)
        });
        if !enabled {
            for (object, color) in match id {
                0xf2 => vec![(1, self.original_colors[3]), (5, self.original_colors[2])],
                0xe2 => vec![(2, self.original_colors[0]), (13, self.original_colors[0])],
                _ => vec![
                    (15, self.original_colors[1]),
                    (2, self.original_colors[0]),
                    (13, self.original_colors[0]),
                ],
            } {
                if let Some(primitive) = self.window.primitive_mut(object) {
                    primitive.colours = color;
                }
            }
        }
        if id == 0xe4 {
            for object in [15, 16] {
                if let Some(primitive) = self.window.primitive_mut(object) {
                    primitive.attribute_mask |= 0x8000_0000;
                    if enabled && object == 16 {
                        primitive.masked_word &= !0x8000_0000;
                    } else {
                        primitive.masked_word |= 0x8000_0000;
                    }
                }
            }
        }
    }
    pub fn frame(&self) -> Option<BattleHudFrame> {
        self.visible.then(|| BattleHudFrame {
            pose: Arc::new(self.window.pose()),
            hp: self.hp,
            hp_before: self.hp_before,
            hp_max: self.hp_max,
            volty: self.volty,
            volty_before: self.volty_before,
            volty_max: self.volty_max,
            hp_warning: self.hp_warning,
            volty_warning: self.volty_warning,
            volty_full: self.volty_full,
            gauge_widths: self.gauge_widths,
        })
    }
    pub fn update_gauge_widths(&mut self) -> io::Result<()> {
        for (index, value) in [self.hp, self.volty, self.hp_before, self.volty_before]
            .into_iter()
            .enumerate()
        {
            let Some(primitive) = self.window.primitive_mut(index + 5) else {
                continue;
            };
            // USA321B84..BA0 captures width even for a zero gauge. A zero
            // source width returns before the visibility/value branches.
            if self.gauge_widths[index].is_none_or(|width| width == 0) {
                self.gauge_widths[index] = primitive.size.map(|size| size[0]);
            }
            let width = self.gauge_widths[index].unwrap_or(0);
            if width == 0 {
                continue;
            }
            if value == 0 {
                primitive.masked_word |= 0x8000_0000;
            } else {
                let maximum = if index & 1 == 0 {
                    self.hp_max
                } else {
                    self.volty_max
                };
                let pixels = f32::from(width)
                    * (native_unsigned_float(value) / native_unsigned_float(maximum));
                if !pixels.is_finite() || !(0.0..2_147_483_648.0).contains(&pixels) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "battle gauge has an unqualified native width conversion",
                    ));
                }
                // USA321C50..C90 writes the wrapping u16 width and unhides
                // the actual sprite before copying it into the gauge object.
                let height = primitive.size.map_or(0, |size| size[1]);
                primitive.size = Some([(pixels as i32) as u16, height]);
                primitive.masked_word &= !0x8000_0000;
            }
            primitive.attribute_mask |= 0x8000_0000;
            primitive.masked_word_written = true;
        }
        Ok(())
    }
    pub fn retained_bytes(&self) -> usize {
        self.window.retained_bytes()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for value in [
            self.hp,
            self.hp_before,
            self.hp_max,
            self.volty,
            self.volty_before,
            self.volty_max,
            u32::from(self.hp_warning),
            u32::from(self.volty_warning),
            u32::from(self.volty_full),
            u32::from(self.visible),
            u32::from(self.exit_requested),
            u32::from(self.exiting),
        ] {
            fold(value);
        }
        for color in self.original_colors {
            fold(u32::from(color.is_some()));
            for value in color.unwrap_or([0; 4]) {
                fold(value);
            }
        }
        self.window.fold_digest(fold);
        for width in self.gauge_widths {
            fold(u32::from(width.is_some()));
            fold(u32::from(width.unwrap_or(0)));
        }
    }
}
fn native_unsigned_float(value: u32) -> f32 {
    if value & 0x8000_0000 == 0 {
        value as f32
    } else {
        (((value >> 1) | (value & 1)) as f32) * 2.0
    }
}

/// Hero CAMPWINDAT custom objects are 6..9 gauges,10/11 HP pair digits4,
/// 12/13 Volty digits3 (hidden exactly at100). Objects use one-based ids.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BattleHudFrame {
    #[serde_as(as = "crate::snapshot::Shared")]
    pub pose: Arc<Paf>,
    pub hp: u32,
    pub hp_before: u32,
    pub hp_max: u32,
    pub volty: u32,
    pub volty_before: u32,
    pub volty_max: u32,
    pub hp_warning: bool,
    pub volty_warning: bool,
    pub volty_full: bool,
    pub gauge_widths: [Option<u16>; 4],
}

/// CBtlCharaColorRateController USA3938A0: death(0), damage flash(1),
/// rebirth(2). Pending modes have lower priority than an active lower index.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BattleColourController {
    pub modes: [u8; 3],
    pub stage: u8,
    pub timer: f32,
}
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum BattleColourCommand {
    Colour {
        to: [f32; 3],
        duration: f32,
    },
    Transparent {
        from: Option<f32>,
        to: f32,
        duration: f32,
    },
}
pub trait BattleColourHost {
    fn play(&mut self, command: BattleColourCommand) -> io::Result<()>;
    /// Native queries index1 RGB and alpha with mask0x000F00FF.
    fn working(&mut self) -> io::Result<bool>;
}
impl BattleColourController {
    pub fn start(&mut self, mode: u8) -> io::Result<()> {
        if mode >= 3 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid native battle colour mode",
            ));
        }
        if let Some(active) = self.modes.iter().position(|state| *state == 2)
            && usize::from(mode) < active
        {
            self.modes[active] = 1;
        }
        if self.modes[usize::from(mode)] == 0 {
            self.modes[usize::from(mode)] = 1;
        }
        Ok(())
    }
    pub fn mode_working(&self, mode: u8) -> bool {
        self.modes
            .get(usize::from(mode))
            .is_some_and(|state| *state != 0)
    }
    pub fn run(&mut self, sync: f32, host: &mut impl BattleColourHost) -> io::Result<()> {
        if !sync.is_finite() || sync < 0.0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid colour controller sync",
            ));
        }
        let mode = self.modes.iter().position(|state| *state == 2).or_else(|| {
            let pending = self.modes.iter().position(|state| *state == 1)?;
            self.modes[pending] = 2;
            self.stage = 0;
            Some(pending)
        });
        let Some(mode) = mode else { return Ok(()) };
        match mode {
            0 | 2 => {
                if self.stage == 0 {
                    host.play(BattleColourCommand::Transparent {
                        from: if mode == 2 { Some(0.0) } else { None },
                        to: if mode == 2 { 1.0 } else { 0.0 },
                        duration: 30.0,
                    })?;
                    if mode == 0 {
                        host.play(BattleColourCommand::Colour {
                            to: [0.0; 3],
                            duration: 30.0,
                        })?;
                    }
                    self.stage = 1;
                }
                if self.stage == 1 && !host.working()? {
                    self.modes[mode] = 0;
                }
            }
            1 => {
                if self.stage == 0 {
                    host.play(BattleColourCommand::Colour {
                        to: [2.0; 3],
                        duration: 5.0,
                    })?;
                    self.stage = 1;
                }
                if matches!(self.stage, 2 | 4 | 6) {
                    let next = self.timer - sync;
                    if next > 0.0 {
                        self.timer = next;
                        return Ok(());
                    }
                    self.stage += 1;
                    host.play(BattleColourCommand::Colour {
                        to: [if self.stage == 5 { 2.0 } else { 1.0 }; 3],
                        duration: 5.0,
                    })?;
                }
                if matches!(self.stage, 1 | 3 | 5 | 7) && !host.working()? {
                    if self.stage == 7 {
                        self.modes[mode] = 0;
                    } else {
                        self.stage += 1;
                        self.timer = if self.stage == 4 { 2.0 } else { 4.0 };
                    }
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        for mode in self.modes {
            fold(u32::from(mode));
        }
        fold(u32::from(self.stage));
        fold(self.timer.to_bits());
    }
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ConversationFence {
    pub requested: bool,
    pub remaining: Option<f32>,
    pub duration: f32,
    curve_clock: f32,
    pub window: Option<BattlePafWindow>,
    exit_colors: Vec<Option<[u32; 4]>>,
}
impl ConversationFence {
    pub fn request_in(&mut self) {
        if self.window.is_some() && self.remaining.is_some() {
            self.window = None;
            self.exit_colors.clear();
        }
        self.requested = true;
        self.remaining = None;
        self.duration = 0.0;
        self.curve_clock = 0.0;
    }
    pub fn request_out(&mut self, duration: f32) {
        if !self.requested && self.window.is_none() {
            return;
        }
        if duration == 0.0 {
            self.requested = false;
            self.window = None;
            self.remaining = None;
            self.exit_colors.clear();
            return;
        }
        if self.remaining.is_none() {
            self.duration = duration;
            self.curve_clock = 0.0;
            self.remaining = Some(duration);
            self.exit_colors = self.window.as_ref().map_or_else(Vec::new, |window| {
                window.primitives().iter().map(|p| p.colours).collect()
            });
        }
    }
    pub fn run(&mut self, sync: f32) {
        self.run_primitives(sync);
        self.run_window(sync);
    }
    pub fn run_primitives(&mut self, sync: f32) {
        if let Some(window) = self.window.as_mut() {
            window.run(sync);
        }
        if self.remaining.is_some() {
            self.apply_exit_alpha();
            self.curve_clock += sync;
        }
    }
    fn apply_exit_alpha(&mut self) {
        // SetParamSPRTG 309740 selects Hermite for bit1000, with
        // null (zero) tangents at both keys (1D2EF0). Coefficients
        // and cvt.w(value+0.5) retain the native operation order.
        let phase = (self.curve_clock / self.duration).clamp(0.0, 1.0);
        let first = ((phase - 1.0) * (phase - 1.0)) * (1.0 + 2.0 * phase);
        let second = (phase * phase) * (3.0 - 2.0 * phase);
        if let Some(window) = self.window.as_mut() {
            for (index, colors) in self.exit_colors.iter().enumerate() {
                if let (Some(colors), Some(primitive)) = (colors, window.primitive_mut(index)) {
                    primitive.colours = Some(colors.map(|color| {
                        let start = (color >> 24) as f32;
                        let value = first * start + second * (start - 128.0);
                        let alpha = ((value + 0.5).trunc() as i32).clamp(0, 255) as u32;
                        (color & 0xff_ffff) | (alpha << 24)
                    }));
                }
            }
        }
    }
    /// Port-only display renewal of a live fence. FenceIn 2ED1D0..24C reads
    /// bit 1 only to play member 6 over 5; it seeds no bit 27 and no alias.
    /// An absent member leaves no window, as FenceIn then creates none.
    pub fn renew_window(&mut self, layout: Option<Arc<Paf>>) {
        if self.window.is_none() {
            return;
        }
        let Some(layout) = layout.filter(|paf| paf.primitive_count != 0) else {
            self.window = None;
            self.exit_colors.clear();
            return;
        };
        let Some(window) = self.window.as_mut() else {
            return;
        };
        window.renew_layout(0x50, layout, [0; 2], false);
        if self.remaining.is_some() {
            // FenceOut's fade keeps the colours its sprites had at the
            // request; those are now the rebuilt member's.
            self.exit_colors = window.primitives().iter().map(|p| p.colours).collect();
            self.apply_exit_alpha();
        }
    }
    /// CTalkPrimitiveControl::Process2ECD70 decrements the fence expiry
    /// separately, after the global primitive animation stage.
    pub fn run_window(&mut self, sync: f32) {
        if let Some(remaining) = self.remaining.as_mut() {
            if *remaining < 0.0 {
                return;
            }
            *remaining -= sync;
            if *remaining <= 0.0 {
                self.requested = false;
                self.window = None;
                self.remaining = None;
                self.exit_colors.clear();
            }
        }
    }
    pub fn retained_bytes(&self) -> usize {
        self.window
            .as_ref()
            .map_or(0, BattlePafWindow::retained_bytes)
            + self.exit_colors.capacity() * std::mem::size_of::<Option<[u32; 4]>>()
    }
    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.requested));
        fold(u32::from(self.remaining.is_some()));
        fold(self.remaining.unwrap_or(0.0).to_bits());
        fold(self.duration.to_bits());
        fold(self.curve_clock.to_bits());
        fold(u32::from(self.window.is_some()));
        if let Some(window) = &self.window {
            window.fold_digest(fold);
        }
        fold(self.exit_colors.len() as u32);
        for colors in &self.exit_colors {
            fold(u32::from(colors.is_some()));
            for color in colors.unwrap_or([0; 4]) {
                fold(color);
            }
        }
    }
}

/// A live source primitive sequence. Positions already contain native
/// sequence offsets; the renderer uses the prepared texture slot encoded by
/// each primitive. Visibility is the owning helper's rendering-enable bit.
#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BattlePrimitiveFrame {
    #[serde_as(as = "crate::snapshot::Shared")]
    pub pose: Arc<Paf>,
    pub visible: bool,
    /// Placed each Run at a world point through the retail battle lens
    /// (damage numbers, status icons) rather than by window layout, and
    /// hidden only by the owner's own test. Render-only: Fit to window draws
    /// these over the side areas too.
    #[serde(default)]
    pub world_anchored: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BattleDamageRequest {
    pub actor: crate::actors::ActorId,
    pub value: i32,
    pub style: u8,
    /// Parameter+14 is decremented first; creation requires a strict <0.
    pub delay: f32,
    /// CCharacterCapture+0C; negative means capture without expiry.
    pub capture_time: f32,
}
impl BattleDamageRequest {
    fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.actor.index));
        fold(self.actor.generation);
        fold(self.value as u32);
        fold(u32::from(self.style));
        fold(self.delay.to_bits());
        fold(self.capture_time.to_bits());
    }
}
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BattleDamageSlot {
    pub pending: Option<BattleDamageRequest>,
    pub live: Option<BattleDamageNumber>,
}
impl BattleDamageSlot {
    fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.pending.is_some()));
        if let Some(p) = &self.pending {
            p.fold_digest(fold)
        }
        fold(u32::from(self.live.is_some()));
        if let Some(live) = &self.live {
            live.fold_digest(fold)
        }
    }
}
/// CbtlWindowDmg SetData3E4C20 / Event_UpDate3E4A60. Numeric art is a
/// paired four-digit pool, while MISS uses the distinct authored member C.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BattleDamageNumber {
    pub request: BattleDamageRequest,
    pub window: BattlePafWindow,
    pub center_offset: f32,
    pub capture_remaining: f32,
    pub captured: [f32; 3],
    pub visible: bool,
}
impl BattleDamageNumber {
    pub fn new(mut request: BattleDamageRequest, source: Arc<Paf>, sync: f32) -> io::Result<Self> {
        if request.style > 4 || !request.delay.is_finite() || !request.capture_time.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid native battle damage parameter",
            ));
        }
        request.value = request.value.min(9999);
        let member = if request.value < 0 { 0xC } else { 0xA };
        let mut window = BattlePafWindow::from_sequence_once(member, source, sync);
        let mut count = 0;
        if request.value >= 0 {
            let mut remainder = request.value;
            let mut started = false;
            for (place, pair) in
                [1000, 100, 10, 1]
                    .into_iter()
                    .zip([[6, 7], [4, 5], [2, 3], [0, 1]])
            {
                let digit = remainder / place;
                remainder %= place;
                started |= digit != 0 || place == 1;
                if !started {
                    continue;
                }
                for (shadow, index) in pair.into_iter().enumerate() {
                    let primitive = window.primitive_mut(index).ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            "battle numeric PAF lacks its paired four-digit objects",
                        )
                    })?;
                    primitive.masked_word &= !0x8000_0000;
                    primitive.masked_word_written = true;
                    primitive.attribute_mask |= 0x8000_0000;
                    let width = primitive.size.map_or(0, |size| size[0]);
                    let mut uv = primitive.source_uv.unwrap_or([0; 2]);
                    uv[0] = uv[0].wrapping_add(width.wrapping_mul(digit as u16));
                    primitive.source_uv = Some(uv);
                    if shadow == 0 {
                        let color = [
                            0x8080_8080,
                            0x8023_46AF,
                            0x808C_8C8C,
                            0x8030_A28A,
                            0x80A2_8264,
                        ][usize::from(request.style)];
                        // SetData3E4DA4 allocates flat CSpriteG objects:
                        // SetColor(0)3E500C changes the single RGBA emitted
                        // by SetSprite310F58. Our quad carries four corners.
                        primitive.colours = Some([color; 4]);
                    }
                }
                count += 1;
            }
        }
        let first = window
            .primitives()
            .first()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "empty battle damage PAF"))?;
        let width = (f32::from(first.size.map_or(0, |size| size[0]))
            * first.scale.map_or(1.0, |scale| scale[0]))
        .trunc() as i32;
        let center_offset = if request.value < 0 {
            width >> 1
        } else {
            (width << 2) - (width >> 1) * count
        } as f32;
        Ok(Self {
            request,
            window,
            center_offset,
            capture_remaining: if request.capture_time < 0.0 {
                1.0
            } else {
                request.capture_time
            },
            captured: [0.0; 3],
            visible: true,
        })
    }
    /// Capture executes before projection and retains its last point after
    /// finite capture time expires. Missing hierarchy supplies identity+offset.
    pub fn capture(&mut self, point: Option<[f32; 3]>, sync: f32) {
        if self.capture_remaining <= 0.0 {
            return;
        }
        let point = point.unwrap_or([0.0; 3]);
        self.captured = [point[0], point[1] - 50.0, point[2]];
        if self.request.capture_time >= 0.0 {
            self.capture_remaining -= sync;
        }
    }
    pub fn project(&mut self, projected: [f32; 3], shown: bool) {
        let x = projected[0] - self.center_offset;
        let y = projected[1];
        self.visible = shown && projected[2] > 100.0 && x.abs() < 1024.0 && y.abs() < 1024.0;
        self.window
            .set_offset([x.trunc() as i32 as i16, y.trunc() as i32 as i16]);
    }
    pub fn frame(&self) -> BattlePrimitiveFrame {
        BattlePrimitiveFrame {
            pose: Arc::new(self.window.pose()),
            visible: self.visible,
            world_anchored: true,
        }
    }
    fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        self.request.fold_digest(fold);
        fold(self.center_offset.to_bits());
        fold(self.capture_remaining.to_bits());
        for v in self.captured {
            fold(v.to_bits())
        }
        fold(u32::from(self.visible));
        self.window.fold_digest(fold);
    }
}

/// CStatusIconWindow owns one authored A4 motion plus optional A8 wink.
/// SetType stops the wink, shows object(type+2), and preserves old objects
/// exactly as the native implementation does.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BattleStatusIcon {
    pub actor: crate::actors::ActorId,
    pub kind: u8,
    pub window: BattlePafWindow,
    pub visible: bool,
    pub blinking: bool,
    pub layout: u16,
}
impl BattleStatusIcon {
    pub fn new(
        actor: crate::actors::ActorId,
        kind: u8,
        layout: u16,
        source: Arc<Paf>,
        motion: Arc<Paf>,
        sync: f32,
    ) -> io::Result<Self> {
        Self::new_at(actor, kind, layout, source, motion, sync, [0; 2])
    }
    pub fn new_at(
        actor: crate::actors::ActorId,
        kind: u8,
        layout: u16,
        source: Arc<Paf>,
        motion: Arc<Paf>,
        sync: f32,
        offset: [i16; 2],
    ) -> io::Result<Self> {
        Self::new_at_wide(actor, kind, layout, source, motion, sync, offset, false)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn new_at_wide(
        actor: crate::actors::ActorId,
        kind: u8,
        layout: u16,
        source: Arc<Paf>,
        motion: Arc<Paf>,
        sync: f32,
        offset: [i16; 2],
        wide: bool,
    ) -> io::Result<Self> {
        let mut icon = Self {
            actor,
            kind,
            window: BattlePafWindow::from_sequence_at_wide(layout, source, sync, offset, wide),
            visible: true,
            blinking: false,
            layout,
        };
        icon.window.play(0xA4, motion, sync);
        icon.set_type(kind)?;
        Ok(icon)
    }
    pub fn set_type(&mut self, kind: u8) -> io::Result<()> {
        if kind > 4 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid battle status icon type",
            ));
        }
        // SetType3EF6A0 shows the requested glyph but never rewrites the
        // constructor's +F8 type used by Event_UpDate's visibility copy.
        self.blinking = false;
        self.window.stop(0xA8);
        self.show_object(usize::from(kind) + 1, true)?;
        Ok(())
    }
    fn show_object(&mut self, index: usize, show: bool) -> io::Result<()> {
        let primitive = self.window.primitive_mut(index).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "battle status icon PAF lacks the native object",
            )
        })?;
        primitive.masked_word_written = true;
        primitive.attribute_mask |= 0x8000_0000;
        if show {
            primitive.masked_word &= !0x8000_0000;
        } else {
            primitive.masked_word |= 0x8000_0000;
        }
        Ok(())
    }
    pub fn wink(&mut self, source: Arc<Paf>, sync: f32) {
        self.window.stop(0xA8);
        self.blinking = self.window.play(0xA8, source, sync);
    }
    pub fn project(&mut self, projected: [f32; 3], shown: bool) -> io::Result<()> {
        let visible = shown
            && projected[2] > 100.0
            && projected[0] > -640.0
            && projected[0] < 640.0
            && projected[1] > -480.0
            && projected[1] < 480.0;
        self.visible = shown;
        if visible {
            self.window.set_offset([
                projected[0].trunc() as i32 as i16,
                projected[1].trunc() as i32 as i16,
            ]);
            if !self.blinking {
                self.show_object(0, true)?;
            }
        } else {
            self.show_object(0, false)?;
        }
        let hidden = self
            .window
            .primitives()
            .first()
            .is_none_or(|p| p.masked_word & 0x8000_0000 != 0);
        self.show_object(usize::from(self.kind) + 1, !hidden)?;
        Ok(())
    }
    pub fn frame(&self) -> BattlePrimitiveFrame {
        BattlePrimitiveFrame {
            pose: Arc::new(self.window.pose()),
            visible: self.visible,
            world_anchored: true,
        }
    }
    fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.actor.index));
        fold(self.actor.generation);
        fold(u32::from(self.kind));
        fold(u32::from(self.layout));
        fold(u32::from(self.visible));
        fold(u32::from(self.blinking));
        self.window.fold_digest(fold);
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BattleVoltyParameter {
    pub amount: u16,
    pub style: u8,
}

/// CBtlVoltyDamage USA3EFDE0/3F0140. The eight number objects retain their
/// authored positions, scale, origin and alpha while their glyphs are rebuilt.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BattleVoltyDamage {
    pub window: BattlePafWindow,
    pub total: u16,
    pub style: u8,
    /// Native CCampNumberObject helpers are absent until CountUp calls Update.
    pub numbers_initialized: bool,
    pub visible: bool,
    pub exit_requested: bool,
    pub exiting: bool,
}
impl BattleVoltyDamage {
    pub fn new(
        parameter: BattleVoltyParameter,
        layout: Arc<Paf>,
        entry: Arc<Paf>,
        sync: f32,
    ) -> io::Result<Self> {
        Self::new_at(parameter, layout, entry, sync, [0; 2])
    }
    pub fn new_at(
        parameter: BattleVoltyParameter,
        layout: Arc<Paf>,
        entry: Arc<Paf>,
        sync: f32,
        offset: [i16; 2],
    ) -> io::Result<Self> {
        Self::new_at_wide(parameter, layout, entry, sync, offset, false)
    }
    pub fn new_at_wide(
        parameter: BattleVoltyParameter,
        layout: Arc<Paf>,
        entry: Arc<Paf>,
        sync: f32,
        offset: [i16; 2],
        wide: bool,
    ) -> io::Result<Self> {
        // The constructor retains the raw style, unlike CountUp's modulo3;
        // larger indices read beyond the qualified retail palette.
        if parameter.style >= 3 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "initial native Volty damage style is outside its three-entry palette",
            ));
        }
        let mut window = BattlePafWindow::from_sequence_at_wide(0x10E, layout, sync, offset, wide);
        if window.primitives().len() < 9 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Volty damage PAF lacks its nine native objects",
            ));
        }
        window.play(0x110, entry, sync);
        Ok(Self {
            window,
            total: parameter.amount.min(9999),
            style: parameter.style,
            numbers_initialized: false,
            visible: true,
            exit_requested: false,
            exiting: false,
        })
    }
    pub fn count_up(&mut self, parameter: BattleVoltyParameter, animation: Arc<Paf>, sync: f32) {
        // The native write is halfword-sized before its comparison/clamp.
        self.total = self.total.wrapping_add(parameter.amount).min(9999);
        self.style = parameter.style % 3;
        // Init3F0290 only starts PAF110. CountUp3F0248 is the first
        // Update/SetNumber call; ordinary Run refreshes existing helpers.
        self.numbers_initialized = true;
        if let Some(primitive) = self.window.primitive_mut(8) {
            primitive.masked_word &= !0x8000_0000;
            primitive.masked_word_written = true;
            primitive.attribute_mask |= 0x8000_0000;
        }
        self.window.stop(0x114);
        self.window.play(0x114, animation, sync);
    }
    pub fn frame(&self) -> BattlePrimitiveFrame {
        let mut primitives = self.window.primitives().to_vec();
        // GetNumTexInfo3EFBA0: slot18, U0/V0, glyph40x64, PSMT4HL,
        // selector1; MakeTexturePage installs TCC1/TFX0.
        let palette = [None, Some(0x0023_46AF), Some(0x008C_8C8C)];
        for (index, glyph) in primitives.iter_mut().take(8).enumerate() {
            let place = [1, 10, 100, 1000][index % 4];
            let show = self.numbers_initialized && (place == 1 || u32::from(self.total) >= place);
            let digit = (u32::from(self.total) / place) % 10;
            let base = &self.window.primitives()[index];
            // Descriptor+4 is digit V; +6=200 is the separator U.
            glyph.source_uv = Some([(digit * 40) as u16, 0]);
            glyph.size = Some([40, 64]);
            glyph.texture_page = Some(0x0011_2418);
            glyph.masked_word |= 0x5000_0000;
            glyph.masked_word_written = true;
            glyph.attribute_mask |= 0xD000_0000;
            if !show {
                glyph.masked_word |= 0x8000_0000;
            } else {
                glyph.masked_word &= !0x8000_0000;
            }
            let base_colour = base.colours.unwrap_or([0x8080_8080; 4])[0];
            let color = if index >= 4 {
                palette[usize::from(self.style)]
                    .map_or(base_colour, |rgb| (base_colour & 0xFF00_0000) | rgb)
            } else {
                base_colour
            };
            glyph.colours = Some([color; 4]);
        }
        let pose = paf::Sequence {
            clock: 0.0,
            offset: [0; 2],
            primitives,
            scratch_records: 0,
        }
        .snapshot();
        BattlePrimitiveFrame {
            pose: Arc::new(pose),
            visible: self.visible,
            world_anchored: false,
        }
    }
    fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(u32::from(self.total));
        fold(u32::from(self.style));
        fold(u32::from(self.numbers_initialized));
        fold(u32::from(self.visible));
        fold(u32::from(self.exit_requested));
        fold(u32::from(self.exiting));
        self.window.fold_digest(fold);
    }
}

#[cfg(test)]
#[path = "../../tests/unit/combat/presentation_display_renewal_tests.rs"]
mod display_renewal_tests;
#[cfg(test)]
#[path = "../../tests/unit/combat/presentation.rs"]
mod tests;
