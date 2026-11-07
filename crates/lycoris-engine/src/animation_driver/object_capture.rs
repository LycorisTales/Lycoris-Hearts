use super::{ActorPose, CapturedEntryStamp, PoseSnapshot};
use crate::animation_colour::{
    ColourObjectId, ControllerInterface, ControllerTarget, ModelColourState,
};
use lycoris_formats::{chain, ssf};
use std::io;

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ObjectFieldValues {
    pub target_roll_214: Option<f32>,
    pub visibility_200: Option<f32>,
    pub object_260: Option<f32>,
    /// `+0x6C` bit 0x20: SetVisibility 1CE870 keeps bit 0x40 (`< 0.5`).
    /// CreateTree sets it from SSF attribute 8 (23B218 / 23B690 / 23C064 /
    /// 23C208); PlayVisibilityAnimOne 26EAF4 / 26EB44 sets it for good.
    pub visibility_gate_6c: Option<bool>,
    /// `+0x20C` bit 0x200: SetVisibility multiplies by the parent's
    /// GetInheritVisibility 1CE910. SetStandardParameter 2328F4 copies it
    /// from SSF +0x14; PlayVisibilityAnimOne's immediate arm (26EB28) clears it.
    pub inherit_visibility_20c: Option<bool>,
    /// `+0x6C` bit 0x40 as CSsfHandler2::SetVisibility 312B04 / 312838 last
    /// forced it (GetInheritVisibility < 0.5) without the gate. Run 219160
    /// recomputes it only while bit 0x20 is set; CreateTree leaves it clear.
    pub hidden_6c_40: Option<bool>,
}

impl ObjectFieldValues {
    fn slot(&mut self, type_id: i16) -> Option<&mut Option<f32>> {
        match type_id {
            16..=21 => Some(&mut self.target_roll_214),
            22..=24 => Some(&mut self.visibility_200),
            45..=47 => Some(&mut self.object_260),
            _ => None,
        }
    }
    fn value(&self, type_id: i16) -> Option<f32> {
        match type_id {
            16..=21 => self.target_roll_214,
            22..=24 => self.visibility_200,
            45..=47 => self.object_260,
            _ => None,
        }
    }
}

/// Constructor fields of ordinary FSS objects, keyed by the exact source
/// tree/node identity. Unknown classes and conditional stores remain absent.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ObjectFieldSeed {
    pub object: ColourObjectId,
    pub values: ObjectFieldValues,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ObjectFieldLayout {
    pub seeds: Vec<ObjectFieldSeed>,
}

impl ObjectFieldLayout {
    pub fn from_package(package: &[u8]) -> io::Result<Self> {
        let segments = chain::segments(package, 65_536)?;
        let mut seeds = Vec::new();
        for tree_segment in segments.iter().filter(|segment| segment.magic == *b"FSS\0") {
            let tree = ssf::parse(tree_segment, 65_536, 65_536)?;
            for (index, node) in tree.nodes.iter().enumerate() {
                let mut values = match (node.category(), node.node_type()) {
                    (3, 0) => ObjectFieldValues {
                        visibility_200: Some(1.0),
                        ..ObjectFieldValues::default()
                    },

                    (0 | 2, 1 | 8 | 9) => ObjectFieldValues {
                        visibility_200: Some(node.floats::<1>(0x20)?[0]),
                        ..ObjectFieldValues::default()
                    },

                    (0 | 2, 10) => ObjectFieldValues {
                        visibility_200: Some(1.0),
                        ..ObjectFieldValues::default()
                    },

                    (0 | 2, 3) => {
                        let mut fields = ObjectFieldValues {
                            visibility_200: Some(1.0),
                            target_roll_214: Some(0.0),
                            object_260: None,
                            ..ObjectFieldValues::default()
                        };
                        if let Some(segment_index) = node.referenced_segment(&segments)?
                            && segments[segment_index].magic == *b"RMAC"
                        {
                            let auxiliary = segments[segment_index]
                                .data
                                .get(0x10..0x18)
                                .ok_or_else(|| {
                                    io::Error::new(
                                        io::ErrorKind::InvalidData,
                                        "camera auxiliary record shorter than +0x18",
                                    )
                                })?;
                            fields.object_260 = Some(f32::from_bits(u32::from_le_bytes(
                                auxiliary[..4].try_into().unwrap(),
                            )));
                            if u32::from_le_bytes(auxiliary[4..8].try_into().unwrap()) != 0 {
                                fields.target_roll_214 = Some(node.floats::<1>(0x24)?[0]);
                            }
                        }
                        fields
                    }
                    _ => ObjectFieldValues::default(),
                };
                let word = |offset: usize| {
                    u32::from_le_bytes([
                        node.data[offset],
                        node.data[offset + 1],
                        node.data[offset + 2],
                        node.data[offset + 3],
                    ])
                };
                // CreateTree's type 1/8/9/6/10 branches OR 0x20 into +0x6C
                // for SSF+0x1C bit 3 (23B218, 23B690, 23C064, 23C208).
                values.visibility_gate_6c = Some(
                    matches!(node.category(), 0 | 2)
                        && matches!(node.node_type(), 1 | 6 | 8 | 9 | 10)
                        && word(0x1c) & 8 != 0,
                );
                // Category 3 stores +0x20C = 0 (23A95C); the others take SSF
                // +0x14 through SetStandardParameter (2328EC..2328F4).
                values.inherit_visibility_20c =
                    Some(node.category() != 3 && word(0x14) & 0x200 != 0);
                seeds.try_reserve(1).map_err(io::Error::other)?;
                seeds.push(ObjectFieldSeed {
                    object: ColourObjectId {
                        tree_offset: tree_segment.offset,
                        node: index,
                    },
                    values,
                });
            }
        }
        Ok(Self { seeds })
    }
}

