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
    /// USA AttachData_Main275680/275EE0/276070: loaded raw or retained decoded
    /// data is attachable; ordinary status2 is not.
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
    /// USA SwapBgData274DC8..274EBC. A busy owner makes this call a no-op.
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

/// Command_47 0x2D56B8..0x2D56D8: bits 4..5 call
/// `CBackGround::SetLightShadowEnable(mode - 1, name)` 0x274070 with the same
/// name as the visibility half. It writes `CLight+0x28C`, the shadow-casting
/// byte `CSsfHandler::CreateTree` 0x23BAD4 seeded from TGIL `+0x39`. A name
/// selects the first light `SearchLight` 0x239C60 finds (`StrnCmp` over 16
/// bytes); no name walks every light through `SearchNext` 0x239340.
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

    /// `StrnCmp(name, light, 16)`: equal through the first NUL or 16 bytes.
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
    /// The `applied` count of each slot's last handler-wide SetNoRenderFlag
    /// 239020 (AttachData_Main 275920, SetBgDisp 274328).
    display_order: [u64; 4],
    /// Each slot's last ChangeBgZone 273BE0: the zone it stored at slot +8
    /// (DeleteData 2752A0 clears it) and its `applied` count.
    zones: [Option<(u8, u64)>; 4],
    applied: u64,
    dropped: u64,
}

/// ChangeBgZone 273C74..273CF0: the name starts "Zone" (strncmp 4) and one
/// character after it, before '_' or byte 16, minus '0' as a signed byte
/// equals the zone. GetName 2391E0 pads with NULs, which never match.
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

    /// Record one executed SetLightShadowEnable, in order, under `limit`.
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

    /// ChangeBgZone 273BE0 as CharacterControlByJoyPad 388BC8 calls it, with
    /// alpha 0.0: every "Zone" object of the slot shows when it names `zone`
    /// and otherwise takes no-render (273D00..273D18), and slot +8 takes
    /// `zone` (273DB8).
    pub fn change_zone(&mut self, slot: usize, zone: u8) {
        self.applied = self.applied.saturating_add(1);
        if let Some(entry) = self.zones.get_mut(slot) {
            *entry = Some((zone, self.applied));
        }
    }

    /// Slot +8, the zone ChangeBgZone last stored (0 from DeleteData).
    #[must_use]
    pub fn zone(&self, slot: usize) -> u8 {
        self.zones
            .get(slot)
            .copied()
            .flatten()
            .map_or(0, |(zone, _)| zone)
    }

    /// Bit 0 of one slot object's `+0x6C`. SetNoRenderFlag 239020 writes it
    /// on categories 0/2/3 except type 0x17, sending type 0x0A to its +0x3E4
    /// engine instead; ChangeBgZone writes every "Zone" object. Each writes
    /// its whole set, so the later of the two holds; CreateTree leaves 0.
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

    /// A "Zone" object's bit 0 from the slot's last ChangeBgZone, when that
    /// call is later than the slot's last SetNoRenderFlag (the renderer's
    /// whole-map display path answers the rest).
    #[must_use]
    pub fn zone_hidden(&self, slot: usize, name: &[u8]) -> Option<bool> {
        self.zone_no_render(slot, name)
            .filter(|_| self.zone_after_display(slot))
    }

    /// The slot's display write hid every object, and a later ChangeBgZone
    /// rewrote the "Zone" objects' bit 0: the slot no longer draws or hides
    /// as a whole, but per object.
    #[must_use]
    pub fn zone_overrides_display(&self, slot: usize) -> bool {
        self.display(slot) == Some(false) && self.zone_after_display(slot)
    }

    /// The slot's last ChangeBgZone zone and whether it follows the slot's
    /// last SetNoRenderFlag, for state digests.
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

    #[must_use]
    pub fn resolved(&self, slot: u8, node_name: &[u8]) -> Option<f32> {
        self.ops
            .iter()
            .rfind(|op| op.slot == slot && op.matches(node_name))
            .map(|op| op.value)
    }
    /// Names the current state hides, in request order.
    #[must_use]
    pub fn hidden(&self, slot: u8) -> Vec<&[u8]> {
        self.ops
            .iter()
            .filter(|op| op.slot == slot && op.value < 0.5)
            .map(VisibilityRequest::prefix)
            .collect()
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

/// Command_49 (USA 2D5430): `CRadiLandscape::SetPosition` (2B3C40) writes
/// the displayed landscape's group header +8..+0x10, the origin GetHeight
/// and SearchCrossLine subtract (an attached group's query overwrites it
/// from its object).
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
/// argument's low two bits (GetGroupHeader 2B3D30).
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
    /// Command_49 header origins, last writer per group; they live with the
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

    pub fn clear(&mut self) {
        self.ops.clear();
        self.positions.clear();
    }
}

/// Command40 masks the authored operand before optional event-value lookup.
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

/// A transparency, palette-morph or visibility arm. An absent start is the
/// native -1.0, which the One overloads read as "from the object's value".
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
    /// The other four arms, in the order 2D4EB0..2D50A8 reads them. The stop
    /// arm (2D50B8) reads no element operand, so they are `None` for a stop.
    pub transparency: Option<BackgroundScalarRateArm>,
    pub scale: Option<BackgroundScaleRateArm>,
    pub palette_morph: Option<BackgroundScalarRateArm>,
    pub visibility: Option<BackgroundScalarRateArm>,
    /// The non-colour element bits, which the unnamed (whole-background) path
    /// does not run, so a caller reports them by name: `(b0 & TRANSPARENT,
    /// b1 & SCALE, b1 & PALETTE_MORPH, b2 & VISIBILITY)` as one mask in that
    /// order (bits 0..3).
    pub unowned_elements: u8,
    /// The stop arm's selections (2D50B8..2D5218), when the rate is negative.
    pub stop_elements: Option<BackgroundAutoRateStop>,
}

/// Command_4d's stop arm: each selected kind calls
/// `CAutoRateManager::StopAnimElement(kind, mask, NULL)` (26DA60) on the
/// background manager, which deletes every element of that kind (and of
/// that index, when one is given) whatever object it plays on. The selectors
/// are the play form's "has start" bits.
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

/// [`command_4d`] with `GetEventValueForScript(word1 & 0xFFFF)` (2D4D58)
/// already resolved for an argument-bit-4 command.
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
        reason = "cvt.s.w is exactly this conversion (0x002F3A24)"
    )]
    let duration = rate as i32 as f32;
    // 2D4DDC: a negative rate branches to the stop arm before any element.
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
    // 2D4D98: name mode 1 points at the four words after the rate.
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
    // 2D4DC0..2D4E00: arg bit 3 -> 0x04000000, byte 3 bit 6 -> 0x02000000,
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
    // 2D4EB0: PlayTransparentAnim(flags | b0 bit 7, b1 & 3, ...).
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
    // 2D4F28: PlayScaleAnim(flags | b1 bit 4 | 0xE, start?, target).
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
    // 2D4FD8: PlayPaletteMorphAnim(flags | b1 bit 7, word after target, ...).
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
    // 2D5048: PlayVisibilityAnim(flags | b2 bit 2, start?, target).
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
