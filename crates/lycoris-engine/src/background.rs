//! Script background requests; file/scene loading remains an owner operation.
use lycoris_formats::{evd::Instruction, reader::Reader};
use std::io;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct BackgroundSlot<T> {
    pub map: u16,
    pub status: u16,
    pub flags: u8,
    pub resource: Option<T>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct BackgroundSlots<T> {
    slots: [BackgroundSlot<T>; 4],
}

impl<T> BackgroundSlots<T> {
    pub fn from_slots(slots: [BackgroundSlot<T>; 4]) -> Self {
        Self { slots }
    }
    pub fn slots(&self) -> &[BackgroundSlot<T>; 4] {
        &self.slots
    }
    /// Host entry reconstruction has already prepared these exact bytes.
    pub fn mark_prepared(&mut self, index: usize) {
        if let Some(slot) = self.slots.get_mut(index)
            && slot.resource.is_some()
            && slot.status & 3 != 0
        {
            slot.status = 4;
        }
    }
    /// Attaching the main data: loaded raw or retained decoded data is
    /// attachable; ordinary status 2 is not.
    pub fn attach_main(&mut self, index: usize) -> bool {
        let Some(slot) = self.slots.get_mut(index) else {
            return false;
        };
        if slot.status & 0x40 != 0 {
            return true;
        }
        if slot.status & 0x2004 == 0 {
            return false;
        }
        slot.status = (slot.status & !0x2004) | 0x40;
        true
    }
    /// Swaps the background data. A busy owner makes this call a no-op.
    pub fn swap_bg_data(&mut self, selected: usize, delete_current: bool) -> bool {
        if selected == 0
            || selected >= self.slots.len()
            || self.slots[0].status & 3 != 0
            || self.slots[selected].status & 3 != 0
        {
            return false;
        }
        if delete_current {
            self.slots[0] = BackgroundSlot {
                map: 0,
                status: 0,
                flags: 0,
                resource: None,
            };
        } else if self.slots[0].status & 0x40 != 0 {
            self.slots[0].status = 0x2000;
        }
        self.slots.swap(0, selected);
        true
    }

    pub fn swap(&mut self, a: usize, b: usize) {
        if a != b && a < self.slots.len() && b < self.slots.len() {
            self.slots.swap(a, b);
        }
    }

    pub fn delete_data(
        &mut self,
        index: usize,
        mut teardown: impl FnMut(TeardownStage, &mut BackgroundSlot<T>) -> io::Result<()>,
    ) -> io::Result<i32> {
        let Some(slot) = self.slots.get_mut(index) else {
            return Ok(-1);
        };
        if slot.status == 0 {
            return Ok(0);
        }
        if slot.status & 0x40 != 0 {
            teardown(
                TeardownStage::Detach {
                    primary: index == 0,
                },
                slot,
            )?;
            slot.status = 0x2000;
        }
        teardown(TeardownStage::ReleaseFile, slot)?;
        if slot.status & 0x2040 != 0 {
            teardown(TeardownStage::ReleaseDecoded, slot)?;
        }
        teardown(TeardownStage::ReleaseRaw, slot)?;
        slot.resource = None;
        slot.map = 0;
        slot.status = 0;
        slot.flags = 0;
        Ok(0)
    }

    pub fn load_ordinary<F>(
        &mut self,
        request: BackgroundLoad,
        resolve: impl FnOnce(u32) -> io::Result<Option<F>>,
        delete: impl FnOnce(usize, &mut BackgroundSlot<T>) -> io::Result<()>,
        start: impl FnOnce(F) -> io::Result<LoadStart<T>>,
    ) -> io::Result<i32> {
        let index = usize::from(request.slot);
        let Some(slot) = self.slots.get_mut(index) else {
            return Ok(-1);
        };
        if u32::from(slot.map) == request.map && slot.status & 1 == 0 {
            slot.flags = (slot.flags & !2) | (u8::from(request.option) << 1);
            return Ok(1);
        }
        let Some(file) = resolve(request.map)? else {
            return Ok(-1);
        };
        delete(index, slot)?;
        slot.map = request.map as u16;
        slot.flags = (slot.flags & !2) | (u8::from(request.option) << 1);
        // Once deletion succeeds, no old resource can be reused on failure.
        slot.resource = None;
        slot.status = 1;
        match start(file)? {
            LoadStart::AllocationFailed => Ok(-1),
            LoadStart::Rejected => Ok(0),
            LoadStart::Started(resource) => {
                slot.resource = Some(resource);
                slot.status = 2;
                Ok(0)
            }
        }
    }

    pub fn poll_loads(
        &mut self,
        mut retry: impl FnMut(usize, &mut BackgroundSlot<T>) -> io::Result<()>,
        mut load_status: impl FnMut(&T) -> io::Result<u16>,
    ) -> io::Result<()> {
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if slot.status & 1 != 0 {
                retry(index, slot)?;
            } else if slot.status & 2 != 0 {
                let resource = slot.resource.as_ref().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("background slot {index} loading without resource"),
                    )
                })?;
                if load_status(resource)? & 4 != 0 {
                    slot.status = 4;
                }
            }
        }
        Ok(())
    }
}

pub enum LoadStart<T> {
    AllocationFailed,
    Rejected,
    Started(T),
}

/// Stages retain original engine ordering. These are ownership boundaries,
/// not substitutes for the required camera/script/audio/tree operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TeardownStage {
    /// Primary slot additionally clears environment, parents, cameras,
    /// scripts, talk, sound and manager arrays before common tree detachment.
    Detach {
        primary: bool,
    },
    ReleaseFile,
    /// Collision, landscape, RMF, scripts, extra/sound buffers, SAF then SSF.
    ReleaseDecoded,
    ReleaseRaw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BackgroundLoad {
    pub slot: u8,
    pub map: u32,
    pub option: bool,
}

pub const VISIBILITY_NAME_BYTES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum VisibilityTarget {
    Background,

    Named,

    DefaultObject,
}

impl VisibilityTarget {
    #[must_use]
    pub fn from_argument(argument: u8) -> Self {
        match (argument >> 6) & 3 {
            1 => Self::Named,
            2 => Self::DefaultObject,
            _ => Self::Background,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VisibilityRequest {
    pub slot: u8,
    pub target: VisibilityTarget,

    pub value: f32,
    pub with_children: bool,

    pub light_shadow_mode: Option<u8>,
    /// The name bytes, NUL padded, and how many of them `strncmp` compares.
    pub name: [u8; VISIBILITY_NAME_BYTES],
    pub name_len: usize,
}

impl VisibilityRequest {
    /// The compared prefix.
    #[must_use]
    pub fn prefix(&self) -> &[u8] {
        &self.name[..self.name_len]
    }

    #[must_use]
    pub fn matches(&self, node_name: &[u8]) -> bool {
        let prefix = self.prefix();
        if prefix.is_empty() {
            return true;
        }
        node_name.len() >= prefix.len() && &node_name[..prefix.len()] == prefix
    }
}

pub fn command_47(
    command: &crate::commands::DecodedCommand,
    default_object: Option<&[u8]>,
) -> io::Result<VisibilityRequest> {
    if command.opcode != 0x47 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected Command47",
        ));
    }
    let argument = command.argument;
    let target = VisibilityTarget::from_argument(argument);