impl PoseSnapshot {
    /// Install proven constructor fields only for a newly prepared selected
    /// model. A previously written live field survives repeated preparation.
    pub fn seed_object_fields(
        &mut self,
        layout: &ObjectFieldLayout,
        model: &ModelColourState,
    ) -> io::Result<()> {
        if !self.matches_model(model) {
            return Err(io::Error::other(
                "object constructor model/snapshot identity mismatch",
            ));
        }
        for (node, owner) in model.layout.nodes.iter().enumerate() {
            let Some(seed) = layout.seeds.iter().find(|seed| seed.object == owner.object) else {
                continue;
            };
            let fields = &mut self.object_fields[node];
            if fields.target_roll_214.is_none() {
                fields.target_roll_214 = seed.values.target_roll_214;
            }
            if fields.visibility_200.is_none() {
                fields.visibility_200 = seed.values.visibility_200;
            }
            if fields.object_260.is_none() {
                fields.object_260 = seed.values.object_260;
            }
            if fields.visibility_gate_6c.is_none() {
                fields.visibility_gate_6c = seed.values.visibility_gate_6c;
            }
            if fields.inherit_visibility_20c.is_none() {
                fields.inherit_visibility_20c = seed.values.inherit_visibility_20c;
            }
        }
        Ok(())
    }
    pub fn object_fields(&self, node: usize) -> Option<ObjectFieldValues> {
        self.object_fields.get(node).copied()
    }

    pub fn object_visibility(
        &self,
        model: &ModelColourState,
        node: u32,
    ) -> io::Result<Option<f32>> {
        if !self.matches_model(model) {
            return Err(io::Error::other(
                "visibility read model/snapshot identity mismatch",
            ));
        }
        let index = usize::try_from(node)
            .map_err(|_| io::Error::other("visibility node ordinal outside model"))?;
        model
            .layout
            .nodes
            .get(index)
            .ok_or_else(|| io::Error::other("visibility node ordinal outside model"))?;
        Ok(self
            .object_fields
            .get(index)
            .ok_or_else(|| io::Error::other("visibility node outside object fields"))?
            .visibility_200)
    }

    pub fn write_visibility_for_node(
        &mut self,
        model: &ModelColourState,
        node: u32,
        value: f32,
    ) -> io::Result<()> {
        if !self.matches_model(model) {
            return Err(io::Error::other(
                "visibility write model/snapshot identity mismatch",
            ));
        }
        let index = usize::try_from(node)
            .map_err(|_| io::Error::other("visibility node ordinal outside model"))?;
        model
            .layout
            .nodes
            .get(index)
            .ok_or_else(|| io::Error::other("visibility node ordinal outside model"))?;
        let fields = self
            .object_fields
            .get_mut(index)
            .ok_or_else(|| io::Error::other("visibility node outside object fields"))?;
        fields.visibility_200 = Some(value);
        Ok(())
    }

    /// CSsfHandler2::SetVisibility 3128E0's per-object store: SetVisibility
    /// 1CE870 writes `+0x200`, then bit 0x40 is forced from the inherited
    /// value whatever the gate (312AE4..312B20, 312818..312850).
    pub fn force_visibility_for_node(
        &mut self,
        model: &ModelColourState,
        node: u32,
        value: f32,
        hidden: bool,
    ) -> io::Result<()> {
        self.write_visibility_for_node(model, node, value)?;
        let index = usize::try_from(node)
            .map_err(|_| io::Error::other("visibility node ordinal outside model"))?;
        self.object_fields
            .get_mut(index)
            .ok_or_else(|| io::Error::other("visibility node outside object fields"))?
            .hidden_6c_40 = Some(hidden);
        Ok(())
    }

    /// CAutoRateManager::PlayVisibilityAnimOne 26E8D0 on an object it
    /// started: `+6C |= 0x20` (26EAF4 / 26EB44), and the immediate arm also
    /// clears `+0x20C` bit 0x200 (26EB28..26EB3C).
    pub fn mark_visibility_animation(&mut self, node: usize, immediate: bool) -> bool {
        let Some(fields) = self.object_fields.get_mut(node) else {
            return false;
        };
        fields.visibility_gate_6c = Some(true);
        if immediate {
            fields.inherit_visibility_20c = Some(false);
        }
        true
    }

