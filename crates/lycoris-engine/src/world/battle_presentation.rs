//! Native battle window, target-cursor and fade adapters. Prepared resources
//! belong to the data centre; no disk reads are performed by window Run.
use super::*;
use crate::{
    combat::{
        presentation::*,
        runtime::{BattleEffect, BattleReply, WindowParameter},
    },
    commands::actor_semantics::Call,
    complement::AnimationRequest,
    interpreter::Interpreter,
    rng::EngineRandom,
};
use lycoris_formats::paf;

struct ColourHost<'a> {
    world: &'a mut World,
    assets: &'a mut dyn EventAssets,
    actor: ActorId,
}
impl BattleColourHost for ColourHost<'_> {
    fn play(&mut self, command: BattleColourCommand) -> io::Result<()> {
        use crate::commands::{
            actor_requests::{AutoRateAction, AutoRateChannel, AutoRatePlay, AutoRateValue},
            actor_semantics::{ActorRef, NodeName},
        };
        let Some(actor) = self.world.actors.get(self.actor) else {
            return Ok(());
        };
        // Native AutoRate submanager is absent before data attachment.
        if !actor.data_attached {
            return Ok(());
        }
        let target = ActorRef {
            index: actor.id.index,
            number: actor.number,
            variant: actor.packed,
        };
        let (channel, flags, duration, from, to) = match command {
            BattleColourCommand::Colour { to, duration } => (
                AutoRateChannel::ColorRate,
                14,
                duration,
                None,
                AutoRateValue::Vector(Vector3::new(to[0], to[1], to[2])),
            ),
            BattleColourCommand::Transparent { from, to, duration } => (
                AutoRateChannel::Transparent,
                0,
                duration,
                from.map(AutoRateValue::Scalar),
                AutoRateValue::Scalar(to),
            ),
        };
        self.world.apply_auto_rate(
            self.assets,
            target,
            &[AutoRateAction::Play(AutoRatePlay {
                channel,
                with_child: true,
                flags,
                mode: Some(1),
                duration,
                from,
                to,
                palette: None,
                name: NodeName::None,
            })],
            None,
        )?;
        Ok(())
    }
    fn working(&mut self) -> io::Result<bool> {
        Ok(self
            .world
            .actors
            .get(self.actor)
            .is_some_and(|actor| actor.data_attached && actor.auto_rate.colour_index_is_working(1)))
    }
}

fn missing(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, message.into())
}

impl World {
    /// The same global RadiSound loading fields used by script mask40.
    pub(crate) fn battle_sound_loading(&self) -> io::Result<bool> {
        super::loading::sound_loading(self)
            .ok_or_else(|| missing("battle sound loading requires its native sound manager"))
    }
    pub(super) fn battle_paf_member(&self, slot: u32, member: u16) -> io::Result<Arc<paf::Paf>> {
        let archive = self
            .script_sprites
            .prepared_paf(slot)
            .ok_or_else(|| missing(format!("battle PAF slot {slot:#x} has not been prepared")))?;
        archive
            .member(usize::from(member), &paf::Limits::default())?
            .map(Arc::new)
            .ok_or_else(|| missing(format!("battle PAF {}/{member:#x} is absent", archive.id)))
    }

    /// CCampWindow::RevisePafID320E60 chooses the adjacent widescreen
    /// member only when that source PAF exists; the logical handle stays id.
    pub(super) fn battle_revised_paf_member(
        &self,
        slot: u32,
        member: u16,
    ) -> io::Result<Arc<paf::Paf>> {
        // USA320E70..80 reads cfg+0 bit1. DisplayOption is the live
        // journalled owner of that byte, including preference changes.
        let wide = self.display_option().widescreen();
        if wide && let Some(next) = member.checked_add(1) {
            let archive = self.script_sprites.prepared_paf(slot).ok_or_else(|| {
                missing(format!("battle PAF slot {slot:#x} has not been prepared"))
            })?;
            // USA RevisePafID320EB4 probes an optional adjacent PAF.
            // GetKodsAddress304E00..10 returns absent for index >= count;
            // archive4 ends at0x114, so Volty CountUp has no wide0x115.
            if usize::from(next) < archive.kods()?.count
                && let Some(source) = archive.member(usize::from(next), &paf::Limits::default())?
            {
                return Ok(Arc::new(source));
            }
        }
        self.battle_paf_member(slot, member)
    }

    /// CCampWindow::Setup321210..248 stores GetPafAlias30ACD0 of the revised
    /// member in 16:9 and zero in 4:3 (321240), then adds it to the sequence
    /// x offset. battle_tactics_paf_offset is this for the live bit.
    pub(super) fn battle_paf_alias(&self, member: u16, wide: bool) -> io::Result<i16> {
        if !wide {
            return Ok(0);
        }
        let archive = self
            .script_sprites
            .prepared_paf(0x18)
            .ok_or_else(|| missing("battle layout alias requires prepared PAF slot 24"))?;
        let kods = archive.kods()?;
        let mut selected = usize::from(member);
        if let Some(next) = member.checked_add(1)
            && usize::from(next) < kods.count
            && archive
                .member(usize::from(next), &paf::Limits::default())?
                .is_some()
        {
            selected = usize::from(next);
        }
        if selected >= kods.count || !kods.has_second_table {
            return Ok(0);
        }
        Ok(kods.raw(selected, true)? as i16)
    }

    /// Port-only: host Settings can switch the aspect mid-battle and a
    /// snapshot can resume under the other one. Retail changes bit 1 only in
    /// Camp Config, where CConfigSetWindowMode::Decide 4198E0..92C renews
    /// every open window. Each live battle window takes again what its
    /// creation read from the bit: CCampWindow::Setup's sprite bit 27
    /// (32119C) and alias offset (321210..258) for HUD, Volty and status
    /// icons, and FenceIn's member 6 over 5 (2ED1D0..24C). Member 4 has no
    /// id+1 member for those slot-0x18 windows (only 0xEB, the hit counter),
    /// so they keep their sources; later plays revise live (RevisePafID
    /// via PlayPafAnim 320704). Damage numbers read no bit at creation.
    pub(crate) fn renew_battle_windows_for_display(&mut self, widescreen: bool) {
        let presentation = &self.battle.presentation;
        // Each alias is read only when its window lives; one that cannot be
        // read keeps the window's offset and still renews bit 27.
        let alias_offset = |live: bool, member: u16| {
            live.then(|| self.battle_paf_alias(member, widescreen).ok())
                .flatten()
                .map(|x| [x, 0])
        };
        let hud_offset = alias_offset(
            presentation.hud.is_some() || !presentation.retiring_huds.is_empty(),
            0x50,
        );
        let volty_offset = alias_offset(
            presentation.volty_damage.is_some() || !presentation.retiring_volty_damage.is_empty(),
            0x10E,
        );
        // Projection replaces a status icon's creation alias with its screen
        // point every Run; an icon not yet projected moves alias to alias.
        let icon_offsets: [Option<([i16; 2], [i16; 2])>; 14] = std::array::from_fn(|index| {
            let layout = presentation.status_icons[index].as_ref()?.layout;
            let old = self.battle_paf_alias(layout, !widescreen).ok()?;
            let new = self.battle_paf_alias(layout, widescreen).ok()?;
            Some(([old, 0], [new, 0]))
        });
        // Outer None keeps the fence: its archive is unreadable here.
        let fence = if presentation.fence.window.is_some()
            && let Some(archive) = self.script_sprites.prepared_paf(3)
        {
            archive
                .member(if widescreen { 6 } else { 5 }, &paf::Limits::default())
                .ok()
                .map(|member| member.map(Arc::new))
        } else {
            None
        };

        let presentation = &mut self.battle.presentation;
        for hud in presentation
            .retiring_huds
            .iter_mut()
            .chain(presentation.hud.iter_mut())
        {
            let offset = hud_offset.unwrap_or_else(|| hud.window.offset());
            hud.window.renew_display(widescreen, offset);
        }
        for damage in presentation
            .retiring_volty_damage
            .iter_mut()
            .chain(presentation.volty_damage.iter_mut())
        {
            let offset = volty_offset.unwrap_or_else(|| damage.window.offset());
            damage.window.renew_display(widescreen, offset);
        }
        for (icon, offsets) in presentation.status_icons.iter_mut().zip(icon_offsets) {
            let Some(icon) = icon else {
                continue;
            };
            let current = icon.window.offset();
            let offset = match offsets {
                Some((old, new)) if current == old => new,
                _ => current,
            };
            icon.window.renew_display(widescreen, offset);
        }
        if let Some(layout) = fence {
            presentation.fence.renew_window(layout);
        }
    }