    let mut operands = [0u8; VISIBILITY_NAME_BYTES];
    for (index, word) in command.operands.iter().take(4).enumerate() {
        operands[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    let source: &[u8] = match target {
        VisibilityTarget::Named => &operands,
        VisibilityTarget::DefaultObject => default_object.unwrap_or(&[]),
        VisibilityTarget::Background => &[],
    };
    let mut name = [0u8; VISIBILITY_NAME_BYTES];
    let mut name_len = 0;
    for (slot, byte) in name.iter_mut().zip(source) {
        if *byte == 0 {
            break;
        }
        *slot = *byte;
        name_len += 1;
    }
    let light_shadow_mode = match (argument >> 4) & 3 {
        0 => None,
        mode => Some(mode - 1),
    };
    Ok(VisibilityRequest {
        slot: 0,
        target,
        value: f32::from(u8::from(argument & 1 == 0)),
        with_children: (argument >> 1) & 1 == 1,
        light_shadow_mode,
        name,
        name_len,
    })
}

/// Command 0x47 bits 4..5 set a light's shadow casting to `mode - 1`, with the
/// same name as the visibility half. It writes the light's shadow-casting
/// byte, which the scene tree seeds from TGIL `+0x39`. A name selects the
/// first light whose name matches over 16 bytes; no name walks every light.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LightShadowRequest {
    pub value: u8,
    pub name: [u8; VISIBILITY_NAME_BYTES],
    pub name_len: usize,
}

impl LightShadowRequest {
    #[must_use]
    pub fn prefix(&self) -> &[u8] {
        &self.name[..self.name_len]
    }

    /// A bounded name compare: equal through the first NUL or 16 bytes.
    #[must_use]
    pub fn names(&self, light_name: &[u8]) -> bool {
        let light = &light_name[..light_name.len().min(VISIBILITY_NAME_BYTES)];
        let light = light
            .iter()
            .position(|&byte| byte == 0)
            .map_or(light, |end| &light[..end]);
        light == self.prefix()
    }

    /// Apply this request to a light list in manager order.
    pub fn apply<'a>(&self, lights: impl IntoIterator<Item = (&'a [u8], &'a mut bool)>) {
        let all = self.name_len == 0;
        for (name, casts_shadow) in lights {
            if all || self.names(name) {
                *casts_shadow = self.value != 0;
                if !all {
                    return;
                }
            }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BackgroundVisibility {
    ops: Vec<VisibilityRequest>,
    light_shadows: Vec<LightShadowRequest>,

    display: [Option<bool>; 4],
    /// The `applied` count of each slot's last handler-wide no-render write
    /// (from attaching the data or setting the background display).
    display_order: [u64; 4],
    /// Each slot's last zone change: the zone it stored in the slot (deleting
    /// the data clears it) and its `applied` count.
    zones: [Option<(u8, u64)>; 4],
    applied: u64,
    dropped: u64,
}

/// A zone object's name starts "Zone" (4 bytes compared) and one character
/// after it, before '_' or byte 16, minus '0' as a signed byte equals the
/// zone. Names are padded with NULs, which never match.
#[must_use]
pub fn zone_object(name: &[u8]) -> Option<&[u8]> {
    let name = &name[..name.len().min(16)];
    let end = name
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(name.len());
    name[..end].strip_prefix(b"Zone")
}

#[must_use]
pub fn zone_shows(digits: &[u8], zone: u8) -> bool {
    digits
        .iter()
        .take_while(|byte| **byte != b'_')
        .any(|byte| i32::from(byte.wrapping_sub(b'0') as i8) == i32::from(zone))
}

impl BackgroundVisibility {
    /// Heap bytes retained by the ordered request history.
    ///
    /// The struct header itself is charged by its owner. Checkpoints use this
    /// value for the separate 256 MiB budget, so the cloned allocation's
    /// capacity matters even when only a few rows are live.
    pub(crate) fn retained_bytes(&self) -> usize {
        self.ops.capacity() * std::mem::size_of::<VisibilityRequest>()
            + self.light_shadows.capacity() * std::mem::size_of::<LightShadowRequest>()
    }

    /// Record one executed light shadow-casting request, in order, under `limit`.
    pub fn push_light_shadow(
        &mut self,
        request: LightShadowRequest,
        limit: usize,
    ) -> io::Result<()> {
        self.applied = self.applied.saturating_add(1);
        if self.light_shadows.len() >= limit {
            self.dropped = self.dropped.saturating_add(1);
            return Ok(());
        }
        self.light_shadows
            .try_reserve(1)
            .map_err(io::Error::other)?;
        self.light_shadows.push(request);
        Ok(())
    }

    #[must_use]
    pub fn light_shadows(&self) -> &[LightShadowRequest] {
        &self.light_shadows
    }

    /// Record one executed named request. `limit` bounds the retained history;
    /// a request past it still counts as applied and is reported as dropped,
    /// because the *state* it wrote is still the last value for its name.
    pub fn push(&mut self, request: VisibilityRequest, limit: usize) -> io::Result<()> {
        self.applied = self.applied.saturating_add(1);

        if self.ops.len() >= limit {
            self.dropped = self.dropped.saturating_add(1);
            return Ok(());
        }
        self.ops.try_reserve(1).map_err(io::Error::other)?;
        self.ops.push(request);
        Ok(())
    }

    pub fn set_display(&mut self, slot: usize, visible: bool) {
        self.applied = self.applied.saturating_add(1);
        if let Some(entry) = self.display.get_mut(slot) {
            *entry = Some(visible);
            self.display_order[slot] = self.applied;
        }
    }

    /// Restore the field owner's prior explicit display write, including
    /// absence when the source map install remains the authority.
    pub(crate) fn restore_display(&mut self, slot: usize, visible: Option<bool>) {
        if let Some(entry) = self.display.get_mut(slot) {
            *entry = visible;
            self.applied = self.applied.saturating_add(1);
            self.display_order[slot] = self.applied;
        }
    }

    /// The zone change as field control requests it, with alpha 0.0: every
    /// "Zone" object of the slot shows when it names `zone` and otherwise
    /// takes no-render, and the slot stores `zone`.
    pub fn change_zone(&mut self, slot: usize, zone: u8) {
        self.applied = self.applied.saturating_add(1);
        if let Some(entry) = self.zones.get_mut(slot) {
            *entry = Some((zone, self.applied));
        }
    }

    /// The zone the slot's last zone change stored (0 once the data is
    /// deleted).
    #[must_use]
    pub fn zone(&self, slot: usize) -> u8 {
        self.zones
            .get(slot)
            .copied()
            .flatten()
            .map_or(0, |(zone, _)| zone)
    }

    /// Bit 0 of one slot object's flags. The no-render write sets it on
    /// categories 0/2/3 except type 0x17, sending type 0x0A to its engine
    /// instead; the zone change writes every "Zone" object. Each writes its
    /// whole set, so the later of the two holds; a new tree leaves 0.
    #[must_use]
    pub fn object_no_render(&self, slot: usize, name: &[u8], category: u8, node_type: u8) -> bool {
        let displayed = matches!(category, 0 | 2 | 3) && !matches!(node_type, 0x17 | 0x0a);
        if let Some(hidden) = self.zone_no_render(slot, name)
            && (!displayed || self.zone_after_display(slot))
        {
            return hidden;
        }
        displayed && self.display(slot) == Some(false)
    }

    /// A "Zone" object's bit 0 from the slot's last zone change, when that
    /// call is later than the slot's last no-render write (the renderer's
    /// whole-map display path answers the rest).
    #[must_use]
    pub fn zone_hidden(&self, slot: usize, name: &[u8]) -> Option<bool> {
        self.zone_no_render(slot, name)
            .filter(|_| self.zone_after_display(slot))
    }

    /// The slot's display write hid every object, and a later zone change
    /// rewrote the "Zone" objects' bit 0: the slot no longer draws or hides
    /// as a whole, but per object.
    #[must_use]
    pub fn zone_overrides_display(&self, slot: usize) -> bool {
        self.display(slot) == Some(false) && self.zone_after_display(slot)
    }

    /// The slot's last zone change and whether it follows the slot's last
    /// no-render write, for state digests.
    #[must_use]
    pub fn zone_state(&self, slot: usize) -> Option<(u8, bool)> {
        let (zone, _) = self.zones.get(slot).copied().flatten()?;
        Some((zone, self.zone_after_display(slot)))
    }

    fn zone_no_render(&self, slot: usize, name: &[u8]) -> Option<bool> {
        let (zone, _) = self.zones.get(slot).copied().flatten()?;
        zone_object(name).map(|digits| !zone_shows(digits, zone))
    }

    fn zone_after_display(&self, slot: usize) -> bool {
        self.zones
            .get(slot)
            .copied()
            .flatten()
            .is_some_and(|(_, order)| order > self.display_order[slot])
    }

    #[must_use]
    pub fn display(&self, slot: usize) -> Option<bool> {
        self.display.get(slot).copied().flatten()
    }
    #[must_use]
    pub fn ops(&self) -> &[VisibilityRequest] {
        &self.ops
    }
    #[must_use]
    pub fn applied(&self) -> u64 {
        self.applied
    }
    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// The named requests in the order they were made.
    pub(crate) fn requests(&self) -> &[VisibilityRequest] {
        &self.ops
    }

    #[must_use]
    pub fn resolved(&self, slot: u8, node_name: &[u8]) -> Option<f32> {
        self.ops
            .iter()
            .rfind(|op| op.slot == slot && op.matches(node_name))
            .map(|op| op.value)
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LandscapeVisibilityRequest {
    pub slot: u8,
    pub kind: u8,
    pub id: u8,
    pub hidden: bool,
}

pub fn command_48(
    command: &crate::commands::DecodedCommand,
) -> io::Result<LandscapeVisibilityRequest> {
    if command.opcode != 0x48 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected Command48",
        ));
    }
    let word = command.operands.first().copied().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Command48 needs one operand word",
        )
    })?;
    Ok(LandscapeVisibilityRequest {
        slot: 0,
        kind: command.argument & 3,
        id: word as u8,
        hidden: command.argument & 0x80 != 0,
    })
}

