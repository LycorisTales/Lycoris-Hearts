use lycoris_assets::material_animation::{
    ColourRate, MaterialAnimationState, SPECIAL_UV_SHIFT, ScrollWindow,
};
use std::io;

/// Everything one frame binds for one SPFTEXTURE slot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SlotBinding {
    /// The SPFTEXTURE id (`entry+0x06`) the animations were attached to.
    pub slot: i32,
    /// The package offset of the texture a FISA flip-book selected this frame,
    /// or `None` when no flip-book owns the slot. The scene pass binds this
    /// instead of the draw record's stored reference.
    pub texture: Option<usize>,

    pub frame: Option<i32>,

    pub scroll: Option<ScrollWindow>,

    pub clut_revision: u64,

    pub morph_parameter: Option<f32>,
}

impl SlotBinding {
    fn new(slot: i32) -> Self {
        Self {
            slot,
            texture: None,
            frame: None,
            scroll: None,
            clut_revision: 0,
            morph_parameter: None,
        }
    }

    /// The UV offset in texels the record adds to its stored coordinates: the
    /// scroll window's origin, or zero when nothing scrolls the slot.
    pub fn uv_offset(&self) -> [i32; 2] {
        self.scroll.map_or([0, 0], |window| window.origin)
    }
}

#[derive(Debug, Default)]
pub struct MaterialFrame {
    slots: Vec<SlotBinding>,
    uv_shift: Option<[f32; 4]>,
    special_flags: u16,
    colour: ColourRate,
    /// Scratch reused by `publish`; never observed.
    scratch_textures: Vec<(i32, usize)>,
    scratch_scrolls: Vec<(i32, ScrollWindow)>,
    scratch_morph_slots: Vec<i16>,
    scratch_revisions: Vec<(i32, u64)>,
}

impl MaterialFrame {
    pub fn new() -> Self {
        Self::default()
    }

    /// Bindings in ascending slot order.
    pub fn slots(&self) -> &[SlotBinding] {
        &self.slots
    }

    pub fn binding(&self, slot: i32) -> Option<&SlotBinding> {
        self.slots
            .binary_search_by_key(&slot, |entry| entry.slot)
            .ok()
            .and_then(|index| self.slots.get(index))
    }

    /// `obj+0x7D0`..`+0x7DC` as VU1 receives them, or `None` when the object's
    /// special-texture flags leave bit 2 clear.
    pub fn uv_shift(&self) -> Option<[f32; 4]> {
        self.uv_shift
    }

    pub fn special_flags(&self) -> u16 {
        self.special_flags
    }

    pub fn colour_scale(&self) -> [f32; 4] {
        self.colour.combined
    }

    pub fn extends_transparent(&self) -> bool {
        self.colour.extend_transparent != 0
    }

    pub fn colour_rate(&self) -> ColourRate {
        self.colour
    }

    pub fn publish(
        &mut self,
        state: &MaterialAnimationState,
        mut clut_changed: impl FnMut(i16) -> io::Result<bool>,
    ) -> io::Result<()> {
        state.selected_textures(&mut self.scratch_textures)?;
        state.scroll_windows(&mut self.scratch_scrolls)?;
        state.morph_slots(&mut self.scratch_morph_slots)?;
        let Self {
            slots,
            uv_shift,
            special_flags,
            colour,
            scratch_textures: textures,
            scratch_scrolls: scrolls,
            scratch_morph_slots: morph_slots,
            scratch_revisions: previous,
        } = self;
        previous.clear();
        previous
            .try_reserve(slots.len())
            .map_err(io::Error::other)?;
        previous.extend(slots.iter().map(|entry| (entry.slot, entry.clut_revision)));
        slots.clear();

        for (slot, texture) in textures.iter() {
            entry(slots, *slot)?.texture = Some(*texture);
        }
        for (slot, window) in scrolls.iter() {
            entry(slots, *slot)?.scroll = Some(*window);
        }
        for slot in morph_slots.iter() {
            let parameter = state
                .morphs()
                .iter()
                .find(|morph| morph.record.slot == *slot)
                .map(|morph| morph.parameter());
            entry(slots, i32::from(*slot))?.morph_parameter = parameter;
        }
        for handle in state.order_handles() {
            let slot = state.orders().slot(*handle)?;
            let frame = state.orders().frame(*handle)?;
            entry(slots, slot)?.frame = Some(frame);
        }
        for slot in morph_slots.iter() {
            let changed = clut_changed(*slot)?;
            let carried = previous
                .iter()
                .find(|(existing, _)| *existing == i32::from(*slot))
                .map_or(0, |(_, revision)| *revision);
            entry(slots, i32::from(*slot))?.clut_revision = if changed {
                carried.wrapping_add(1)
            } else {
                carried
            };
        }
        slots.sort_unstable_by_key(|binding| binding.slot);

        *special_flags = state.special_flags();
        *uv_shift = state.published_uv_shift();
        debug_assert_eq!(uv_shift.is_some(), *special_flags & SPECIAL_UV_SHIFT != 0);
        *colour = state.colour_rate();
        Ok(())
    }
}

fn entry(slots: &mut Vec<SlotBinding>, slot: i32) -> io::Result<&mut SlotBinding> {
    let index = match slots.iter().position(|binding| binding.slot == slot) {
        Some(index) => index,
        None => {
            slots.try_reserve(1).map_err(io::Error::other)?;
            slots.push(SlotBinding::new(slot));
            slots.len() - 1
        }
    };
    slots
        .get_mut(index)
        .ok_or_else(|| io::Error::other("material slot vanished"))
}