    pub(crate) fn battle_presentation_lifecycle_effect(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut Interpreter>,
        effect: &BattleEffect,
    ) -> io::Result<Option<BattleReply>> {
        match effect {
            BattleEffect::CureEffect(identity) => {
                if let Some(id) = self.battle.identity(*identity) {
                    // Saint's Trophy at battle end is type1 (USA3CFB6C..78),
                    // whose authored cure motion is4 rather than endured1.
                    self.battle_cure_effect_with_scripts(
                        assets,
                        interpreter.as_deref_mut(),
                        id,
                        1,
                    )?;
                }
                return Ok(Some(BattleReply::Done));
            }
            BattleEffect::BattleInFade { kind, value } => {
                let interpreter = interpreter.ok_or_else(|| {
                    io::Error::other("BattleInFade Run requires the shared engine random owner")
                })?;
                self.battle_set_battle_in_fade(*kind, *value, &mut interpreter.random)?;
            }
            BattleEffect::CreateTargetCursors => {
                if self.battle.presentation.cursors.is_none() {
                    // Command/attack virtual GetCharaNumber callsites386F10/3877E0.
                    self.battle.presentation.cursors =
                        Some([TargetCursor::new(0x1029), TargetCursor::new(0xfc3)]);
                }
            }
            BattleEffect::RunTargetCursors => {
                self.run_battle_target_cursors(assets, interpreter.as_deref_mut())?
            }
            BattleEffect::ShowTargetCursors(show) => {
                if let Some(mut cursors) = self.battle.presentation.cursors.take() {
                    for cursor in &mut cursors {
                        if cursor.hidden == *show {
                            cursor.hidden = !*show;
                            self.battle_cursor_visibility(assets, cursor, cursor.hidden)?;
                        }
                    }
                    self.battle.presentation.cursors = Some(cursors);
                }
            }
            BattleEffect::Window {
                number,
                message,
                parameter,
            } => {
                let status = self.battle_window_message(*number, *message)?;
                if let Some(interpreter) = interpreter
                    && (matches!(message, 5 | 6 | 13) || status < 0)
                {
                    interpreter.values.global[18] = status as u32;
                }
                return Ok(Some(if *parameter == WindowParameter::ReadyQuery {
                    BattleReply::WindowBusy(status >= 0 && status & 4 != 0)
                } else {
                    BattleReply::Done
                }));
            }
            BattleEffect::RunScreenFlash => {
                let working = self.fade.get(0).map_or(0, ColorFade::working);
                let sync = self.battle.presentation.sync();
                if let Some((color, duration)) =
                    self.battle.presentation.screen_flash.run(sync, working)
                {
                    let mut fade = ColorFade::new(color, color, duration, 0, 0)?;
                    self.fade_colors[0] = fade.run(sync, false)?;
                    self.fade.replace(0, fade)?;
                }
            }
            _ => return Ok(None),
        }
        Ok(Some(BattleReply::Done))
    }

    /// Same message contract as CRadiWindowManager. Battle managers own
    /// their result words; readiness queries use native status bit2 only.
    pub(super) fn battle_window_message(&mut self, number: u16, message: u32) -> io::Result<i32> {
        let result = self.battle_window_message_inner(number, message);
        self.window_list_changed();
        result
    }