/// The selectable landscape group write for group 0x5A + `index`: a set
/// mask bit opens it, a clear bit closes it.
#[must_use]
pub fn landscape_enable_request(index: u8, mask: u32) -> LandscapeVisibilityRequest {
    LandscapeVisibilityRequest {
        slot: 0,
        kind: 0,
        id: 0x5a_u8.wrapping_add(index),
        hidden: mask.checked_shr(u32::from(index)).unwrap_or(0) & 1 == 0,
    }
}

/// Command 0x49 sets the displayed landscape group's position, the origin
/// the height and crossing queries subtract (an attached group's query
/// overwrites it from its object).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LandscapePositionRequest {
    pub slot: u8,
    pub kind: u8,
    pub id: u8,
    pub position_bits: [u32; 3],
}

impl LandscapePositionRequest {
    #[must_use]
    pub fn position(&self) -> [f32; 3] {
        self.position_bits.map(f32::from_bits)
    }
}

/// Word 0 byte 0 is the group id, words 1..3 the position; the kind is the
/// argument's low two bits.
pub fn command_49(
    command: &crate::commands::DecodedCommand,
) -> io::Result<LandscapePositionRequest> {
    if command.opcode != 0x49 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected Command49",
        ));
    }
    let word = |index: usize| {
        command.operands.get(index).copied().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Command49 needs four operand words",
            )
        })
    };
    Ok(LandscapePositionRequest {
        slot: 0,
        kind: command.argument & 3,
        id: word(0)? as u8,
        position_bits: [word(1)?, word(2)?, word(3)?],
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LandscapeVisibility {
    ops: Vec<LandscapeVisibilityRequest>,
    /// Command 0x49 header origins, last writer per group; they live with the
    /// landscape object and go with it on a map change, as the hidden bits do.
    positions: Vec<LandscapePositionRequest>,
}

impl LandscapeVisibility {
    /// Heap bytes retained by the compact last-writer table.
    pub(crate) fn retained_bytes(&self) -> usize {
        self.ops.capacity() * std::mem::size_of::<LandscapeVisibilityRequest>()
            + self.positions.capacity() * std::mem::size_of::<LandscapePositionRequest>()
    }

    pub fn push_position(
        &mut self,
        request: LandscapePositionRequest,
        limit: usize,
    ) -> io::Result<()> {
        if let Some(existing) = self
            .positions
            .iter_mut()
            .find(|op| op.slot == request.slot && op.kind == request.kind && op.id == request.id)
        {
            *existing = request;
            return Ok(());
        }
        if self.positions.len() < limit {
            self.positions.try_reserve(1).map_err(io::Error::other)?;
            self.positions.push(request);
        }
        Ok(())
    }

    #[must_use]
    pub fn positions(&self) -> &[LandscapePositionRequest] {
        &self.positions
    }

    pub fn push(&mut self, request: LandscapeVisibilityRequest, limit: usize) -> io::Result<()> {
        if let Some(existing) = self
            .ops
            .iter_mut()
            .find(|op| op.slot == request.slot && op.kind == request.kind && op.id == request.id)
        {
            *existing = request;
            return Ok(());
        }
        if self.ops.len() < limit {
            self.ops.try_reserve(1).map_err(io::Error::other)?;
            self.ops.push(request);
        }
        Ok(())
    }

    #[must_use]
    pub fn ops(&self) -> &[LandscapeVisibilityRequest] {
        &self.ops
    }

    /// The hidden bit of the last write to a group, if any.
    #[must_use]
    pub fn group_hidden(&self, slot: u8, kind: u8, id: u8) -> Option<bool> {
        self.ops
            .iter()
            .rev()
            .find(|op| op.slot == slot && op.kind == kind && op.id == id)
            .map(|op| op.hidden)
    }

    pub fn clear(&mut self) {
        self.ops.clear();
        self.positions.clear();
    }
}

/// Whether tree creation makes an object for an entry: categories 0 and 2 for
/// the listed types, category 1 for types 4 and 7, and every category 3 entry.
#[must_use]
pub fn visibility_object_present(category: u8, node_type: u8) -> bool {
    match category {
        0 | 2 => matches!(node_type, 1 | 2 | 3 | 5 | 6 | 8 | 9 | 0x0a..=0x21 | 0x40..=0x47),
        1 => matches!(node_type, 4 | 7),
        3 => true,
        _ => false,
    }
}

/// A particle emitter's engine as the visibility writers reach it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisibilityEngine {
    /// The object whose inherited visibility the engine multiplies.
    pub parent: Option<u32>,
    pub inherits: bool,
    /// The engine's 0x20 gate.
    pub gated: bool,
}

/// What a particle emitter entry hands the visibility writers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisibilityEmitter {
    /// Shares its partner's engine and takes no write of its own.
    pub together: bool,
    /// The non-together emitter whose engine a together emitter shares.
    pub partner: Option<u32>,
    /// The engine it made, if any.
    pub engine: Option<VisibilityEngine>,
}