    pub fn apply_object_writes(
        &mut self,
        pose: &ActorPose,
        model: &ModelColourState,
        sub: bool,
    ) -> io::Result<()> {
        if !self.matches_model(model) {
            return Err(io::Error::other(
                "object-field model/snapshot identity mismatch",
            ));
        }
        let entries = (if sub {
            &model.sub_entries
        } else {
            &model.main_entries
        })
        .as_ref()
        .ok_or_else(|| io::Error::other("object-field controller entries unavailable"))?;
        let mut previous = None;
        for write in pose.object_writes() {
            let key = (write.track, write.channel);
            if previous.is_some_and(|prior| key <= prior) {
                return Err(io::Error::other(
                    "object-field writes outside native entry order",
                ));
            }
            previous = Some(key);
            let entry = entries
                .iter()
                .find(|entry| (entry.track, entry.channel) == key)
                .ok_or_else(|| io::Error::other("object-field write has no controller entry"))?;
            if !matches!(write.type_id, 16..=24 | 45..=47) {
                return Err(io::Error::other("object-field write type unqualified"));
            }
            let node = match (entry.interface, entry.target) {
                (ControllerInterface::Absent, _) | (_, ControllerTarget::Absent) => None,
                (ControllerInterface::Present, ControllerTarget::Node(node)) => Some(node),
                _ => return Err(io::Error::other("object-field destination unqualified")),
            };
            if let Some(node) = node {
                if node >= self.object_fields.len() {
                    return Err(io::Error::other("object-field target outside model"));
                }
            }
        }
        for write in pose.object_writes() {
            let entry = entries
                .iter()
                .find(|entry| (entry.track, entry.channel) == (write.track, write.channel))
                .expect("preflighted controller entry");
            if let (ControllerInterface::Present, ControllerTarget::Node(node)) =
                (entry.interface, entry.target)
            {
                *self.object_fields[node]
                    .slot(write.type_id)
                    .expect("preflighted type") = Some(write.value);
            }
        }
        Ok(())
    }

    pub fn freeze_object_stamps(
        &mut self,
        model: &ModelColourState,
        targets: &[Option<usize>],
    ) -> io::Result<()> {
        let entries = model
            .main_entries
            .as_ref()
            .ok_or_else(|| io::Error::other("object capture controller entries unavailable"))?;
        let tracks = model
            .main_tracks
            .as_ref()
            .ok_or_else(|| io::Error::other("object capture controller tracks unavailable"))?;
        if entries.len() != targets.len() {
            return Err(io::Error::other(
                "object capture entry/target count mismatch",
            ));
        }
        for (entry, target) in entries.iter().zip(targets) {
            let channel = tracks
                .get(entry.track)
                .and_then(|track| track.channels.get(entry.channel))
                .ok_or_else(|| io::Error::other("object capture entry outside tracks"))?;
            if !matches!(channel.type_id, 16..=24 | 45..=47)
                || entry.interface != ControllerInterface::Present
            {
                continue;
            }
            let Some(node) = *target else { continue };
            let value = self
                .object_fields
                .get(node)
                .ok_or_else(|| io::Error::other("object capture target outside model"))?
                .value(channel.type_id);
            if value.is_some() {
                if self
                    .capture_stamps
                    .as_ref()
                    .and_then(|rows| rows.get(entry.track))
                    .and_then(|row| row.get(entry.channel))
                    .is_none()
                {
                    return Err(io::Error::other("object capture stamp row absent"));
                }
            }
        }
        for (entry, target) in entries.iter().zip(targets) {
            let Some(node) = *target else { continue };
            let channel = &tracks[entry.track].channels[entry.channel];
            if matches!(channel.type_id, 16..=24 | 45..=47)
                && entry.interface == ControllerInterface::Present
                && let Some(value) = self.object_fields[node].value(channel.type_id)
            {
                self.set_capture_stamp(
                    entry.track,
                    entry.channel,
                    CapturedEntryStamp::Scalar(value),
                )?;
            }
        }
        Ok(())
    }

    pub(crate) fn fold_object_digest(&self, fold: &mut impl FnMut(u32)) {
        fold(self.object_fields.len() as u32);
        for fields in &self.object_fields {
            for value in [
                fields.target_roll_214,
                fields.visibility_200,
                fields.object_260,
            ] {
                fold(u32::from(value.is_some()));
                if let Some(value) = value {
                    fold(value.to_bits());
                }
            }
            // The +6C/+20C visibility bits only once a writer has run.
            if fields.visibility_gate_6c.is_some() || fields.inherit_visibility_20c.is_some() {
                fold(0x6c20_020c);
                for flag in [fields.visibility_gate_6c, fields.inherit_visibility_20c] {
                    fold(flag.map_or(2, u32::from));
                }
            }
            // The forced bit 0x40, once CSsfHandler2::SetVisibility wrote it.
            if let Some(hidden) = fields.hidden_6c_40 {
                fold(0x6c40_0000 | u32::from(hidden));
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/animation_driver/object_capture/tests.rs"]
mod tests;