    fn battle_window_message_inner(&mut self, number: u16, message: u32) -> io::Result<i32> {
        if number == 3 {
            return self.battle_results_window_message(message);
        }
        if number == 4 {
            return self.battle_analysis_window_message(message);
        }
        if number == 0x0f {
            return self.battle_countdown_window_message(&mut NoAssets, None, message);
        }
        if number == 0x15 {
            return self.battle_tactics_window_message(message);
        }
        if !matches!(number, 4 | 8 | 0xe | 0x10 | 0x15 | 0x1B) {
            if number == crate::message::OBI_WINDOW as u16 {
                self.obi_send(message as i32);
            } else {
                self.window_send(u32::from(number), message as i32, None);
            }
            return Ok(self.messages.obi_window_result);
        }
        if message == 1 {
            if number == 8 && !self.battle.presentation.windows.contains_key(&8) {
                self.battle.presentation.hud_meters = HeroHudMeters::default();
            }
            self.battle
                .presentation
                .windows
                .entry(number)
                .or_insert(BattleWindow {
                    // HUD/Up/Volty use BaseCtor317CB0 show mode2;
                    // Damage's direct constructor3019C0..C4 stores +78=1.
                    // Missing facade defaults remain distinct from Start.
                    shown: true,
                    result: -1,
                    ..BattleWindow::default()
                });
            return Ok(self.messages.obi_window_result);
        }
        if message == 2 {
            self.battle.presentation.windows.remove(&number);
            if number == 8 {
                // SendMessage301200 calls winEnd and then the facade
                // destructor. Hero's manager destructor3E3A00 reaches
                // DeleteAllElements317F60, so no linked exit survives End2.
                self.battle.presentation.hud = None;
                self.battle.presentation.retiring_huds.clear();
                self.battle.presentation.hud_meters = HeroHudMeters::default();
            }
            if number == 0xE {
                self.battle.presentation.damage_windows =
                    std::array::from_fn(|_| BattleDamageSlot::default());
            }
            if number == 0x10 {
                self.battle.presentation.status_icons = std::array::from_fn(|_| None);
            }
            if number == 0x1B {
                // Volty's destructor3EFBF0 follows the same manager lifetime.
                // FrameOut12 below still retains its authored child exit.
                self.battle.presentation.volty_damage = None;
                self.battle.presentation.retiring_volty_damage.clear();
                self.battle.presentation.volty_parameter = BattleVoltyParameter::default();
            }
            return Ok(self.messages.obi_window_result);
        }
        let Some(mut window) = self.battle.presentation.windows.get(&number).copied() else {
            self.messages.obi_window_result = -1;
            self.messages.windows.result = -1;
            return Ok(-1);
        };
        match message {
            3 => {
                window.shown = true;
                // OnShow317598 / OnHide3174F8 walks all manager-linked
                // children, including those waiting for their exit to finish.
                if number == 8 {
                    for hud in self
                        .battle
                        .presentation
                        .retiring_huds
                        .iter_mut()
                        .chain(self.battle.presentation.hud.iter_mut())
                    {
                        hud.visible = true;
                    }
                }
                if number == 0x1B {
                    for damage in self
                        .battle
                        .presentation
                        .retiring_volty_damage
                        .iter_mut()
                        .chain(self.battle.presentation.volty_damage.iter_mut())
                    {
                        damage.visible = true;
                    }
                }
            }
            4 => {
                window.shown = false;
                // OnShow317598 / OnHide3174F8 walks all manager-linked
                // children, including those waiting for their exit to finish.
                if number == 8 {
                    for hud in self
                        .battle
                        .presentation
                        .retiring_huds
                        .iter_mut()
                        .chain(self.battle.presentation.hud.iter_mut())
                    {
                        hud.visible = false;
                    }
                }
                if number == 0x1B {
                    for damage in self
                        .battle
                        .presentation
                        .retiring_volty_damage
                        .iter_mut()
                        .chain(self.battle.presentation.volty_damage.iter_mut())
                    {
                        damage.visible = false;
                    }
                }
            }
            5 => {
                self.messages.obi_window_result = match number {
                    0x15 => self.battle.presentation.tactics_result,
                    4 => self.battle.presentation.analysis_result,
                    _ => window.result,
                }
            }
            8 => window.stopped = true,
            9 => window.stopped = false,
            10 => {
                if number == 8 {
                    // OnRestart3E4450 / winRestart3E38F0 deletes the old
                    // child. OnFrameIn11 creates the replacement after Camp.
                    self.delete_battle_hero_hud();
                    window.framing = -2;
                }
                if number == 0xE {
                    // Direct damage SendMessage3E49A8: show, unhalt, Flush.
                    window.shown = true;
                    window.stopped = false;
                    self.battle.presentation.damage_windows =
                        std::array::from_fn(|_| BattleDamageSlot::default());
                }
                // Other inherited OnRestart handlers (3E2DB0) do nothing.
            }
            11 => {
                window.framing = 1;
                if number == 8 {
                    self.create_battle_hero_hud()?;
                }
                if number == 0x1B {
                    self.create_battle_volty_damage()?;
                }
            }
            12 => {
                if number == 0xE {
                    // Direct damage FrameOut3E49C0 only flushes its slots.
                    self.battle.presentation.damage_windows =
                        std::array::from_fn(|_| BattleDamageSlot::default());
                }
                window.framing = -2;
                if number == 8 {
                    self.delete_battle_hero_hud();
                }
                if number == 0x1B {
                    self.delete_battle_volty_damage()?;
                }
            }
            13 => self.messages.obi_window_result = window.status(),
            _ => {}
        }
        self.messages.windows.result = self.messages.obi_window_result;
        self.battle.presentation.windows.insert(number, window);
        Ok(self.messages.obi_window_result)
    }