/// One entry of slot 0's first FSS tree.
#[derive(Debug, Clone, PartialEq)]
pub struct VisibilityObject {
    pub name: [u8; VISIBILITY_NAME_BYTES],
    pub category: u8,
    pub node_type: u8,
    /// Tree creation made an object for the entry.
    pub present: bool,
    /// Modifier entries take no visibility call.
    pub modifier: bool,
    /// The tree parent, when it has an object.
    pub parent: Option<u32>,
    /// Flag bit 0x200: the object multiplies its parent's inherited visibility.
    pub inherits: bool,
    /// The 0x20 gate.
    pub gated: bool,
    /// The object's class recomputes bit 0x40 from its inherited visibility
    /// every Run while gated.
    pub renderer: bool,
    /// The visibility tree creation stores.
    pub stored: f32,
    /// The signed child count the child walk tests.
    pub child_count: i16,
    pub children: Vec<u32>,
    pub emitter: Option<VisibilityEmitter>,
}

impl VisibilityObject {
    /// An entry with no parent, no flags and a stored visibility of one.
    #[must_use]
    pub fn new(name: &[u8], category: u8, node_type: u8) -> Self {
        let mut bytes = [0; VISIBILITY_NAME_BYTES];
        for (slot, byte) in bytes.iter_mut().zip(name) {
            *slot = *byte;
        }
        Self {
            name: bytes,
            category,
            node_type,
            present: visibility_object_present(category, node_type),
            modifier: matches!(category, 0 | 2) && (0x40..=0x47).contains(&node_type),
            parent: None,
            inherits: false,
            gated: false,
            renderer: false,
            stored: 1.0,
            child_count: 0,
            children: Vec::new(),
            emitter: None,
        }
    }

    /// The name up to its first NUL.
    #[must_use]
    pub fn name(&self) -> &[u8] {
        let end = self
            .name
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(self.name.len());
        &self.name[..end]
    }

    /// The entry takes a named write: an emitter writes its own engine.
    fn takes_named_write(&self) -> bool {
        self.present
            && !self.modifier
            && self.node_type != 0x17
            && self
                .emitter
                .is_none_or(|emitter| !emitter.together && emitter.engine.is_some())
    }
}

/// One slot-0 landscape group and the object it attached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisibilityAttachment {
    pub kind: u8,
    pub id: u8,
    /// The group's authored bit 15.
    pub authored_hidden: bool,
    pub node: Option<u32>,
}

/// The background animation's per-object inputs for one Run.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VisibilityInputs {
    /// The sampled visibility where a track drives it.
    pub sampled: Vec<Option<f32>>,
    /// Runtime parent links that replace the tree parent.
    pub links: Vec<Option<u32>>,
    /// The auto rate's visibility; a rate also gates the object and stops its
    /// inheritance.
    pub rates: Vec<Option<f32>>,
}

impl VisibilityInputs {
    fn sampled(&self, node: usize) -> Option<f32> {
        self.sampled.get(node).copied().flatten()
    }

    fn rate(&self, node: usize) -> Option<f32> {
        self.rates.get(node).copied().flatten()
    }

    fn link(&self, node: usize) -> Option<u32> {
        self.links.get(node).copied().flatten()
    }

    fn armed(&self, node: usize) -> bool {
        self.rate(node).is_some()
    }

    /// The animation or a rate writes the object's visibility every Run.
    fn per_run(&self, node: usize) -> bool {
        self.sampled(node).is_some() || self.armed(node)
    }
}

/// One explicit visibility write: the value it stored and the bit 0x40 it
/// left.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ObjectVisibilityWrite {
    pub node: u32,
    /// The write reached an emitter's particle engine.
    pub engine: bool,
    pub value: f32,
    pub latch: bool,
    /// The background stage the write was made in.
    pub stage: u64,
}

/// The last explicit visibility write per object of slot 0's first tree:
/// named requests and landscape group writes, newest wins. The writes belong
/// to one map's tree.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ObjectVisibility {
    map: Option<u32>,
    /// Background stages run so far. The animation and the auto rates rewrite
    /// values once per stage, after the writes made in it.
    stage: u64,
    writes: Vec<ObjectVisibilityWrite>,
}

impl ObjectVisibility {
    pub(crate) fn retained_bytes(&self) -> usize {
        self.writes.capacity() * std::mem::size_of::<ObjectVisibilityWrite>()
    }

    #[must_use]
    pub fn map(&self) -> Option<u32> {
        self.map
    }

    #[must_use]
    pub fn stage(&self) -> u64 {
        self.stage
    }

    /// The writes on `map`'s tree; another map's writes are stale.
    #[must_use]
    pub fn writes_for(&self, map: u32) -> &[ObjectVisibilityWrite] {
        if self.map == Some(map) {
            &self.writes
        } else {
            &[]
        }
    }

    #[must_use]
    pub fn explicit(&self, map: u32, node: u32, engine: bool) -> Option<&ObjectVisibilityWrite> {
        self.writes_for(map)
            .iter()
            .find(|write| write.node == node && write.engine == engine)
    }

    /// Stores a write in the current stage, replacing the object's last one.
    /// A write on another map's tree drops the old map's writes.
    pub fn record(
        &mut self,
        map: u32,
        node: u32,
        engine: bool,
        value: f32,
        latch: bool,
    ) -> io::Result<()> {
        if self.map != Some(map) {
            self.writes.clear();
            self.map = Some(map);
        }
        let write = ObjectVisibilityWrite {
            node,
            engine,
            value,
            latch,
            stage: self.stage,
        };
        if let Some(existing) = self
            .writes
            .iter_mut()
            .find(|existing| existing.node == node && existing.engine == engine)
        {
            *existing = write;
            return Ok(());
        }
        self.writes.try_reserve(1).map_err(io::Error::other)?;
        self.writes.push(write);
        Ok(())
    }

    /// The background stage ran: its animation and rates are now newer than
    /// every write.
    pub fn advance_stage(&mut self) {
        self.stage = self.stage.wrapping_add(1);
    }

    /// A new tree starts from its creation and attach values.
    pub fn clear_writes(&mut self) {
        self.map = None;
        self.writes.clear();
    }

    pub fn fold_digest(&self, fold: &mut impl FnMut(u32)) {
        let Some(map) = self.map.filter(|_| !self.writes.is_empty()) else {
            return;
        };
        fold(0x4f56_0047);
        fold(map);
        for write in &self.writes {
            fold(write.node | (u32::from(write.engine) << 31));
            fold(write.value.to_bits());
            fold(u32::from(write.latch) | (u32::from(write.stage == self.stage) << 1));
        }
    }
}

fn visibility_error(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Slot 0's first FSS tree as the object visibility writers and the bit 0x40
/// rule read it.
#[derive(Debug, Clone, PartialEq)]
pub struct VisibilityTree {
    objects: Vec<VisibilityObject>,
    groups: Vec<VisibilityAttachment>,
    /// Each object's value and bit 0x40 before any explicit write.
    bases: Vec<(f32, bool)>,
    /// The objects a landscape group attached.
    seeded: Vec<bool>,
    /// No object is seeded or starts with bit 0x40.
    settled: bool,
    lod: Vec<crate::lod::LodGroup>,
}

/// One object's visibility as a picture draws it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ObjectVisibilityRow {
    /// The value an explicit write or an attach seed left, where it differs
    /// from the animation's or the file's.
    pub value: Option<f32>,
    pub hidden_40: bool,
    /// A renderer whose gate lets its inherited visibility, not bit 0x40,
    /// decide whether it draws.
    pub gated_renderer: bool,
}

/// The visibility state a landscape query reads.
#[derive(Debug, Clone, Copy)]
pub struct ObjectVisibilityView<'a> {
    pub requests: &'a BackgroundVisibility,
    pub landscape: &'a LandscapeVisibility,
    pub objects: &'a ObjectVisibility,
    /// The auto rate's visibility per object of slot 0's tree.
    pub rates: &'a [Option<f32>],
}

impl VisibilityTree {
    /// Seeds every object from its creation value, then from the landscape
    /// groups that attached it, in group order (a later group wins).
    pub fn from_objects(
        objects: Vec<VisibilityObject>,
        groups: Vec<VisibilityAttachment>,
    ) -> io::Result<Self> {
        let count = objects.len();
        let inside = |node: u32| (node as usize) < count;
        for object in &objects {
            let engine_parent = object
                .emitter
                .and_then(|emitter| emitter.engine)
                .and_then(|engine| engine.parent);
            let mut links = object
                .parent
                .into_iter()
                .chain(engine_parent)
                .chain(object.children.iter().copied());
            if !links.all(inside) {
                return Err(visibility_error("visibility link outside the tree"));
            }
            if let Some(partner) = object.emitter.and_then(|emitter| emitter.partner) {
                let shares = objects
                    .get(partner as usize)
                    .and_then(|partner| partner.emitter)
                    .is_some_and(|emitter| !emitter.together && emitter.engine.is_some());
                if !shares {
                    return Err(visibility_error("visibility link outside the tree"));
                }
            }
        }
        if !groups.iter().filter_map(|group| group.node).all(inside) {
            return Err(visibility_error("landscape attachment outside the tree"));
        }
        let mut seeded = Vec::new();
        seeded.try_reserve_exact(count).map_err(io::Error::other)?;
        seeded.resize(count, false);
        for node in groups.iter().filter_map(|group| group.node) {
            seeded[node as usize] = true;
        }
        let mut tree = Self {
            objects,
            groups,
            bases: Vec::new(),
            seeded,
            settled: false,
            lod: Vec::new(),
        };
        let none = VisibilityInputs::default();
        let mut chain = Vec::new();
        let mut values: Vec<f32> = tree.objects.iter().map(|object| object.stored).collect();
        let mut bases = Vec::new();
        bases.try_reserve_exact(count).map_err(io::Error::other)?;
        for (index, object) in tree.objects.iter().enumerate() {
            let current = |node: usize| values[node];
            // Type 1 sets its visibility before its parent link exists.
            let latch = object.gated
                && match object.node_type {
                    1 => object.stored < 0.5,
                    6 | 8 | 9 => {
                        tree.written_hidden(index, object.stored, &none, &current, &mut chain)?
                    }
                    _ => false,
                };
            bases.push((object.stored, latch));
        }
        for group in &tree.groups {
            let Some(node) = group.node else {
                continue;
            };
            let index = node as usize;
            let value = if group.authored_hidden { 0.0 } else { 1.0 };
            values[index] = value;
            let current = |node: usize| values[node];
            let latch = if tree.objects[index].gated {
                tree.written_hidden(index, value, &none, &current, &mut chain)?
            } else {
                group.authored_hidden
            };
            bases[index] = (value, latch);
        }
        tree.settled = !tree.seeded.contains(&true) && bases.iter().all(|base| !base.1);
        tree.bases = bases;
        Ok(tree)
    }

    #[must_use]
    pub fn objects(&self) -> &[VisibilityObject] {
        &self.objects
    }

    #[must_use]
    pub fn groups(&self) -> &[VisibilityAttachment] {
        &self.groups
    }

    /// The tree with its LOD groups; a group or member outside the tree is
    /// refused.
    pub fn with_lod_groups(mut self, groups: Vec<crate::lod::LodGroup>) -> io::Result<Self> {
        let count = self.objects.len();
        let inside = |node: &u32| (*node as usize) < count;
        for group in &groups {
            let mut members = group.levels.iter().flatten().chain(&group.never_shown);
            if !inside(&group.node_index) || !members.all(inside) {
                return Err(visibility_error("LOD member outside the tree"));
            }
        }
        self.lod = groups;
        Ok(self)
    }

    #[must_use]
    pub fn lod_groups(&self) -> &[crate::lod::LodGroup] {
        &self.lod
    }