    /// ResetParameter2B4A78 destroys all window processes before releasing
    /// PAF/texture stores2B4B18..34. Dedicated End restores each facade's
    /// owned pause/time/texture state before its children are destroyed.
    pub(super) fn end_battle_presentation_windows_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut crate::interpreter::Interpreter>,
    ) -> io::Result<()> {
        for number in [3, 4, 0x0f, 0x15, 8, 0xE, 0x10, 0x1B] {
            self.battle_window_message_with_scripts(assets, interpreter.as_deref_mut(), number, 2)?;
        }
        self.battle.presentation = BattlePresentation::default();
        Ok(())
    }

    fn create_battle_hero_hud(&mut self) -> io::Result<()> {
        // winFrameIn3E3930 updates manager values before allocating its HUD.
        let hero = self.battle_hero_hud_data();
        self.battle.presentation.hud_meters.update(hero);
        if self.battle.presentation.hud.is_some() {
            return Ok(());
        }
        let sync = self.battle.presentation.sync();
        let mut hud = HeroHud::new_at_wide(
            self.battle_revised_paf_member(0x18, 0x50)?,
            sync,
            [self.battle_tactics_paf_offset(0x50)?, 0],
            self.display_option().widescreen(),
        );
        hud.window
            .play(0x52, self.battle_revised_paf_member(0x18, 0x52)?, sync);
        hud.copy_meters(self.battle.presentation.hud_meters);
        hud.update_gauge_widths()?;
        hud.capture_original_colors();
        self.battle.presentation.hud = Some(hud);
        Ok(())
    }
    fn battle_hero_hud_data(&self) -> Option<HeroHudData> {
        self.battle
            .characters
            .iter()
            .find(|character| character.controlled_hero && character.live())
            .map(|character| HeroHudData {
                hp: character.hp,
                hp_max: character.hp_max,
                volty: u32::from(character.volty.value),
            })
    }
    fn delete_battle_hero_hud(&mut self) {
        if let Some(mut hud) = self.battle.presentation.hud.take() {
            hud.window.stop_all();
            hud.exit_requested = true;
            self.battle.presentation.retiring_huds.push(hud);
        }
    }
    fn create_battle_volty_damage(&mut self) -> io::Result<()> {
        if self.battle.presentation.volty_damage.is_some() {
            return Ok(());
        }
        let parameter = self.battle.presentation.volty_parameter;
        let damage = BattleVoltyDamage::new_at_wide(
            parameter,
            self.battle_revised_paf_member(0x18, 0x10E)?,
            self.battle_revised_paf_member(0x18, 0x110)?,
            self.battle.presentation.sync(),
            [self.battle_tactics_paf_offset(0x10E)?, 0],
            self.display_option().widescreen(),
        )?;
        self.battle.presentation.volty_damage = Some(damage);
        Ok(())
    }
    fn delete_battle_volty_damage(&mut self) -> io::Result<()> {
        // Unlike Hero's deferred +F8 request, Volty DeleteThis3F0270
        // calls PlayExitAnim immediately, even if its facade is stopped.
        // PlayExitAnim320430..50 creates no animation for a hidden child.
        let exit = self
            .battle
            .presentation
            .volty_damage
            .as_ref()
            .filter(|damage| damage.visible)
            .map(|_| self.battle_revised_paf_member(0x18, 0x112))
            .transpose()?;
        if let Some(mut damage) = self.battle.presentation.volty_damage.take() {
            damage.window.stop_all();
            if let Some(exit) = exit {
                damage
                    .window
                    .play(0x112, exit, self.battle.presentation.sync());
            }
            damage.exit_requested = false;
            damage.exiting = true;
            self.battle.presentation.retiring_volty_damage.push(damage);
        }
        Ok(())
    }
    fn battle_hud_animation(
        &self,
        hud: &mut HeroHud,
        animation: HeroHudAnimation,
        sync: f32,
    ) -> io::Result<()> {
        match animation {
            HeroHudAnimation::Play(id) => {
                hud.window
                    .play(id, self.battle_revised_paf_member(0x18, id)?, sync);
            }
            HeroHudAnimation::Stop(id) => hud.window.stop(id),
        }
        Ok(())
    }

    pub(crate) fn run_battle_presentation_windows(&mut self, sync: f32) -> io::Result<()> {
        self.battle.presentation.set_sync(sync)?;
        let active = self
            .battle
            .presentation
            .windows
            .get(&8)
            .is_some_and(|window| !window.stopped && window.framing == 1);
        let hero = self.battle_hero_hud_data();
        let changes = if active {
            self.battle.presentation.hud_meters.update(hero)
        } else {
            HeroHudChanges::default()
        };
        if let Some(mut hud) = self.battle.presentation.hud.take() {
            if active {
                if hud.exit_requested {
                    hud.window.stop_all();
                    hud.window
                        .play(0x54, self.battle_revised_paf_member(0x18, 0x54)?, sync);
                    hud.exit_requested = false;
                    hud.exiting = true;
                } else if !hud.exiting {
                    for animation in
                        hud.apply_meter_update(self.battle.presentation.hud_meters, hero, changes)
                    {
                        self.battle_hud_animation(&mut hud, animation, sync)?;
                    }
                }
                hud.update_gauge_widths()?;
            }
            if !hud.exiting || !hud.window.idle() {
                self.battle.presentation.hud = Some(hud);
            }
        }
        // BaseRun317690..6A8 returns before its manager/child Run when
        // stopped. Global CPrimAnim handles still advance in run_primitives;
        // only the deferred Hero request and child destruction wait here.
        if self
            .battle
            .presentation
            .windows
            .get(&8)
            .is_some_and(|window| !window.stopped)
        {
            let mut retiring = std::mem::take(&mut self.battle.presentation.retiring_huds);
            for hud in &mut retiring {
                if hud.exit_requested {
                    // HeroRun3E400C processes DeleteThis's +F8 on its next
                    // actual child Run. Hidden PlayExitAnim skips the PAF.
                    hud.window.stop_all();
                    if hud.visible {
                        hud.window
                            .play(0x54, self.battle_revised_paf_member(0x18, 0x54)?, sync);
                    }
                    hud.exit_requested = false;
                    hud.exiting = true;
                }
                hud.update_gauge_widths()?;
            }
            retiring.retain(|hud| !hud.window.idle());
            self.battle.presentation.retiring_huds = retiring;
        }
        if self
            .battle
            .presentation
            .windows
            .get(&0x1B)
            .is_some_and(|window| !window.stopped)
        {
            // Volty starts its exit in DeleteThis itself, but CCampWindow
            // Run320B98..BD0 owns destruction after the handle is finished.
            self.battle
                .presentation
                .retiring_volty_damage
                .retain(|damage| !damage.window.idle());
        }
        // FenceIn's already-admitted talk archive is distinct from battle
        // slot18. Missing source members retain the native no-create result.
        if self.battle.presentation.fence.requested
            && self.battle.presentation.fence.window.is_none()
            && let Some(archive) = self.script_sprites.prepared_paf(3)
        {
            let wide = self.display_option().widescreen();
            if let Some(paf) = archive.member(if wide { 6 } else { 5 }, &paf::Limits::default())?
                && paf.primitive_count != 0
            {
                self.battle.presentation.fence.window =
                    Some(BattlePafWindow::new(Arc::new(paf), sync));
            }
        }
        self.battle.presentation.fence.run_window(sync);
        Ok(())
    }

    pub fn battle_hud_frame(&self) -> Option<BattleHudFrame> {
        self.battle
            .presentation
            .hud
            .as_ref()
            .and_then(HeroHud::frame)
            .or_else(|| {
                self.battle
                    .presentation
                    .retiring_huds
                    .iter()
                    .find_map(HeroHud::frame)
            })
    }
    pub fn battle_hud_frames(&self) -> Vec<BattleHudFrame> {
        self.battle
            .presentation
            .retiring_huds
            .iter()
            .chain(self.battle.presentation.hud.iter())
            .filter_map(HeroHud::frame)
            .collect()
    }
    pub fn battle_fence_frame(&self) -> Option<Arc<paf::Paf>> {
        self.battle
            .presentation
            .fence
            .window
            .as_ref()
            .map(|window| Arc::new(window.pose()))
    }
    pub(crate) fn run_battle_presentation_fade(
        &mut self,
        sync: f32,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        self.run_fade_with_random(sync, Some(random))
    }

    /// Command67 mode2 (USA2D7FB0) and BattleMain share
    /// CRadiFade::SetBattleInFade2B15C0. SetParam27B930 does not read the
    /// supplied duration or null vector; its fixed blur timeline remains
    /// owned by BattleInFade. The setter performs one native manager Run.
    pub(crate) fn battle_set_battle_in_fade(
        &mut self,
        flags: u32,
        _duration: f32,
        random: &mut EngineRandom,
    ) -> io::Result<()> {
        let dimensions = self.global_visual.native_dimensions().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "BattleInFade requires source-qualified native DB display dimensions",
            )
        })?;
        // CrossFaderBase's +0x678 is gpGlobalDB+0x3C60 (ctor 27F8A0..27F8A8).
        // Its +0xC/+0xE, DB+0x3C6C/+0x3C6E, are the 576x416 draw buffer, which
        // sizes the fan, strips, centre and ResumePush/Pop (not the display).
        self.battle
            .presentation
            .set_battle_in(flags, dimensions.draw)?;
        self.run_battle_presentation_fade(self.battle.presentation.sync(), random)
    }
    pub(crate) fn run_battle_presentation_primitives(&mut self, sync: f32) -> io::Result<()> {
        self.battle.presentation.run_primitives(sync)
    }
    #[cfg(test)]
    pub(crate) fn battle_capture_ready(&mut self, id: u64) {
        self.battle.presentation.capture_ready(id);
    }

    fn battle_cursor_visibility(
        &mut self,
        assets: &mut dyn EventAssets,
        cursor: &mut TargetCursor,
        hidden: bool,
    ) -> io::Result<()> {
        if cursor.model_hidden == hidden || cursor.number == 0 {
            return Ok(());
        }
        let Some(id) = cursor.actor.filter(|id| self.actors.get(*id).is_some()) else {
            return Ok(());
        };
        cursor.model_hidden = hidden;
        if self
            .actors
            .get(id)
            .is_some_and(|actor| actor.animation.colours.is_some())
        {
            // USA38768C calls the direct all-object SetVisibility3128E0 on
            // the handler: +0x200 and the forced +0x6C bit 0x40.
            self.handler_set_visibility(assets, id, if hidden { 0.0 } else { 1.0 }, None, false)?;
        }
        Ok(())
    }

    pub(super) fn battle_ground_effect_surface_height(
        &mut self,
        assets: &mut dyn EventAssets,
        target: ActorId,
        position: Vector3,
    ) -> io::Result<f32> {
        use crate::fall_control::FallQueries;
        let actor = self
            .actors
            .get(target)
            .ok_or_else(|| io::Error::other("cursor target expired"))?;
        if !actor.collision_present {
            return Ok(0.0);
        }
        let floor = actor.floor;
        // Resident GroundTypeData372380: only rows14/15 carry flag8.
        let water =
            matches!(floor.land_normal & 15, 14 | 15) && self.map.slots.slots()[0].status != 0x2000;
        if !water && floor.last_height != crate::movement::FOLLOW_OFF_HEIGHT {
            return Ok(floor.last_height);
        }
        let mut ground = super::fall_ground::PreparedFallGround::new(self, assets)?;
        let surface = if water {
            ground.water_surface_height(floor.group)?
        } else {
            None
        };
        let height = match surface {
            Some(height) => height,
            None if floor.last_height != crate::movement::FOLLOW_OFF_HEIGHT => floor.last_height,
            None => ground.height(crate::fall_control::NativeQuad::from_f32([
                position.x, position.y, position.z, 1.0,
            ]))?,
        };
        ground.commit(self, target)?;
        Ok(height)
    }

    fn run_battle_target_cursors(
        &mut self,
        assets: &mut dyn EventAssets,
        mut interpreter: Option<&mut Interpreter>,
    ) -> io::Result<()> {
        let Some(mut cursors) = self.battle.presentation.cursors.take() else {
            return Ok(());
        };
        for (kind, cursor) in cursors.iter_mut().enumerate() {
            match cursor.state {
                TargetCursorState::Create => {
                    let mut created = None;
                    let origin = RequestOrigin {
                        tick: self.tick,
                        slot: 0,
                        mode: 0,
                        script: 0,
                    };
                    if self.apply_call_with_scripts(
                        assets,
                        origin,
                        0x20,
                        Call::CreateCharacter {
                            number: cursor.number,
                            variant: 0,
                            mask: 0,
                        },
                        &mut created,
                        None,
                        interpreter.as_deref_mut(),
                    )? {
                        cursor.actor = created;
                        let id = created.ok_or_else(|| {
                            io::Error::other("cursor create succeeded without native actor")
                        })?;
                        self.load_shared_actor_model_with_scripts(
                            assets,
                            interpreter.as_deref_mut(),
                            id,
                            1,
                            0,
                            true,
                        )?;
                        self.load_shared_actor_animation_with_scripts(
                            assets,
                            interpreter.as_deref_mut(),
                            id,
                            0,
                            0x1401,
                        )?;
                        cursor.state = TargetCursorState::Load;
                    }
                }
                TargetCursorState::Load => {
                    let Some(id) = cursor.actor.filter(|id| self.actors.get(*id).is_some()) else {
                        cursor.state = TargetCursorState::Create;
                        continue;
                    };
                    if self
                        .actors
                        .get(id)
                        .is_some_and(|actor| actor.shared_model_load.is_some_and(|mask| mask != 0))
                    {
                        continue;
                    }
                    self.attach_actor_model_handler_with_scripts(
                        assets,
                        interpreter.as_deref_mut(),
                        id,
                        false,
                    )?;
                    self.battle_cursor_visibility(assets, cursor, cursor.hidden)?;
                    if self
                        .actors
                        .get(id)
                        .is_some_and(|actor| actor.animation.loaded_sources[0].is_some())
                    {
                        self.animation.park_direct(
                            &mut self.actors,
                            id,
                            AnimationRequest {
                                index: 1,
                                behaviour: 5,
                                repeats: -1,
                                ..AnimationRequest::default()
                            },
                        );
                    }
                    cursor.state = TargetCursorState::Run;
                }
                TargetCursorState::Run => {
                    let Some(id) = cursor.actor.filter(|id| self.actors.get(*id).is_some()) else {
                        continue;
                    };
                    cursor.target = if cursor.hidden {
                        None
                    } else if kind == 1 {
                        self.battle
                            .characters
                            .iter()
                            .find(|character| {
                                self.battle
                                    .plugins
                                    .get(&character.actor)
                                    .is_some_and(|plugin| plugin.ids[0] == 0x101)
                            })
                            .and_then(|character| character.target)
                    } else {
                        self.battle
                            .characters
                            .iter()
                            .find(|character| character.controlled_hero)
                            .filter(|hero| !hero.leader)
                            .filter(|_| {
                                self.battle.characters.iter().any(|character| {
                                    character.team == 0 && !character.effect && character.leader
                                })
                            })
                            // GetTargetCharacter386F80 returns the active
                            // think-history target, after the leader gate.
                            .and_then(|hero| self.battle_active_tactics(hero.actor, 0))
                            .and_then(|order| order.target)
                    };
                    if let Some(target) = cursor
                        .target
                        .filter(|target| self.actors.get(*target).is_some())
                    {
                        let mut position = self
                            .actors
                            .get(target)
                            .and_then(|actor| actor.display_world)
                            .map_or(Vector3::ZERO, |placement| placement.position);
                        if self.actors.get(target).is_some_and(|actor| {
                            actor.data_attached
                                && actor.clone_of.is_none()
                                && actor
                                    .attributes
                                    .is_some_and(|attributes| attributes.ground_effect)
                        }) {
                            position.y =
                                self.battle_ground_effect_surface_height(assets, target, position)?;
                        }
                        let actor = self.actors.get_mut(id).ok_or_else(|| {
                            missing("target cursor actor retired during positioning")
                        })?;
                        actor.set_local_position(position);
                        actor.display_world = Some(actor.placement);
                        self.battle_cursor_visibility(assets, cursor, false)?;
                    } else {
                        self.battle_cursor_visibility(assets, cursor, true)?;
                    }
                }
            }
        }
        self.battle.presentation.cursors = Some(cursors);
        Ok(())
    }

    pub(crate) fn battle_set_attack_lock(
        &mut self,
        _assets: &mut dyn EventAssets,
        _interpreter: Option<&mut Interpreter>,
        target: Option<ActorId>,
        locked: bool,
        sound: bool,
    ) -> io::Result<()> {
        let Some(mut cursors) = self.battle.presentation.cursors.take() else {
            return Ok(());
        };
        let cursor = &mut cursors[1];
        cursor.target = target;
        if cursor.locked != locked && cursor.number != 0 {
            if let Some(id) = cursor.actor.filter(|id| {
                self.actors
                    .get(*id)
                    .is_some_and(|actor| actor.animation.loaded_sources[0].is_some())
            }) {
                self.animation.park_direct(
                    &mut self.actors,
                    id,
                    AnimationRequest {
                        index: if locked { 2 } else { 1 },
                        behaviour: 5,
                        repeats: -1,
                        blend: 6.0,
                        ..AnimationRequest::default()
                    },
                );
                if sound {
                    self.push_audio_request(audio::AudioRequestKind::SePlay {
                        bank: 0,
                        id: if locked { 1 } else { 2 },
                        packed: 0,
                        positional: false,
                        spatial: None,
                        params: audio::SeParams {
                            p5: 0,
                            p6: 0x70,
                            p7: 0x40,
                            p8: 0,
                        },
                    });
                }
            }
            cursor.locked = locked;
        }
        self.battle.presentation.cursors = Some(cursors);
        Ok(())
    }

    /// CbtlAttackTarget::SetLock(false, sound) keeps the current target.
    pub(crate) fn battle_release_attack_lock(
        &mut self,
        assets: &mut dyn EventAssets,
        sound: bool,
    ) -> io::Result<()> {
        let target = self
            .battle
            .presentation
            .cursors
            .as_ref()
            .and_then(|cursors| cursors[1].target);
        self.battle_set_attack_lock(assets, None, target, false, sound)
    }

    pub(crate) fn battle_colour_controller_run(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        sync: f32,
    ) -> io::Result<()> {
        let Some(mut controller) = self.battle.presentation.colour_controllers.remove(&id) else {
            return Ok(());
        };
        controller.run(
            sync,
            &mut ColourHost {
                world: self,
                assets,
                actor: id,
            },
        )?;
        if self.battle.character(id).is_some() {
            self.battle
                .presentation
                .colour_controllers
                .insert(id, controller);
        }
        Ok(())
    }
    /// The same factual gate used by WhetherCanPause (USA 2A8CC0).
    pub(crate) fn battle_can_pause(&self) -> io::Result<bool> {
        use super::script_pause::PauseAdmission;
        match self.native_pause_gate().admission() {
            PauseAdmission::Allowed => Ok(true),
            PauseAdmission::Denied => Ok(false),
            PauseAdmission::Unknown => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "battle hit-stop requires qualified native application pause inputs",
            )),
        }
    }
    /// DoDamage stores Radi+178 directly; the application watcher already
    /// decrements this word before SceneFirstProc using the previous sync.
    pub(crate) fn battle_set_hit_stop(&mut self, value: f32) -> io::Result<()> {
        if !value.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "non-finite battle hit-stop",
            ));
        }
        if self.battle_can_pause()? {
            self.script_pause = super::script_pause::ScriptPauseFloat::from_bits(value.to_bits());
        }
        Ok(())
    }
    pub(crate) fn battle_death_fade_working(&self, id: ActorId) -> io::Result<bool> {
        Ok(self
            .battle
            .presentation
            .colour_controllers
            .get(&id)
            .is_some_and(|controller| controller.mode_working(0)))
    }
    pub(crate) fn battle_revive_colour_working(&self, id: ActorId) -> io::Result<bool> {
        Ok(self
            .battle
            .presentation
            .colour_controllers
            .get(&id)
            .is_some_and(|controller| controller.mode_working(2)))
    }
    fn battle_presentation_se(
        &mut self,
        _assets: &mut dyn EventAssets,
        id: ActorId,
        se: u32,
    ) -> io::Result<()> {
        self.battle_play_se(
            id,
            0,
            se,
            0,
            audio::SeParams {
                p5: 0,
                p6: 0x70,
                p7: 0x40,
                p8: 0,
            },
        )
    }
    pub(crate) fn battle_presentation_action_effect(
        &mut self,
        assets: &mut dyn EventAssets,
        id: ActorId,
        effect: &crate::combat::action::ActionEffect,
        _random: &mut EngineRandom,
    ) -> io::Result<bool> {
        self.battle_presentation_action_effect_with_scripts(assets, None, id, effect)
    }

    pub(crate) fn battle_presentation_action_effect_with_scripts(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut crate::interpreter::Interpreter>,
        id: ActorId,
        effect: &crate::combat::action::ActionEffect,
    ) -> io::Result<bool> {
        use crate::combat::action::ActionEffect;
        match effect {
            ActionEffect::GuardCounter => {
                // USA399C74..80 invokes Action.StartColorMode(1) before
                // allocating the actual GuardCounter effect (vt15E7C0).
                self.battle
                    .presentation
                    .colour_controllers
                    .entry(id)
                    .or_default()
                    .start(1)?;
                self.battle_guard_counter_effect_with_scripts(assets, interpreter, id)?;
            }
            ActionEffect::StartFullVoltyAura => {
                self.battle_start_full_volty_aura_with_scripts(assets, interpreter, id)?;
            }
            ActionEffect::EndFullVoltyAura => {
                self.battle_end_full_volty_aura_with_scripts(assets, interpreter, id)?;
            }
            ActionEffect::StartDeathFade => {
                self.battle
                    .presentation
                    .colour_controllers
                    .entry(id)
                    .or_default()
                    .start(0)?;
                self.battle_presentation_se(assets, id, 0x65)?;
            }
            ActionEffect::Revive { .. } => {
                // USA399830 stores cure type2; Initialize38E0B0 selects
                // authored motion3 for this action revival.
                self.battle_cure_effect_with_scripts(assets, interpreter, id, 2)?;
                self.battle
                    .presentation
                    .colour_controllers
                    .entry(id)
                    .or_default()
                    .start(2)?;
            }
            ActionEffect::ReviveFinished => {}
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(crate) fn battle_presentation_hit_event(
        &mut self,
        assets: &mut dyn EventAssets,
        attacker: ActorId,
        victim: ActorId,
        event: &crate::combat::collision::HitEvent,
        random: &mut EngineRandom,
    ) -> io::Result<bool> {
        use crate::combat::collision::HitEvent;
        match event {
            HitEvent::DamageNumber { victim, value } => self.battle_damage_number(
                *victim,
                *value,
                if self
                    .battle
                    .character(*victim)
                    .is_some_and(|character| character.team == 0)
                {
                    1
                } else {
                    2
                },
                0.0,
                -1.0,
            )?,
            HitEvent::CriticalFlash => {
                // USA39BD04 writes the colour even when the cooldown rejects
                // the new request; only timer<=0 arms the 5/20 flash.
                let flash = &mut self.battle.presentation.screen_flash;
                flash.color = 0x2080_8080;
                if flash.timer <= 0.0 {
                    flash.request_with_cooldown(0x2080_8080, 5.0, 20.0)?;
                }
            }
            HitEvent::HitMark {
                point,
                direction,
                character,
                number,
            } => self.battle_hit_mark(
                assets,
                attacker,
                victim,
                *point,
                *direction,
                u32::from(*character),
                u32::from(*number),
                random,
            )?,
            HitEvent::AdditionalHitMark {
                kind,
                point,
                direction,
                victim,
            } => {
                self.battle_additional_hit_mark(assets, *kind, *point, *direction, *victim, random)?
            }
            HitEvent::HitFeedback(actor) => self.battle_hit_feedback(assets, *actor)?,
            HitEvent::HitStop(value) => self.battle_set_hit_stop(*value)?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(crate) fn battle_damage_number(
        &mut self,
        actor: ActorId,
        value: i32,
        style: u8,
        delay: f32,
        capture_time: f32,
    ) -> io::Result<()> {
        if !self.battle.presentation.windows.contains_key(&0xE) || self.actors.get(actor).is_none()
        {
            return Ok(());
        }
        if style > 4 || !delay.is_finite() || !capture_time.is_finite() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid battle numeric window parameter",
            ));
        }
        // Native OnSetParameter3E4600 chooses the first slot with neither a
        // live window nor a queued parameter; a full manager drops the write.
        if let Some(slot) = self
            .battle
            .presentation
            .damage_windows
            .iter_mut()
            .find(|slot| slot.live.is_none() && slot.pending.is_none())
        {
            slot.pending = Some(BattleDamageRequest {
                actor,
                value,
                style,
                delay,
                capture_time,
            });
        }
        Ok(())
    }

    pub(crate) fn battle_change_status_icon(
        &mut self,
        actor: ActorId,
        kind: u8,
        mode: u8,
    ) -> io::Result<()> {
        if !self.battle.presentation.windows.contains_key(&0x10) {
            return Ok(());
        }
        let existing = self
            .battle
            .presentation
            .status_icons
            .iter()
            .position(|icon| icon.as_ref().is_some_and(|icon| icon.actor == actor));
        if mode == 0 {
            if let Some(index) = existing {
                self.battle.presentation.status_icons[index] = None;
            }
            return Ok(());
        }
        let sync = self.battle.presentation.sync();
        if let Some(index) = existing {
            if mode == 1 {
                self.battle.presentation.status_icons[index]
                    .as_mut()
                    .ok_or_else(|| missing("status icon disappeared during update"))?
                    .set_type(kind)?;
            } else {
                let paf = self.battle_revised_paf_member(0x18, 0xA8)?;
                self.battle.presentation.status_icons[index]
                    .as_mut()
                    .ok_or_else(|| missing("status icon disappeared during update"))?
                    .wink(paf, sync);
            }
            return Ok(());
        }
        let Some(index) = self
            .battle
            .presentation
            .status_icons
            .iter()
            .position(Option::is_none)
        else {
            return Ok(());
        };
        let Some(character) = self.battle.character(actor) else {
            return Ok(());
        };
        let layout = if character.order.flags.team() != 0 {
            0xF0
        } else {
            0xA2
        };
        let mut icon = BattleStatusIcon::new_at_wide(
            actor,
            kind,
            layout,
            self.battle_revised_paf_member(0x18, layout)?,
            self.battle_revised_paf_member(0x18, 0xA4)?,
            sync,
            [self.battle_tactics_paf_offset(layout)?, 0],
            self.display_option().widescreen(),
        )?;
        if mode == 2 {
            icon.wink(self.battle_revised_paf_member(0x18, 0xA8)?, sync);
        }
        self.battle.presentation.status_icons[index] = Some(icon);
        Ok(())
    }

    pub(crate) fn battle_effect_presentation(
        &mut self,
        assets: &mut dyn EventAssets,
        command: &crate::combat::effects::EffectCommand,
    ) -> io::Result<bool> {
        use crate::combat::effects::EffectCommand;
        match command {
            EffectCommand::CureHp { actor, amount } => {
                self.battle_damage_number(*actor, *amount, 3, 0.0, -1.0)?
            }
            EffectCommand::SpoilHp { actor, amount } => self.battle_damage_number(
                *actor,
                *amount,
                if self
                    .battle
                    .character(*actor)
                    .is_some_and(|character| character.team == 0)
                {
                    1
                } else {
                    2
                },
                0.0,
                -1.0,
            )?,
            EffectCommand::BuffStarted { actor, id, .. }
            | EffectCommand::BuffBlink { actor, id }
            | EffectCommand::BuffFinished { actor, id } => {
                let group = *id >> 12;
                if matches!(group, 11 | 13)
                    && let Some(kind) = match *id & 0xFFF {
                        0x1A | 0x1B => Some(0),
                        0x1F | 0x58 => Some(1),
                        0x39 => Some(2),
                        0x3D => Some(4),
                        _ => None,
                    }
                {
                    let mode = match command {
                        EffectCommand::BuffStarted { .. } => 1,
                        EffectCommand::BuffBlink { .. } => 2,
                        _ => 0,
                    };
                    self.battle_change_status_icon(*actor, kind, mode)?;
                }
            }
            EffectCommand::Steal { owner, target } => {
                let (speaker, line) = if self
                    .battle
                    .character(owner.actor)
                    .is_some_and(|character| character.team == 0)
                {
                    (owner.actor, 0xE1)
                } else {
                    (target.actor, 0xE2)
                };
                self.battle_request_conversation(assets, None, speaker, line)?;
            }
            EffectCommand::StruggleFeedback { actor } => {
                self.battle_struggle_feedback(assets, *actor)?
            }
            EffectCommand::Analyze { target } => {
                self.battle_analyze_effect(assets, None, *target)?
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Analysis Ball, SE 0x7B in ExecuteSpecialEffect_Main (USA 2E391C..2E398C):
    /// SendMessage(0x15, 0x3ED), then window 4 Start, SetParam and FrameIn.
    /// Start's winInit finishes a showing banter line, which needs the script
    /// owner; the effect flush hands in its interpreter when it has one.
    pub(super) fn battle_analyze_effect(
        &mut self,
        assets: &mut dyn EventAssets,
        interpreter: Option<&mut Interpreter>,
        target: crate::combat::effects::EffectActor,
    ) -> io::Result<()> {
        self.battle_window_message(0x15, 0x3ED)?;
        self.battle_window_message_with_scripts(assets, interpreter, 4, 1)?;
        self.battle_window_parameter(
            assets,
            4,
            &crate::message::window::WindowParam::BattleAnalysis {
                character: target.character as u16,
                variant: target.instance as u16,
            },
        )?;
        self.battle_window_message(4, 0xB)?;
        Ok(())
    }

    pub(crate) fn battle_window_parameter(
        &mut self,
        _assets: &mut dyn EventAssets,
        window: u16,
        parameter: &crate::message::window::WindowParam,
    ) -> io::Result<()> {
        use crate::message::window::WindowParam;
        match parameter {
            WindowParam::BattleDamage {
                character,
                variant,
                field_c0,
                amount,
                ..
            } => {
                if window != 0xE {
                    return Ok(());
                }
                if let Some(actor) = self.actors.find(u32::from(*character), u32::from(*variant)) {
                    // Native Command1B copies style byte C0 into +10. Its
                    // extra capture word defaults to -1 and delay to zero.
                    self.battle_damage_number(actor, *amount as i32, *field_c0, 0.0, -1.0)?;
                }
            }
            WindowParam::BattleAnalysis { .. } => {
                self.battle_analysis_window_parameter(parameter)?
            }
            WindowParam::VoltyDamage {
                amount,
                field_06,
                amount_from_event_value,
            } => {
                if window != 0x1B || !self.battle.presentation.windows.contains_key(&0x1B) {
                    return Ok(());
                }
                if *amount_from_event_value {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "Volty damage event-value amount must be resolved by its script caller",
                    ));
                }
                let parameter = BattleVoltyParameter {
                    amount: *amount,
                    style: *field_06,
                };
                self.battle.presentation.volty_parameter = parameter;
                if let Some(mut damage) = self.battle.presentation.volty_damage.take() {
                    damage.count_up(
                        parameter,
                        self.battle_revised_paf_member(0x18, 0x114)?,
                        self.battle.presentation.sync(),
                    );
                    self.battle.presentation.volty_damage = Some(damage);
                }
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!(
                        "battle window{window:X} has no qualified parameter handler for {parameter:?}"
                    ),
                ));
            }
        }
        Ok(())
    }

    /// TransPers3B0F0 uses the real camera and draw dimensions. Depth follows
    /// the admitted ordinary GS camera (near15728639/far0); CRadiApp2B608C
    /// installs gnDefaultZ=00FFFFFF. The true path divides horizontal scale
    /// by the native overlay squeeze installed at CPrimitiveGroup+118.
    fn battle_project_primitive_point(
        &self,
        point: [f32; 3],
        true_path: bool,
    ) -> io::Result<[f32; 3]> {
        let camera = self.camera_system.frame.as_ref().ok_or_else(|| {
            missing("battle primitive projection requires the actual camera frame")
        })?;
        let dimensions = self.global_visual.native_dimensions().ok_or_else(|| {
            missing(
                "battle primitive projection requires source-qualified native DB draw dimensions",
            )
        })?;
        let horizontal_scale = if true_path {
            self.display_option().overlay_horizontal_scale()
        } else {
            1.0
        };
        let xy = super::battle_conversation::project_native_point_with_scale(
            camera,
            point,
            dimensions.draw.map(f32::from),
            horizontal_scale,
        )?;
        let view_z = {
            let row = 2;
            let t = -((camera.world[0][row] * camera.world[0][3]
                + camera.world[1][row] * camera.world[1][3])
                + camera.world[2][row] * camera.world[2][3]);
            ((camera.world[0][row] * point[0] + camera.world[1][row] * point[1])
                + camera.world[2][row] * point[2])
                + t
        };
        let near = camera.near_z;
        let far = camera.viewport_2a0[2];
        let span = far - near;
        if !near.is_finite() || !far.is_finite() || !span.is_finite() || span == 0.0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "singular native battle primitive projection",
            ));
        }
        let coefficient = -(15_728_639.0 * near) / span;
        let constant = ((far * near) * 15_728_639.0) / span;
        // The same VU0 homogeneous divide as XY, including signed-zero Q.
        use super::battle_conversation::{
            native_projection_bound, native_projection_mul, native_projection_reciprocal,
        };
        let numerator =
            native_projection_bound(native_projection_mul(coefficient, view_z) + constant);
        let z = native_projection_bound(
            16_777_215.0 - native_projection_mul(numerator, native_projection_reciprocal(view_z)),
        );
        let result = [xy[0], xy[1], z];
        if result.iter().any(|value| !value.is_finite()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "non-finite native battle primitive projection",
            ));
        }
        Ok(result)
    }

    fn battle_status_icon_top(&self, actor: ActorId) -> [f32; 3] {
        let Some(actor) = self.actors.get(actor) else {
            return [0.0; 3];
        };
        let Some(placement) = actor.display_world else {
            return [0.0; 3];
        };
        let Some(walk) = actor
            .collision_present
            .then_some(actor.camera_walk)
            .flatten()
        else {
            return placement.position.as_array();
        };
        let matrix = actor.hierarchy_root();
        let point = [walk.centre_x, -walk.height, walk.centre_z];
        std::array::from_fn(|row| {
            ((matrix[row][0] * point[0] + matrix[row][1] * point[1]) + matrix[row][2] * point[2])
                + matrix[row][3]
        })
    }

    pub(crate) fn run_battle_presentation_windows_with_assets(
        &mut self,
        _assets: &mut dyn EventAssets,
        sync: f32,
    ) -> io::Result<()> {
        self.run_battle_presentation_windows(sync)?;
        let mut slots = std::mem::replace(
            &mut self.battle.presentation.damage_windows,
            std::array::from_fn(|_| BattleDamageSlot::default()),
        );
        let window = self
            .battle
            .presentation
            .windows
            .get(&0xE)
            .copied()
            .unwrap_or_default();
        for slot in &mut slots {
            if !window.stopped
                && let Some(request) = slot.pending.as_mut()
            {
                request.delay -= sync;
                if request.delay < 0.0 {
                    let request = slot
                        .pending
                        .take()
                        .ok_or_else(|| missing("expired damage number request is absent"))?;
                    if self.actors.get(request.actor).is_some() {
                        let source = self
                            .battle_paf_member(0x18, if request.value < 0 { 0xC } else { 0xA })?;
                        slot.live = Some(BattleDamageNumber::new(request, source, sync)?);
                    }
                }
            }
            if let Some(live) = slot.live.as_mut() {
                let point = self
                    .actors
                    .get(live.request.actor)
                    .filter(|actor| actor.data_attached)
                    .map(|actor| {
                        let matrix = actor.hierarchy_root();
                        [matrix[0][3], matrix[1][3], matrix[2][3]]
                    });
                live.capture(point, sync);
                let projected = self.battle_project_primitive_point(live.captured, true)?;
                live.project(projected, window.shown);
                if live.window.idle() {
                    slot.live = None;
                }
            }
        }
        self.battle.presentation.damage_windows = slots;
        let mut icons = std::mem::replace(
            &mut self.battle.presentation.status_icons,
            std::array::from_fn(|_| None),
        );
        let window = self
            .battle
            .presentation
            .windows
            .get(&0x10)
            .copied()
            .unwrap_or_default();
        for icon in icons.iter_mut().flatten() {
            if !window.stopped {
                let projected = self.battle_project_primitive_point(
                    self.battle_status_icon_top(icon.actor),
                    false,
                )?;
                icon.project(projected, window.shown)?;
            }
        }
        self.battle.presentation.status_icons = icons;
        Ok(())
    }
    pub fn battle_floating_frames(&self) -> Vec<BattlePrimitiveFrame> {
        let mut frames = self
            .battle
            .presentation
            .damage_windows
            .iter()
            .filter_map(|slot| slot.live.as_ref().map(BattleDamageNumber::frame))
            .chain(
                self.battle
                    .presentation
                    .status_icons
                    .iter()
                    .flatten()
                    .map(BattleStatusIcon::frame),
            )
            .collect::<Vec<_>>();
        frames.extend(
            self.battle
                .presentation
                .retiring_volty_damage
                .iter()
                .chain(self.battle.presentation.volty_damage.iter())
                .map(BattleVoltyDamage::frame),
        );
        frames.extend(self.battle_tactics_frames());
        frames
    }
}

#[cfg(test)]
#[path = "../../tests/unit/world/battle_display_renewal_tests.rs"]
mod display_renewal_tests;
#[cfg(test)]
#[path = "../../tests/unit/world/battle_presentation.rs"]
mod tests;