    /// Heap bytes the tree retains.
    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        self.objects.capacity() * std::mem::size_of::<VisibilityObject>()
            + self
                .objects
                .iter()
                .map(|object| object.children.capacity() * std::mem::size_of::<u32>())
                .sum::<usize>()
            + self.groups.capacity() * std::mem::size_of::<VisibilityAttachment>()
            + self.bases.capacity() * std::mem::size_of::<(f32, bool)>()
            + self.seeded.capacity()
            + self.lod.capacity() * std::mem::size_of::<crate::lod::LodGroup>()
            + self
                .lod
                .iter()
                .map(crate::lod::LodGroup::retained_bytes)
                .sum::<usize>()
    }

    /// An object's value and bit 0x40 before any explicit write.
    #[must_use]
    pub fn base(&self, node: u32) -> Option<(f32, bool)> {
        self.bases.get(node as usize).copied()
    }

    /// A landscape group attached the object.
    #[must_use]
    pub fn seeded(&self, node: u32) -> bool {
        self.seeded.get(node as usize).copied().unwrap_or(false)
    }

    /// The object attached to the first group whose kind bits & 3 equal
    /// `kind` and whose id matches.
    #[must_use]
    pub fn attached_node(&self, kind: u8, id: u8) -> Option<u32> {
        self.groups
            .iter()
            .find(|group| group.kind & 3 == kind && group.id == id)
            .and_then(|group| group.node)
    }

    /// The first object whose name equals `name` through its NUL (16 bytes
    /// at most).
    #[must_use]
    pub fn find(&self, name: &[u8]) -> Option<u32> {
        let name = &name[..name.len().min(VISIBILITY_NAME_BYTES)];
        let end = name
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(name.len());
        self.objects
            .iter()
            .position(|object| object.name() == &name[..end])
            .map(|index| index as u32)
    }

    /// Whether the object's bit 0x40 reads the animation: an ungated object
    /// reads only its rate and its last write.
    #[must_use]
    pub fn needs_inputs(&self, node: u32) -> bool {
        self.objects
            .get(node as usize)
            .is_some_and(|object| object.gated)
    }

    /// No write on `map`'s tree, no seeded object and no object that starts
    /// with bit 0x40: every object draws as the file and animation say.
    #[must_use]
    pub fn quiet(&self, state: &ObjectVisibility, map: u32) -> bool {
        self.settled && state.writes_for(map).is_empty()
    }

    /// A renderer whose gate, authored or armed by a rate, makes it follow
    /// its inherited visibility every Run.
    #[must_use]
    pub fn gated_renderer(&self, node: u32, inputs: &VisibilityInputs) -> bool {
        let Some(object) = self.objects.get(node as usize) else {
            return false;
        };
        object.renderer && (object.gated || inputs.armed(node as usize))
    }

    /// The object whose engine an emitter runs: its own, or its partner's for
    /// an emitter that shares it.
    #[must_use]
    pub fn engine_node(&self, node: u32) -> Option<u32> {
        let emitter = self.objects.get(node as usize)?.emitter?;
        if emitter.together {
            emitter.partner
        } else {
            emitter.engine.map(|_| node)
        }
    }

    /// The object's visibility as the writers read it: a write made in this
    /// stage, else this Run's rate, else its animation, else an older write,
    /// else its creation or attach value.
    fn current(
        &self,
        node: usize,
        inputs: &VisibilityInputs,
        state: &ObjectVisibility,
        map: u32,
    ) -> f32 {
        let explicit = state.explicit(map, node as u32, false);
        if let Some(write) = explicit.filter(|write| write.stage == state.stage) {
            return write.value;
        }
        if let Some(value) = inputs.rate(node).or_else(|| inputs.sampled(node)) {
            return value;
        }
        match explicit {
            Some(write) => write.value,
            None => self.bases.get(node).map_or(1.0, |base| base.0),
        }
    }

    /// The parent an object multiplies: its runtime link, else its tree
    /// parent, while it inherits and the parent has an object. A rate stops
    /// the inheritance.
    fn inherit_parent(&self, node: usize, inputs: &VisibilityInputs) -> Option<usize> {
        let object = self.objects.get(node)?;
        if !object.inherits || inputs.armed(node) {
            return None;
        }
        let parent = inputs.link(node).or(object.parent)? as usize;
        self.objects
            .get(parent)
            .filter(|object| object.present)
            .map(|_| parent)
    }

    /// The object's value times its parent's inherited value, from the top of
    /// the chain down. `chain` is scratch.
    fn inherited(
        &self,
        node: usize,
        inputs: &VisibilityInputs,
        current: &dyn Fn(usize) -> f32,
        chain: &mut Vec<usize>,
    ) -> io::Result<f32> {
        chain.clear();
        chain.try_reserve(1).map_err(io::Error::other)?;
        chain.push(node);
        let mut at = node;
        while let Some(parent) = self.inherit_parent(at, inputs) {
            if chain.len() > self.objects.len() {
                return Err(visibility_error("cycle in visibility parent chain"));
            }
            chain.try_reserve(1).map_err(io::Error::other)?;
            chain.push(parent);
            at = parent;
        }
        let mut nodes = chain.iter().rev();
        let mut value = nodes.next().map_or(1.0, |&top| current(top));
        for &node in nodes {
            value = current(node) * value;
        }
        Ok(value)
    }

    /// The bit a gated object's own visibility write leaves: the value times
    /// its inherited visibility while it inherits from a parent, else the
    /// value alone. `current` already holds the value for `node`.
    fn written_hidden(
        &self,
        node: usize,
        value: f32,
        inputs: &VisibilityInputs,
        current: &dyn Fn(usize) -> f32,
        chain: &mut Vec<usize>,
    ) -> io::Result<bool> {
        let product = if self.inherit_parent(node, inputs).is_some() {
            value * self.inherited(node, inputs, current, chain)?
        } else {
            value
        };
        Ok(product < 0.5)
    }

    /// An engine's value times its parent's inherited value while it inherits.
    fn engine_inherited(
        &self,
        engine: VisibilityEngine,
        value: f32,
        inputs: &VisibilityInputs,
        current: &dyn Fn(usize) -> f32,
        chain: &mut Vec<usize>,
    ) -> io::Result<f32> {
        let parent = engine
            .parent
            .map(|parent| parent as usize)
            .filter(|&parent| {
                engine.inherits
                    && self
                        .objects
                        .get(parent)
                        .is_some_and(|object| object.present)
            });
        Ok(match parent {
            Some(parent) => value * self.inherited(parent, inputs, current, chain)?,
            None => value,
        })
    }

    /// Bit 0x40 of an object, or of an emitter's own engine, after the Run
    /// whose animation and rates `inputs` holds. A gated renderer follows its
    /// inherited visibility, a gated object the animation or a rate writes
    /// takes that write's bit, and anything else keeps its last write's bit.
    pub fn hidden_40(
        &self,
        node: u32,
        engine: bool,
        inputs: &VisibilityInputs,
        state: &ObjectVisibility,
        map: u32,
    ) -> io::Result<bool> {
        self.hidden_40_with(node, engine, inputs, state, map, &mut Vec::new())
    }

    fn hidden_40_with(
        &self,
        node: u32,
        engine: bool,
        inputs: &VisibilityInputs,
        state: &ObjectVisibility,
        map: u32,
        chain: &mut Vec<usize>,
    ) -> io::Result<bool> {
        let index = node as usize;
        let object = self
            .objects
            .get(index)
            .ok_or_else(|| visibility_error("visibility object outside the tree"))?;
        let current = |node: usize| self.current(node, inputs, state, map);
        if engine {
            let Some(own) = object.emitter.and_then(|emitter| emitter.engine) else {
                return Ok(false);
            };
            let explicit = state.explicit(map, node, true);
            if own.gated {
                let value = explicit.map_or(1.0, |write| write.value);
                return Ok(self.engine_inherited(own, value, inputs, &current, chain)? < 0.5);
            }
            return Ok(explicit.is_some_and(|write| write.latch));
        }
        let gated = object.gated || inputs.armed(index);
        if gated && object.renderer {
            return Ok(self.inherited(index, inputs, &current, chain)? < 0.5);
        }
        if gated && inputs.per_run(index) {
            return self.written_hidden(index, current(index), inputs, &current, chain);
        }
        Ok(match state.explicit(map, node, false) {
            Some(write) => write.latch,
            None => self.bases[index].1,
        })
    }

    /// Every object's row for one picture, in tree order. `out` is cleared
    /// first and reused.
    pub fn resolve(
        &self,
        inputs: &VisibilityInputs,
        state: &ObjectVisibility,
        map: u32,
        out: &mut Vec<ObjectVisibilityRow>,
    ) -> io::Result<()> {
        out.clear();
        out.try_reserve(self.objects.len())
            .map_err(io::Error::other)?;
        let mut chain = Vec::new();
        for (index, object) in self.objects.iter().enumerate() {
            let node = index as u32;
            let hidden_40 = self.hidden_40_with(node, false, inputs, state, map, &mut chain)?;
            // A rate's value reaches the picture through the rate rows.
            let written = self.seeded[index] || state.explicit(map, node, false).is_some();
            let current = self.current(index, inputs, state, map);
            let lane = inputs.sampled(index).unwrap_or(object.stored);
            let value = (written && !inputs.armed(index) && current != lane).then_some(current);
            out.push(ObjectVisibilityRow {
                value,
                hidden_40,
                gated_renderer: self.gated_renderer(node, inputs),
            });
        }
        Ok(())
    }

    /// Command 0x47's named request on this tree. Every entry is a candidate
    /// root: a root with children under a child request walks them, any other
    /// takes the value itself. Returns how many writes it made.
    pub fn resolve_named(
        &self,
        request: &VisibilityRequest,
        inputs: &VisibilityInputs,
        map: u32,
        state: &mut ObjectVisibility,
    ) -> io::Result<usize> {
        let mut chain = Vec::new();
        let mut writes = 0;
        for (index, object) in self.objects.iter().enumerate() {
            if object.category == 1
                || !object.takes_named_write()
                || !request.matches(object.name())
            {
                continue;
            }
            if request.with_children && object.child_count != 0 {
                writes += self.walk_named(index, request.value, inputs, map, state, &mut chain)?;
            } else {
                self.write_named(index, request.value, inputs, map, state, &mut chain)?;
                writes += 1;
            }
        }
        Ok(writes)
    }

    /// The child walk: the object, then its children depth first in
    /// child-array order. Entries that take no write are still walked
    /// through.
    fn walk_named(
        &self,
        root: usize,
        value: f32,
        inputs: &VisibilityInputs,
        map: u32,
        state: &mut ObjectVisibility,
        chain: &mut Vec<usize>,
    ) -> io::Result<usize> {
        let count = self.objects.len();
        let mut on_path = Vec::new();
        on_path.try_reserve_exact(count).map_err(io::Error::other)?;
        on_path.resize(count, false);
        let mut path: Vec<usize> = Vec::new();
        let mut stack = vec![(root, 0usize)];
        let mut visits = 0usize;
        let mut writes = 0;
        while let Some((index, depth)) = stack.pop() {
            if path.len() > depth {
                for left in path.drain(depth..) {
                    on_path[left] = false;
                }
            }
            if on_path[index] {
                return Err(visibility_error("FSS child arrays form a cycle"));
            }
            visits += 1;
            if visits > count.saturating_mul(count).max(1) {
                return Err(visibility_error("FSS child arrays list too many paths"));
            }
            on_path[index] = true;
            path.try_reserve(1).map_err(io::Error::other)?;
            path.push(index);
            let object = &self.objects[index];
            if object.takes_named_write() {
                self.write_named(index, value, inputs, map, state, chain)?;
                writes += 1;
            }
            stack
                .try_reserve(object.children.len())
                .map_err(io::Error::other)?;
            stack.extend(
                object
                    .children
                    .iter()
                    .rev()
                    .map(|&child| (child as usize, depth + 1)),
            );
        }
        Ok(writes)
    }

    /// Stores the value, then bit 0x40 from the inherited visibility at that
    /// moment, gated or not. An emitter writes its engine.
    fn write_named(
        &self,
        index: usize,
        value: f32,
        inputs: &VisibilityInputs,
        map: u32,
        state: &mut ObjectVisibility,
        chain: &mut Vec<usize>,
    ) -> io::Result<()> {
        let read: &ObjectVisibility = state;
        if let Some(emitter) = self.objects[index].emitter {
            let Some(engine) = emitter.engine else {
                return Ok(());
            };
            let current = |node: usize| self.current(node, inputs, read, map);
            let hidden = self.engine_inherited(engine, value, inputs, &current, chain)? < 0.5;
            return state.record(map, index as u32, true, value, hidden);
        }
        let current = |node: usize| {
            if node == index {
                value
            } else {
                self.current(node, inputs, read, map)
            }
        };
        let hidden = self.inherited(index, inputs, &current, chain)? < 0.5;
        state.record(map, index as u32, false, value, hidden)
    }

    /// A landscape group write on its attached object: bit 0x40 follows the
    /// group, then the object stores 0 or 1, which recomputes the bit of a
    /// gated object.
    pub fn write_attached(
        &self,
        node: u32,
        hidden: bool,
        inputs: &VisibilityInputs,
        map: u32,
        state: &mut ObjectVisibility,
    ) -> io::Result<()> {
        let index = node as usize;
        let object = self
            .objects
            .get(index)
            .ok_or_else(|| visibility_error("landscape attachment outside the tree"))?;
        let value = if hidden { 0.0 } else { 1.0 };
        let read: &ObjectVisibility = state;
        let latch = if object.gated || inputs.armed(index) {
            let current = |node: usize| {
                if node == index {
                    value
                } else {
                    self.current(node, inputs, read, map)
                }
            };
            self.written_hidden(index, value, inputs, &current, &mut Vec::new())?
        } else {
            hidden
        };
        state.record(map, node, false, value, latch)
    }
}

/// Command 0x40 masks the authored operand before optional event-value lookup.
/// The resolved value is passed at full width, including signed value bits.
pub fn command_40(
    command: &Instruction<'_>,
    resolve_value: impl FnOnce(u16) -> io::Result<u32>,
) -> io::Result<BackgroundLoad> {
    if command.opcode() != 0x40 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected Command40",
        ));
    }
    let operand = Reader::new(command.operands)
        .u32(0)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?
        as u16;
    let map = if command.argument() & 0x80 != 0 {
        resolve_value(operand)?
    } else {
        u32::from(operand)
    };
    Ok(BackgroundLoad {
        slot: command.argument() & 3,
        map,
        option: false,
    })
}

pub mod auto_rate_element {

    pub const COLOUR_HAS_START: u8 = 0x01;

    pub const COLOUR: u8 = 0x02;

    pub const COLOUR_FLAG_BIT0: u8 = 0x04;

    pub const TRANSPARENT: u8 = 0x40;
    /// Byte 0; the per-element flag bit 0 is byte 0 bit 7.
    pub const TRANSPARENT_HAS_START: u8 = 0x20;

    pub const SCALE: u8 = 0x08;
    /// Byte 1; the per-element flag bit 0 is byte 1 bit 4.
    pub const SCALE_HAS_START: u8 = 0x04;

    pub const PALETTE_MORPH: u8 = 0x40;
    /// Byte 1; the per-element flag bit 0 is byte 1 bit 7.
    pub const PALETTE_MORPH_HAS_START: u8 = 0x20;

    pub const VISIBILITY: u8 = 0x02;
    /// Byte 2; the per-element flag bit 0 is byte 2 bit 2.
    pub const VISIBILITY_HAS_START: u8 = 0x01;
}

/// A transparency, palette-morph or visibility arm. An absent start is
/// -1.0, which the single-object setters read as "from the object's value".
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BackgroundScalarRateArm {
    pub flags: u32,
    /// Transparency: the colour slot `b1 & 3`. Palette morph: the word read
    /// after the target. Visibility: unused (0).
    pub index: u32,
    pub from: f32,
    pub to: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BackgroundScaleRateArm {
    pub flags: u32,
    pub from: Option<[f32; 3]>,
    pub to: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BackgroundColourRateArm {
    pub flags: u32,

    pub index: u32,

    pub from: Option<[f32; 3]>,
    /// The destination colour rate.
    pub to: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BackgroundAutoRateRequest {
    pub duration: f32,

    pub stop: bool,

    pub name_mode: u8,
    /// Name mode 1's inline name: the four words after the rate word.
    pub name: Option<[u8; 16]>,
    /// The colour-rate arm, when byte 0 bit 1 is set.
    pub colour: Option<BackgroundColourRateArm>,
    /// The other four arms, in the order they are read. The stop arm reads no
    /// element operand, so they are `None` for a stop.
    pub transparency: Option<BackgroundScalarRateArm>,
    pub scale: Option<BackgroundScaleRateArm>,
    pub palette_morph: Option<BackgroundScalarRateArm>,
    pub visibility: Option<BackgroundScalarRateArm>,
    /// The non-colour element bits, which the unnamed (whole-background) path
    /// does not run, so a caller reports them by name: `(b0 & TRANSPARENT,
    /// b1 & SCALE, b1 & PALETTE_MORPH, b2 & VISIBILITY)` as one mask in that
    /// order (bits 0..3).
    pub unowned_elements: u8,
    /// The stop arm's selections, when the rate is negative.
    pub stop_elements: Option<BackgroundAutoRateStop>,
}

/// Command 0x4D's stop arm: each selected kind stops that animation element
/// on the background's auto-rate manager, which deletes every element of
/// that kind (and of that index, when one is given) whatever object it plays
/// on. The selectors are the play form's "has start" bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BackgroundAutoRateStop {
    /// Kind 1, byte 0 bit 0; `Some(index)` for a nonzero byte 0 bits 3..4.
    pub colour: Option<Option<u32>>,
    /// Kind 3, byte 0 bit 5; `Some(index)` for a nonzero byte 1 bits 0..1.
    pub transparency: Option<Option<u32>>,
    /// Kind 5, byte 1 bit 2.
    pub scale: bool,
    /// Kind 8, byte 1 bit 5.
    pub palette_morph: bool,
    /// Kind 7, byte 2 bit 0.
    pub visibility: bool,
}

impl BackgroundAutoRateStop {
    #[must_use]
    pub fn decode(word0: u32) -> Self {
        let [b0, b1, b2, _] = word0.to_le_bytes();
        let index = |value: u8| (value != 0).then_some(u32::from(value));
        Self {
            colour: (b0 & 0x01 != 0).then(|| index((b0 >> 3) & 3)),
            transparency: (b0 & 0x20 != 0).then(|| index(b1 & 3)),
            scale: b1 & 0x04 != 0,
            palette_morph: b1 & 0x20 != 0,
            visibility: b2 & 0x01 != 0,
        }
    }

    /// Apply the stops to one auto-rate manager's elements.
    pub fn apply(self, rates: &mut crate::auto_rate::CharaAutoRate) {
        if let Some(index) = self.colour {
            rates.stop_colour_rate(index);
        }
        if let Some(index) = self.transparency {
            rates.stop_transparency(index);
        }
        if self.scale {
            rates.stop_scale();
        }
        if self.palette_morph {
            rates.stop(None);
        }
        if self.visibility {
            rates.stop_visibility();
        }
    }
}

pub fn command_4d(
    command: &crate::commands::DecodedCommand,
) -> io::Result<BackgroundAutoRateRequest> {
    command_4d_with_event_value(command, None)
}

/// [`command_4d`] with the event value for `word1 & 0xFFFF` already resolved
/// for an argument-bit-4 command.
pub fn command_4d_with_event_value(
    command: &crate::commands::DecodedCommand,
    event_value: Option<u32>,
) -> io::Result<BackgroundAutoRateRequest> {
    if command.opcode != 0x4d {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected Command4d",
        ));
    }
    let word0 = *command.operands.first().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "opcode 0x4d has no element-selector word",
        )
    })?;
    let word1 = *command.operands.get(1).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "opcode 0x4d has no rate word")
    })?;
    let rate = if command.argument & 0x10 != 0 {
        event_value.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "opcode 0x4d takes its rate from get event value for script, which was not resolved",
            )
        })?
    } else {
        word1
    };
    let [b0, b1, b2, b3] = word0.to_le_bytes();
    // `cvt.s.w`: the word is a signed integer count of frames.
    #[expect(
        clippy::cast_precision_loss,
        reason = "cvt.s.w is exactly this conversion"
    )]
    let duration = rate as i32 as f32;
    // A negative rate branches to the stop arm before any element.
    let stop = duration < 0.;
    let name_mode = (command.argument >> 1) & 3;

    let mut cursor = 2 + if name_mode == 1 { 4 } else { 0 };
    let float_at = |index: usize| -> io::Result<f32> {
        let word = *command.operands.get(index).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "opcode 0x4d element reads past its operand words",
            )
        })?;
        let value = f32::from_bits(word);
        if value.is_finite() {
            Ok(value)
        } else {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "opcode 0x4d supplies a nonfinite rate lane",
            ))
        }
    };
    let vector_at = |index: usize| -> io::Result<[f32; 3]> {
        Ok([float_at(index)?, float_at(index + 1)?, float_at(index + 2)?])
    };
    // Name mode 1 points at the four words after the rate.
    let name = if name_mode == 1 {
        let words = command.operands.get(2..6).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "opcode 0x4d inline name reads past its operand words",
            )
        })?;
        let mut name = [0u8; 16];
        for (chunk, word) in name.chunks_exact_mut(4).zip(words) {
            chunk.copy_from_slice(&word.to_le_bytes());
        }
        Some(name)
    } else {
        None
    };
    // Arg bit 3 -> 0x04000000, byte 3 bit 6 -> 0x02000000,
    // byte 3 bit 4 -> 0x40, shared by every element's flags.
    let shared_flags = (u32::from((command.argument >> 3) & 1) << 26)
        | (u32::from((b3 >> 6) & 1) << 25)
        | (u32::from((b3 >> 4) & 1) << 6);
    let mut colour = None;
    if b0 & auto_rate_element::COLOUR != 0 && !stop {
        let from = if b0 & auto_rate_element::COLOUR_HAS_START != 0 {
            let start = [
                float_at(cursor)?,
                float_at(cursor + 1)?,
                float_at(cursor + 2)?,
            ];
            cursor += 3;
            Some(start)
        } else {
            None
        };
        let to = [
            float_at(cursor)?,
            float_at(cursor + 1)?,
            float_at(cursor + 2)?,
        ];
        let flags = shared_flags | u32::from((b0 >> 2) & 1) | 0xE;
        colour = Some(BackgroundColourRateArm {
            flags,
            index: u32::from((b0 >> 3) & 3),
            from,
            to,
        });
        cursor += 3;
    }
    // One optional start and a target; an absent start is -1.0 (0xBF800000).
    let scalar =
        |cursor: &mut usize, present: bool, has_start: bool| -> io::Result<Option<(f32, f32)>> {
            if !present || stop {
                return Ok(None);
            }
            let from = if has_start {
                *cursor += 1;
                float_at(*cursor - 1)?
            } else {
                -1.0
            };
            *cursor += 1;
            Ok(Some((from, float_at(*cursor - 1)?)))
        };
    // Transparency: (flags | b0 bit 7, index b1 & 3, ...).
    let transparency = scalar(
        &mut cursor,
        b0 & auto_rate_element::TRANSPARENT != 0,
        b0 & auto_rate_element::TRANSPARENT_HAS_START != 0,
    )?
    .map(|(from, to)| BackgroundScalarRateArm {
        flags: shared_flags | u32::from(b0 >> 7),
        index: u32::from(b1 & 3),
        from,
        to,
    });
    // Scale: (flags | b1 bit 4 | 0xE, start?, target).
    let mut scale = None;
    if b1 & auto_rate_element::SCALE != 0 && !stop {
        let from = if b1 & auto_rate_element::SCALE_HAS_START != 0 {
            cursor += 3;
            Some(vector_at(cursor - 3)?)
        } else {
            None
        };
        cursor += 3;
        scale = Some(BackgroundScaleRateArm {
            flags: shared_flags | u32::from((b1 >> 4) & 1) | 0xE,
            from,
            to: vector_at(cursor - 3)?,
        });
    }
    // Palette morph: (flags | b1 bit 7, word after target, ...).
    let palette_morph = match scalar(
        &mut cursor,
        b1 & auto_rate_element::PALETTE_MORPH != 0,
        b1 & auto_rate_element::PALETTE_MORPH_HAS_START != 0,
    )? {
        Some((from, to)) => {
            let index = *command.operands.get(cursor).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "opcode 0x4d palette morph reads past its operand words",
                )
            })?;
            cursor += 1;
            Some(BackgroundScalarRateArm {
                flags: shared_flags | u32::from(b1 >> 7),
                index,
                from,
                to,
            })
        }
        None => None,
    };
    // Visibility: (flags | b2 bit 2, start?, target).
    let visibility = scalar(
        &mut cursor,
        b2 & auto_rate_element::VISIBILITY != 0,
        b2 & auto_rate_element::VISIBILITY_HAS_START != 0,
    )?
    .map(|(from, to)| BackgroundScalarRateArm {
        flags: shared_flags | u32::from((b2 >> 2) & 1),
        index: 0,
        from,
        to,
    });
    let unowned_elements = u8::from(b0 & auto_rate_element::TRANSPARENT != 0)
        | (u8::from(b1 & auto_rate_element::SCALE != 0) << 1)
        | (u8::from(b1 & auto_rate_element::PALETTE_MORPH != 0) << 2)
        | (u8::from(b2 & auto_rate_element::VISIBILITY != 0) << 3);
    Ok(BackgroundAutoRateRequest {
        duration,
        stop,
        name_mode,
        name,
        colour,
        transparency,
        scale,
        palette_morph,
        visibility,
        unowned_elements: if stop { 0 } else { unowned_elements },
        stop_elements: stop.then(|| BackgroundAutoRateStop::decode(word0)),
    })
}

#[cfg(test)]
#[path = "../tests/unit/background/visibility_tests.rs"]
mod visibility_tests;
