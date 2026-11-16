use crate::movement::{AutoRate, write_key_lanes};

pub const PALETTE_MORPH_KIND: u8 = 2;

/// A palette play with this flag leaves a matching running record alone.
pub const FLAG_KEEP_RUNNING: u32 = 0x0100_0000;

/// One index's live palette-morph parameter.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PaletteMorphChannel {
    pub index: u32,

    pub value: f32,

    pub ramp: Option<AutoRate>,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CharaAutoRate {
    channels: Vec<PaletteMorphChannel>,
    colour: Vec<ColourRateChannel>,
    visibility: Vec<NodeVisibilityChannel>,
    scale: Vec<NodeScaleChannel>,
    named: Vec<NamedNodeRate>,
    /// Active manager records cloned by destination name search, in the
    /// manager's linked-list order. The `named` rows above remain copied renderer state.
    clone_records: Vec<ClonedRateRecord>,
    /// Next append index in the manager's single active list.
    next_sequence: u64,
    named_order: Vec<NamedRecordOrder>,
}

/// Per-renderer-object rates keyed by the selected model chain's FSS ordinal.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct NamedNodeRate {
    pub node: u32,
    pub rates: CharaAutoRate,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum NamedRateWrite {
    Palette {
        node: u32,
        index: u32,
        value: f32,
    },
    Colour {
        node: u32,
        index: u32,
        rgb: Option<[f32; 3]>,
        alpha: Option<f32>,
    },
    Visibility {
        node: u32,
        value: f32,
    },
    Scale {
        node: u32,
        value: [f32; 3],
    },
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
enum ClonedRateCurve {
    Palette {
        index: u32,
        ramp: AutoRate,
    },
    Colour {
        index: u32,
        ramp: crate::movement::VectorRate,
    },
    Transparency {
        index: u32,
        ramp: AutoRate,
    },
    Visibility {
        ramp: AutoRate,
    },
    Scale {
        ramp: crate::movement::VectorRate,
    },
}

impl ClonedRateCurve {
    fn key(&self) -> u32 {
        match self {
            Self::Palette { ramp, .. }
            | Self::Transparency { ramp, .. }
            | Self::Visibility { ramp } => ramp.key(),
            Self::Colour { ramp, .. } | Self::Scale { ramp } => ramp.key(),
        }
    }

    fn copies_to_clone(&self) -> bool {
        self.key() & crate::movement::RATE_KEY_CLONE_COPY != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
struct ClonedRateRecord {
    node: u32,
    curve: ClonedRateCurve,
    sequence: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct NamedRecordOrder {
    node: u32,
    kind: u8,
    index: u32,
    sequence: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NodeVisibilityChannel {
    pub node: u32,
    pub value: f32,
    pub ramp: Option<AutoRate>,
}

/// One hierarchy object's kind-5 Scale animation value.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NodeScaleChannel {
    pub node: u32,
    pub value: [f32; 3],
    pub ramp: Option<crate::movement::VectorRate>,
}

pub const SCALE_KIND: u8 = 5;

pub const VISIBILITY_KIND: u8 = 7;

pub const COLOUR_RATE_KIND: u8 = 3;

pub const COLOUR_FLAG_KEEP_RUNNING: u32 = 0x0100_0000;

pub const TRANSPARENT_KIND: u8 = 1;

pub const TRANSPARENT_FLAG_KEEP_RUNNING: u32 = 0x0100_0000;

/// The rate key a play gives its record: flags bit 0 picks the Hermite
/// curve, bits 1..3 name the colour or scale lanes, bit 6 loops the record
/// and bit 7 copies it to a clone of the character.
fn record_key(kind: u8, flags: u32) -> u32 {
    let mut curve = flags & 0xC1;
    if matches!(kind, COLOUR_RATE_KIND | SCALE_KIND) {
        curve |= ((flags >> 1) & 7) << 2;
    }
    curve << 8
}

/// A play meets a running record on the same object and index only when the
/// key bits it compares agree: the curve bit, and for colour and scale also
/// the first two lanes.
fn key_matches(kind: u8, record: u32, play: u32) -> bool {
    let mask = if matches!(kind, COLOUR_RATE_KIND | SCALE_KIND) {
        0x0f00
    } else {
        0x0100
    };
    (record ^ play) & mask == 0
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ColourRateChannel {
    pub index: u32,
    /// What the slot's lanes 0-2 hold now.
    pub value: [f32; 3],

    pub ramp: Option<crate::movement::VectorRate>,

    pub alpha: f32,

    pub alpha_ramp: Option<AutoRate>,
}

impl CharaAutoRate {
    /// Heap bytes retained by the palette-morph and programmable-colour rows.
    /// The owning struct header is charged separately by checkpoints.
    pub(crate) fn retained_bytes(&self) -> usize {
        self.channels.capacity() * std::mem::size_of::<PaletteMorphChannel>()
            + self.colour.capacity() * std::mem::size_of::<ColourRateChannel>()
            + self.visibility.capacity() * std::mem::size_of::<NodeVisibilityChannel>()
            + self.scale.capacity() * std::mem::size_of::<NodeScaleChannel>()
            + self.named.capacity() * std::mem::size_of::<NamedNodeRate>()
            + self
                .named
                .iter()
                .map(|row| row.rates.retained_bytes())
                .sum::<usize>()
            + self.clone_records.capacity() * std::mem::size_of::<ClonedRateRecord>()
            + self.named_order.capacity() * std::mem::size_of::<NamedRecordOrder>()
    }

    /// Every live channel, in the order they were first played.
    #[must_use]
    pub fn palette_morphs(&self) -> &[PaletteMorphChannel] {
        &self.channels
    }

    #[must_use]
    pub fn value(&self, index: u32) -> f32 {
        self.channels
            .iter()
            .find(|channel| channel.index == index)
            .map_or(0.0, |channel| channel.value)
    }

    #[must_use]
    pub fn is_working(&self, index: u32) -> bool {
        self.channels
            .iter()
            .any(|channel| channel.index == index && channel.ramp.is_some())
    }

    pub fn play_palette_morph(
        &mut self,
        flags: u32,
        index: u32,
        rate: f32,
        from: Option<f32>,
        to: f32,
    ) -> bool {
        let (held, released) = self.settle_linked_records(
            PALETTE_MORPH_KIND,
            index,
            flags,
            flags & FLAG_KEEP_RUNNING != 0,
        );
        let mut named_changed = released;
        for row in &mut self.named {
            if held.contains(&row.node) {
                continue;
            }
            named_changed |= row.rates.play_palette_morph(flags, index, rate, from, to);
        }

        if self.is_working(index) {
            if flags & FLAG_KEEP_RUNNING != 0 {
                return named_changed;
            }
            self.channels
                .iter_mut()
                .filter(|row| row.index == index)
                .for_each(|row| row.ramp = None);
        }

        let start = match from {
            Some(value) if value >= 0.0 => value,
            _ => self.value(index),
        };

        if start == to {
            return named_changed;
        }
        let Some(slot) = self.slot(index) else {
            return named_changed;
        };
        if rate <= 0.0 {
            slot.value = to;
            slot.ramp = None;
        } else {
            slot.value = start;
            let key = record_key(PALETTE_MORPH_KIND, flags);
            slot.ramp = Some(AutoRate::set_param(key, rate, start, to));
        }
        true
    }

    pub fn stop(&mut self, index: Option<u32>) {
        self.clone_records.retain(|record| {
            !matches!(record.curve,
            ClonedRateCurve::Palette { index: slot, .. } if index.is_none_or(|value| value == slot))
        });
        self.named_order.retain(|row| {
            !(row.kind == PALETTE_MORPH_KIND && index.is_none_or(|value| value == row.index))
        });
        for row in &mut self.named {
            row.rates.stop(index);
        }
        for channel in &mut self.channels {
            if index.is_none_or(|index| channel.index == index) {
                channel.ramp = None;
            }
        }
    }

    pub fn run(&mut self, sync: f32) {
        let _ = self.run_named_writes(sync);
    }

    /// Run cloned linked records and ordinary named records in the manager's
    /// append order, returning each owner write before terminal row removal. World
    /// applies shared index-zero and palette writes in this exact sequence.
    pub fn run_named_writes(&mut self, sync: f32) -> Vec<NamedRateWrite> {
        let mut writes: Vec<(u64, NamedRateWrite)> = Vec::new();
        let mut still_linked = Vec::new();
        for mut record in std::mem::take(&mut self.clone_records) {
            let node = record.node;
            let running = match &mut record.curve {
                ClonedRateCurve::Palette { index, ramp } => {
                    let value = ramp.value();
                    if let Some(slot) = self.named_slot(node).slot(*index) {
                        slot.value = value;
                    }
                    writes.push((
                        record.sequence,
                        NamedRateWrite::Palette {
                            node,
                            index: *index,
                            value,
                        },
                    ));
                    ramp.run(sync)
                }
                ClonedRateCurve::Colour { index, ramp } => {
                    let mut value = ramp.value();
                    if let Some(slot) = self.named_slot(node).colour_slot(*index) {
                        ramp.write_lanes(&mut slot.value);
                        value = slot.value;
                    }
                    writes.push((
                        record.sequence,
                        NamedRateWrite::Colour {
                            node,
                            index: *index,
                            rgb: Some(value),
                            alpha: None,
                        },
                    ));
                    ramp.run(sync)
                }
                ClonedRateCurve::Transparency { index, ramp } => {
                    let value = ramp.value();
                    if let Some(slot) = self.named_slot(node).colour_slot(*index) {
                        slot.alpha = value;
                    }
                    writes.push((
                        record.sequence,
                        NamedRateWrite::Colour {
                            node,
                            index: *index,
                            rgb: None,
                            alpha: Some(value),
                        },
                    ));
                    ramp.run(sync)
                }
                ClonedRateCurve::Visibility { ramp } => {
                    let value = ramp.value();
                    if let Some(slot) = self.visibility.iter_mut().find(|slot| slot.node == node) {
                        slot.value = value;
                    } else {
                        self.visibility.push(NodeVisibilityChannel {
                            node,
                            value,
                            ramp: None,
                        });
                    }
                    writes.push((record.sequence, NamedRateWrite::Visibility { node, value }));
                    ramp.run(sync)
                }
                ClonedRateCurve::Scale { ramp } => {
                    let position = match self.scale.iter().position(|slot| slot.node == node) {
                        Some(position) => position,
                        None => {
                            self.scale.push(NodeScaleChannel {
                                node,
                                value: [1.0; 3],
                                ramp: None,
                            });
                            self.scale.len() - 1
                        }
                    };
                    let slot = &mut self.scale[position];
                    ramp.write_lanes(&mut slot.value);
                    writes.push((
                        record.sequence,
                        NamedRateWrite::Scale {
                            node,
                            value: slot.value,
                        },
                    ));
                    ramp.run(sync)
                }
            };
            if running {
                still_linked.push(record);
            }
        }
        self.clone_records = still_linked;
        for row in &mut self.named {
            let node = row.node;
            let palette = row
                .rates
                .channels
                .iter()
                .filter(|slot| slot.ramp.is_some())
                .map(|slot| slot.index)
                .collect::<Vec<_>>();
            let colours = row
                .rates
                .colour
                .iter()
                .filter(|slot| slot.ramp.is_some() || slot.alpha_ramp.is_some())
                .map(|slot| (slot.index, slot.ramp.is_some(), slot.alpha_ramp.is_some()))
                .collect::<Vec<_>>();
            row.rates.run_local(sync);
            for index in palette {
                let sequence = self
                    .named_order
                    .iter()
                    .find(|entry| {
                        entry.node == node
                            && entry.kind == PALETTE_MORPH_KIND
                            && entry.index == index
                    })
                    .map_or(u64::MAX, |entry| entry.sequence);
                writes.push((
                    sequence,
                    NamedRateWrite::Palette {
                        node,
                        index,
                        value: row.rates.value(index),
                    },
                ));
            }
            for (index, rgb, alpha) in colours {
                if rgb {
                    let sequence = self
                        .named_order
                        .iter()
                        .find(|entry| {
                            entry.node == node
                                && entry.kind == COLOUR_RATE_KIND
                                && entry.index == index
                        })
                        .map_or(u64::MAX, |entry| entry.sequence);
                    writes.push((
                        sequence,
                        NamedRateWrite::Colour {
                            node,
                            index,
                            rgb: Some(row.rates.colour_rate(index)),
                            alpha: None,
                        },
                    ));
                }
                if alpha {
                    let sequence = self
                        .named_order
                        .iter()
                        .find(|entry| {
                            entry.node == node
                                && entry.kind == TRANSPARENT_KIND
                                && entry.index == index
                        })
                        .map_or(u64::MAX, |entry| entry.sequence);
                    writes.push((
                        sequence,
                        NamedRateWrite::Colour {
                            node,
                            index,
                            rgb: None,
                            alpha: Some(row.rates.transparency(index)),
                        },
                    ));
                }
            }
        }
        let visibility = self
            .visibility
            .iter()
            .filter(|slot| slot.ramp.is_some())
            .map(|slot| slot.node)
            .collect::<Vec<_>>();
        self.run_local(sync);
        for node in visibility {
            if let Some(slot) = self.visibility.iter().find(|slot| slot.node == node) {
                let sequence = self
                    .named_order
                    .iter()
                    .find(|entry| entry.node == node && entry.kind == VISIBILITY_KIND)
                    .map_or(u64::MAX, |entry| entry.sequence);
                writes.push((
                    sequence,
                    NamedRateWrite::Visibility {
                        node,
                        value: slot.value,
                    },
                ));
            }
        }
        let scale = self
            .scale
            .iter()
            .filter(|slot| slot.ramp.is_some())
            .map(|slot| slot.node)
            .collect::<Vec<_>>();
        for node in scale {
            if let Some(slot) = self.scale.iter().find(|slot| slot.node == node) {
                let sequence = self
                    .named_order
                    .iter()
                    .find(|entry| entry.node == node && entry.kind == SCALE_KIND)
                    .map_or(u64::MAX, |entry| entry.sequence);
                writes.push((
                    sequence,
                    NamedRateWrite::Scale {
                        node,
                        value: slot.value,
                    },
                ));
            }
        }
        self.retain_running_order();
        writes.sort_by_key(|(sequence, _)| *sequence);
        writes.into_iter().map(|(_, write)| write).collect()
    }

    /// Order rows stay only while their record still runs.
    fn retain_running_order(&mut self) {
        self.named_order.retain(|entry| match entry.kind {
            PALETTE_MORPH_KIND => self
                .named
                .iter()
                .find(|row| row.node == entry.node)
                .is_some_and(|row| {
                    row.rates
                        .channels
                        .iter()
                        .any(|slot| slot.index == entry.index && slot.ramp.is_some())
                }),
            COLOUR_RATE_KIND => self
                .named
                .iter()
                .find(|row| row.node == entry.node)
                .is_some_and(|row| {
                    row.rates
                        .colour
                        .iter()
                        .any(|slot| slot.index == entry.index && slot.ramp.is_some())
                }),
            TRANSPARENT_KIND => self
                .named
                .iter()
                .find(|row| row.node == entry.node)
                .is_some_and(|row| {
                    row.rates
                        .colour
                        .iter()
                        .any(|slot| slot.index == entry.index && slot.alpha_ramp.is_some())
                }),
            VISIBILITY_KIND => self
                .visibility
                .iter()
                .any(|slot| slot.node == entry.node && slot.ramp.is_some()),
            SCALE_KIND => self
                .scale
                .iter()
                .any(|slot| slot.node == entry.node && slot.ramp.is_some()),
            _ => false,
        });
    }

    fn run_local(&mut self, sync: f32) {
        for channel in &mut self.channels {
            let Some(ramp) = &mut channel.ramp else {
                continue;
            };
            channel.value = ramp.value();
            if !ramp.run(sync) {
                channel.ramp = None;
            }
        }
        for channel in &mut self.colour {
            if let Some(ramp) = &mut channel.ramp {
                ramp.write_lanes(&mut channel.value);
                if !ramp.run(sync) {
                    channel.ramp = None;
                }
            }
            if let Some(ramp) = &mut channel.alpha_ramp {
                channel.alpha = ramp.value();
                if !ramp.run(sync) {
                    channel.alpha_ramp = None;
                }
            }
        }
        for channel in &mut self.visibility {
            let Some(ramp) = &mut channel.ramp else {
                continue;
            };
            channel.value = ramp.value();
            if !ramp.run(sync) {
                channel.ramp = None;
            }
        }
        for channel in &mut self.scale {
            let Some(ramp) = &mut channel.ramp else {
                continue;
            };
            ramp.write_lanes(&mut channel.value);
            if !ramp.run(sync) {
                channel.ramp = None;
            }
        }
    }

    /// Every live colour-rate slot, in the order it was first played.
    #[must_use]
    pub fn colour_rates(&self) -> &[ColourRateChannel] {
        &self.colour
    }

    #[must_use]
    pub fn colour_rate(&self, index: u32) -> [f32; 3] {
        self.colour
            .iter()
            .find(|channel| channel.index == index)
            .map_or([1.0; 3], |channel| channel.value)
    }

    #[must_use]
    pub fn colour_rate_product(&self) -> [f32; 4] {
        let mut product = [1.0f32; 4];
        for channel in &self.colour {
            if channel.index > 2 {
                continue;
            }
            for (lane, value) in product.iter_mut().zip(channel.value) {
                *lane *= value;
            }
        }
        product
    }

    /// Programmable slots 1 and 2. Slot 0 is the same index-0 renderer
    /// colour quad that SAF samples update, so an attached model's
    /// presentation reads that quad from ModelColourState exactly once.
    #[must_use]
    pub fn programmable_extra_rate(&self) -> [f32; 4] {
        let mut product = [1.0f32; 4];
        for channel in &self.colour {
            if !(1..=2).contains(&channel.index) {
                continue;
            }
            for lane in 0..3 {
                product[lane] *= channel.value[lane];
            }
            product[3] *= channel.alpha;
        }
        product
    }

    #[must_use]
    pub fn transparency_product(&self) -> f32 {
        let mut product = 1.0f32;
        for channel in &self.colour {
            if channel.index > 2 {
                continue;
            }
            product *= channel.alpha;
        }
        product
    }

    #[must_use]
    pub fn transparency(&self, index: u32) -> f32 {
        self.colour
            .iter()
            .find(|channel| channel.index == index)
            .map_or(1.0, |channel| channel.alpha)
    }

    #[must_use]
    pub fn transparency_is_working(&self, index: u32) -> bool {
        self.colour
            .iter()
            .any(|channel| channel.index == index && channel.alpha_ramp.is_some())
    }

    pub fn play_transparency(
        &mut self,
        flags: u32,
        index: u32,
        rate: f32,
        from: Option<f32>,
        to: f32,
    ) -> bool {
        let (held, released) = self.settle_linked_records(
            TRANSPARENT_KIND,
            index,
            flags,
            flags & TRANSPARENT_FLAG_KEEP_RUNNING != 0,
        );
        let mut named_changed = released;
        for row in &mut self.named {
            if held.contains(&row.node) {
                continue;
            }
            named_changed |= row.rates.play_transparency(flags, index, rate, from, to);
        }
        if self.transparency_is_working(index) {
            if flags & TRANSPARENT_FLAG_KEEP_RUNNING != 0 {
                return named_changed;
            }
            self.colour
                .iter_mut()
                .filter(|row| row.index == index)
                .for_each(|row| row.alpha_ramp = None);
        }
        let start = from
            .filter(|value| *value >= 0.0)
            .unwrap_or_else(|| self.transparency(index));
        if start == to {
            return named_changed;
        }
        let Some(slot) = self.colour_slot(index) else {
            return named_changed;
        };
        if rate <= 0.0 {
            slot.alpha = to;
            slot.alpha_ramp = None;
        } else {
            slot.alpha = start;
            let key = record_key(TRANSPARENT_KIND, flags);
            slot.alpha_ramp = Some(AutoRate::set_param(key, rate, start, to));
        }
        true
    }

    pub fn stop_transparency(&mut self, index: Option<u32>) {
        self.clone_records.retain(|record| !matches!(record.curve,
            ClonedRateCurve::Transparency { index: slot, .. } if index.is_none_or(|value| value == slot)));
        self.named_order.retain(|row| {
            !(row.kind == TRANSPARENT_KIND && index.is_none_or(|value| value == row.index))
        });
        for row in &mut self.named {
            row.rates.stop_transparency(index);
        }
        for channel in &mut self.colour {
            if index.is_none_or(|index| channel.index == index) {
                channel.alpha_ramp = None;
            }
        }
    }

    #[must_use]
    pub fn colour_is_working(&self, index: u32) -> bool {
        self.colour
            .iter()
            .any(|channel| channel.index == index && channel.ramp.is_some())
    }

    /// A working check with mask 0xFF and no object matches the active
    /// record's low-byte class, across every index and object.
    /// Retained renderer values after a record retires do not hold a wait.
    #[must_use]
    pub(crate) fn kind_is_working(&self, kind: u8) -> bool {
        let local = match kind {
            TRANSPARENT_KIND => self.colour.iter().any(|row| row.alpha_ramp.is_some()),
            PALETTE_MORPH_KIND => self.channels.iter().any(|row| row.ramp.is_some()),
            COLOUR_RATE_KIND => self.colour.iter().any(|row| row.ramp.is_some()),
            SCALE_KIND => self.scale.iter().any(|row| row.ramp.is_some()),
            VISIBILITY_KIND => self.visibility.iter().any(|row| row.ramp.is_some()),
            _ => false,
        };
        local
            || self.clone_records.iter().any(|row| match row.curve {
                ClonedRateCurve::Transparency { .. } => kind == TRANSPARENT_KIND,
                ClonedRateCurve::Palette { .. } => kind == PALETTE_MORPH_KIND,
                ClonedRateCurve::Colour { .. } => kind == COLOUR_RATE_KIND,
                ClonedRateCurve::Scale { .. } => kind == SCALE_KIND,
                ClonedRateCurve::Visibility { .. } => kind == VISIBILITY_KIND,
            })
            || self.named.iter().any(|row| row.rates.kind_is_working(kind))
    }

    pub fn play_colour_rate(
        &mut self,
        flags: u32,
        index: u32,
        rate: f32,
        from: Option<[f32; 3]>,
        to: [f32; 3],
    ) -> bool {
        let (held, released) = self.settle_linked_records(
            COLOUR_RATE_KIND,
            index,
            flags,
            flags & COLOUR_FLAG_KEEP_RUNNING != 0,
        );
        let mut named_changed = released;
        for row in &mut self.named {
            if held.contains(&row.node) {
                continue;
            }
            named_changed |= row.rates.play_colour_rate(flags, index, rate, from, to);
        }
        if self.colour_is_working(index) {
            if flags & COLOUR_FLAG_KEEP_RUNNING != 0 {
                return named_changed;
            }
            self.colour
                .iter_mut()
                .filter(|row| row.index == index)
                .for_each(|row| row.ramp = None);
        }
        let start = from.unwrap_or_else(|| self.colour_rate(index));
        if start == to {
            return named_changed;
        }
        let key = record_key(COLOUR_RATE_KIND, flags);
        let Some(slot) = self.colour_slot(index) else {
            return named_changed;
        };
        if rate <= 0.0 {
            write_key_lanes(key, to, &mut slot.value);
            slot.ramp = None;
        } else {
            write_key_lanes(key, start, &mut slot.value);
            slot.ramp = Some(crate::movement::VectorRate::set_key_param(
                key, rate, start, to,
            ));
        }
        true
    }

    pub fn stop_colour_rate(&mut self, index: Option<u32>) {
        self.clone_records.retain(|record| {
            !matches!(record.curve,
            ClonedRateCurve::Colour { index: slot, .. } if index.is_none_or(|value| value == slot))
        });
        self.named_order.retain(|row| {
            !(row.kind == COLOUR_RATE_KIND && index.is_none_or(|value| value == row.index))
        });
        for row in &mut self.named {
            row.rates.stop_colour_rate(index);
        }
        for channel in &mut self.colour {
            if index.is_none_or(|index| channel.index == index) {
                channel.ramp = None;
            }
        }
    }

    /// Resolved hierarchy visibility values, in first-targeted node order.
    #[must_use]
    pub fn node_visibilities(&self) -> &[NodeVisibilityChannel] {
        &self.visibility
    }

    pub fn play_visibility(
        &mut self,
        flags: u32,
        nodes: &[u32],
        rate: f32,
        from: Option<f32>,
        to: f32,
    ) -> bool {
        let key = record_key(VISIBILITY_KIND, flags);
        let mut changed = false;
        for &node in nodes {
            if let Some(position) = self.clone_records.iter().position(|record| {
                record.node == node
                    && matches!(record.curve, ClonedRateCurve::Visibility { .. })
                    && key_matches(VISIBILITY_KIND, record.curve.key(), key)
            }) {
                if flags & 0x0100_0000 != 0 {
                    continue;
                }
                self.clone_records.remove(position);
                let start = from.filter(|value| *value >= 0.0).unwrap_or_else(|| {
                    self.visibility
                        .iter()
                        .find(|slot| slot.node == node)
                        .map_or(1.0, |slot| slot.value)
                });
                if start == to {
                    continue;
                }
                if rate <= 0.0 {
                    if let Some(slot) = self.visibility.iter_mut().find(|slot| slot.node == node) {
                        slot.value = to;
                    } else {
                        self.visibility.push(NodeVisibilityChannel {
                            node,
                            value: to,
                            ramp: None,
                        });
                    }
                } else {
                    let sequence = self.next_record_sequence();
                    self.clone_records.push(ClonedRateRecord {
                        node,
                        sequence,
                        curve: ClonedRateCurve::Visibility {
                            ramp: AutoRate::set_param(key, rate, start, to),
                        },
                    });
                }
                changed = true;
                continue;
            }
            let position = match self
                .visibility
                .iter()
                .position(|channel| channel.node == node)
            {
                Some(position) => position,
                None => {
                    self.visibility.push(NodeVisibilityChannel {
                        node,
                        value: 1.0,
                        ramp: None,
                    });
                    self.visibility.len() - 1
                }
            };
            let was_active = self.visibility[position].ramp.is_some();
            if was_active && flags & 0x0100_0000 != 0 {
                continue;
            }
            let channel = &mut self.visibility[position];
            channel.ramp = None;
            let start = from.filter(|value| *value >= 0.0).unwrap_or(channel.value);
            if start == to {
                if was_active {
                    self.replace_named_order(node, VISIBILITY_KIND, 0xff, false);
                }
                continue;
            }
            if rate <= 0.0 {
                channel.value = to;
            } else {
                channel.value = start;
                channel.ramp = Some(AutoRate::set_param(key, rate, start, to));
            }
            self.replace_named_order(node, VISIBILITY_KIND, 0xff, rate > 0.0);
            changed = true;
        }
        changed
    }

    pub fn stop_visibility(&mut self) {
        self.clone_records
            .retain(|record| !matches!(record.curve, ClonedRateCurve::Visibility { .. }));
        self.named_order.retain(|row| row.kind != VISIBILITY_KIND);
        for channel in &mut self.visibility {
            channel.ramp = None;
        }
    }

    pub fn sync_node_visibility(&mut self, node: u32, value: f32) {
        if let Some(slot) = self.visibility.iter_mut().find(|slot| slot.node == node) {
            slot.value = value;
        } else {
            self.visibility.push(NodeVisibilityChannel {
                node,
                value,
                ramp: None,
            });
        }
    }

    #[must_use]
    pub fn node_scales(&self) -> &[NodeScaleChannel] {
        &self.scale
    }

    pub fn sync_node_scale_value(&mut self, node: u32, value: [f32; 3]) {
        if let Some(slot) = self.scale.iter_mut().find(|slot| slot.node == node) {
            slot.value = value;
        } else {
            self.scale.push(NodeScaleChannel {
                node,
                value,
                ramp: None,
            });
        }
    }

    pub fn play_scale_nodes(
        &mut self,
        nodes: &[u32],
        flags: u32,
        rate: f32,
        from: Option<[f32; 3]>,
        to: [f32; 3],
    ) -> bool {
        let key = record_key(SCALE_KIND, flags);
        let mut changed = false;
        for &node in nodes {
            if let Some(position) = self.clone_records.iter().position(|record| {
                record.node == node
                    && matches!(record.curve, ClonedRateCurve::Scale { .. })
                    && key_matches(SCALE_KIND, record.curve.key(), key)
            }) {
                if flags & 0x0100_0000 != 0 {
                    continue;
                }
                self.clone_records.remove(position);
                let start = from.unwrap_or_else(|| {
                    self.scale
                        .iter()
                        .find(|slot| slot.node == node)
                        .map_or([1.0; 3], |slot| slot.value)
                });
                if start == to {
                    continue;
                }
                if rate <= 0.0 {
                    let mut value = self
                        .scale
                        .iter()
                        .find(|slot| slot.node == node)
                        .map_or([1.0; 3], |slot| slot.value);
                    write_key_lanes(key, to, &mut value);
                    self.sync_node_scale_value(node, value);
                } else {
                    let sequence = self.next_record_sequence();
                    self.clone_records.push(ClonedRateRecord {
                        node,
                        sequence,
                        curve: ClonedRateCurve::Scale {
                            ramp: crate::movement::VectorRate::set_key_param(key, rate, start, to),
                        },
                    });
                }
                changed = true;
                continue;
            }
            let position = match self.scale.iter().position(|channel| channel.node == node) {
                Some(position) => position,
                None => {
                    self.scale.push(NodeScaleChannel {
                        node,
                        value: [1.0; 3],
                        ramp: None,
                    });
                    self.scale.len() - 1
                }
            };
            let was_active = self.scale[position].ramp.is_some();
            if was_active && flags & 0x0100_0000 != 0 {
                continue;
            }
            let channel = &mut self.scale[position];
            channel.ramp = None;
            let start = from.unwrap_or(channel.value);
            if start == to {
                if was_active {
                    self.replace_named_order(node, SCALE_KIND, 0xff, false);
                }
                continue;
            }
            if rate <= 0.0 {
                write_key_lanes(key, to, &mut channel.value);
            } else {
                write_key_lanes(key, start, &mut channel.value);
                let ramp = crate::movement::VectorRate::set_key_param(key, rate, start, to);
                channel.ramp = Some(ramp);
            }
            self.replace_named_order(node, SCALE_KIND, 0xff, rate > 0.0);
            changed = true;
        }
        changed
    }

    #[must_use]
    pub fn scale_is_working(&self) -> bool {
        self.scale.iter().any(|slot| slot.ramp.is_some())
            || self
                .clone_records
                .iter()
                .any(|record| matches!(record.curve, ClonedRateCurve::Scale { .. }))
    }

    pub fn stop_scale(&mut self) {
        self.clone_records
            .retain(|record| !matches!(record.curve, ClonedRateCurve::Scale { .. }));
        self.named_order.retain(|row| row.kind != SCALE_KIND);
        for channel in &mut self.scale {
            channel.ramp = None;
        }
    }

    /// A new modelling tree creates new hierarchy objects. Node-indexed values
    /// from the detached tree cannot address it and are discarded with the
    /// other model facts.
    pub fn clear_node_visibilities(&mut self) {
        self.visibility.clear();
        self.scale.clear();
        self.named.clear();
        self.clone_records.clear();
        self.named_order.clear();
        self.next_sequence = 0;
    }

    /// Model-local object rows that contribute to checkpoint digest identity.
    #[must_use]
    pub fn has_object_state(&self) -> bool {
        !self.named.is_empty()
            || !self.visibility.is_empty()
            || !self.scale.is_empty()
            || !self.clone_records.is_empty()
            || !self.named_order.is_empty()
    }

    /// Complete per-object rate identity: object ordinal, values and every
    /// pending scalar/vector curve word. The caller prefixes a digest version.
    pub fn fold_named_digest(&self, mut emit: impl FnMut(u32)) {
        emit(self.named.len() as u32);
        for row in &self.named {
            emit(row.node);
            let rates = &row.rates;
            emit(rates.channels.len() as u32);
            for channel in &rates.channels {
                emit(channel.index);
                emit(channel.value.to_bits());
                emit(u32::from(channel.ramp.is_some()));
                if let Some(ramp) = channel.ramp {
                    ramp.fold_digest(&mut emit);
                }
            }
            emit(rates.colour.len() as u32);
            for channel in &rates.colour {
                emit(channel.index);
                for lane in channel.value {
                    emit(lane.to_bits());
                }
                emit(u32::from(channel.ramp.is_some()));
                if let Some(ramp) = channel.ramp {
                    ramp.fold_digest(&mut emit);
                }
                emit(channel.alpha.to_bits());
                emit(u32::from(channel.alpha_ramp.is_some()));
                if let Some(ramp) = channel.alpha_ramp {
                    ramp.fold_digest(&mut emit);
                }
            }
            // Named rows have no recursive named children or visibility owner.
            debug_assert!(rates.named.is_empty() && rates.visibility.is_empty());
        }
        emit(self.visibility.len() as u32);
        for channel in &self.visibility {
            emit(channel.node);
            emit(channel.value.to_bits());
            emit(u32::from(channel.ramp.is_some()));
            if let Some(ramp) = channel.ramp {
                ramp.fold_digest(&mut emit);
            }
        }
        emit(self.scale.len() as u32);
        for channel in &self.scale {
            emit(channel.node);
            for lane in channel.value {
                emit(lane.to_bits());
            }
            emit(u32::from(channel.ramp.is_some()));
            if let Some(ramp) = channel.ramp {
                ramp.fold_digest(&mut emit);
            }
        }
        // Linked-list identity is its relative active order, not the
        // number of records that were previously created and removed.
        let mut active_order = self
            .named_order
            .iter()
            .map(|row| (row.sequence, row.node, u32::from(row.kind), row.index))
            .collect::<Vec<_>>();
        for record in &self.clone_records {
            let (kind, index) = match record.curve {
                ClonedRateCurve::Palette { index, .. } => (2, index),
                ClonedRateCurve::Colour { index, .. } => (3, index),
                ClonedRateCurve::Transparency { index, .. } => (1, index),
                ClonedRateCurve::Visibility { .. } => (VISIBILITY_KIND, 0xff),
                ClonedRateCurve::Scale { .. } => (SCALE_KIND, 0xff),
            };
            active_order.push((record.sequence, record.node, u32::from(kind), index));
        }
        active_order.sort_by_key(|row| row.0);
        emit(active_order.len() as u32);
        for (_, node, kind, index) in active_order {
            emit(node);
            emit(kind);
            emit(index);
        }
        emit(self.clone_records.len() as u32);
        for record in &self.clone_records {
            emit(record.node);
            match record.curve {
                ClonedRateCurve::Palette { index, ramp } => {
                    emit(2);
                    emit(index);
                    ramp.fold_digest(&mut emit);
                }
                ClonedRateCurve::Colour { index, ramp } => {
                    emit(3);
                    emit(index);
                    ramp.fold_digest(&mut emit);
                }
                ClonedRateCurve::Transparency { index, ramp } => {
                    emit(1);
                    emit(index);
                    ramp.fold_digest(&mut emit);
                }
                ClonedRateCurve::Visibility { ramp } => {
                    emit(u32::from(VISIBILITY_KIND));
                    ramp.fold_digest(&mut emit);
                }
                ClonedRateCurve::Scale { ramp } => {
                    emit(u32::from(SCALE_KIND));
                    ramp.fold_digest(&mut emit);
                }
            }
        }
    }

    pub fn active_record_nodes(&self) -> Vec<u32> {
        let mut nodes = Vec::new();
        for (node, _) in self.active_record_targets() {
            if !nodes.contains(&node) {
                nodes.push(node);
            }
        }
        nodes
    }

    /// Active manager target and kind pairs in single-list append
    /// order. Kind 5 addresses a hierarchy object without a renderer.
    pub fn active_record_targets(&self) -> Vec<(u32, u8)> {
        let mut ordered = Vec::new();
        for row in &self.named_order {
            let active = match row.kind {
                PALETTE_MORPH_KIND => self
                    .named
                    .iter()
                    .find(|named| named.node == row.node)
                    .is_some_and(|named| {
                        named
                            .rates
                            .channels
                            .iter()
                            .any(|slot| slot.index == row.index && slot.ramp.is_some())
                    }),
                COLOUR_RATE_KIND => self
                    .named
                    .iter()
                    .find(|named| named.node == row.node)
                    .is_some_and(|named| {
                        named
                            .rates
                            .colour
                            .iter()
                            .any(|slot| slot.index == row.index && slot.ramp.is_some())
                    }),
                TRANSPARENT_KIND => self
                    .named
                    .iter()
                    .find(|named| named.node == row.node)
                    .is_some_and(|named| {
                        named
                            .rates
                            .colour
                            .iter()
                            .any(|slot| slot.index == row.index && slot.alpha_ramp.is_some())
                    }),
                VISIBILITY_KIND => self
                    .visibility
                    .iter()
                    .any(|slot| slot.node == row.node && slot.ramp.is_some()),
                SCALE_KIND => self
                    .scale
                    .iter()
                    .any(|slot| slot.node == row.node && slot.ramp.is_some()),
                _ => false,
            };
            if active {
                ordered.push((row.sequence, row.node, row.kind));
            }
        }
        for record in &self.clone_records {
            let kind = match record.curve {
                ClonedRateCurve::Palette { .. } => PALETTE_MORPH_KIND,
                ClonedRateCurve::Colour { .. } => COLOUR_RATE_KIND,
                ClonedRateCurve::Transparency { .. } => TRANSPARENT_KIND,
                ClonedRateCurve::Visibility { .. } => VISIBILITY_KIND,
                ClonedRateCurve::Scale { .. } => SCALE_KIND,
            };
            ordered.push((record.sequence, record.node, kind));
        }
        ordered.sort_by_key(|entry| entry.0);
        ordered
            .into_iter()
            .map(|(_, node, kind)| (node, kind))
            .collect()
    }

    /// Renderer-object rows in first-targeted model ordinal order.
    pub fn named_rates(&self) -> &[NamedNodeRate] {
        &self.named
    }

    /// The effective rate owner for a selected object. A new node starts with
    /// the actor-wide rows that were already played on all objects.
    pub fn named_rate(&self, node: u32) -> Option<&CharaAutoRate> {
        self.named
            .iter()
            .find(|row| row.node == node)
            .map(|row| &row.rates)
    }

    /// Seed a newly addressed object from its live index-0 renderer quad.
    /// Main/sub SAF can have written that quad before its first command 0x32 play;
    /// subsequent AutoRate rows already own their live value and are kept.
    pub fn seed_node_colour_if_absent(&mut self, node: u32, index: u32, rgba: [f32; 4]) {
        let rates = self.named_slot(node);
        if rates.colour.iter().any(|slot| slot.index == index) {
            return;
        }
        rates.colour.push(ColourRateChannel {
            index,
            value: [rgba[0], rgba[1], rgba[2]],
            ramp: None,
            alpha: rgba[3],
            alpha_ramp: None,
        });
    }

    /// A direct programmable colour store on this object (slot 0 is the
    /// index-0 renderer quad, slots 1-2 the programmable quads). A running
    /// record keeps its ramp and writes the slot again at its next Run.
    pub fn store_colour_value(&mut self, index: u32, rgba: [f32; 4]) {
        if let Some(slot) = self.colour_slot(index) {
            slot.value = [rgba[0], rgba[1], rgba[2]];
            slot.alpha = rgba[3];
        }
    }

    pub fn sync_node_colour_value(&mut self, node: u32, index: u32, rgba: [f32; 4]) {
        let rates = self.named_slot(node);
        if let Some(slot) = rates.colour.iter_mut().find(|slot| slot.index == index) {
            slot.value = [rgba[0], rgba[1], rgba[2]];
            slot.alpha = rgba[3];
        } else {
            rates.colour.push(ColourRateChannel {
                index,
                value: [rgba[0], rgba[1], rgba[2]],
                ramp: None,
                alpha: rgba[3],
                alpha_ramp: None,
            });
        }
    }

    pub fn sync_node_palette_value(&mut self, node: u32, index: u32, value: f32) {
        let rates = self.named_slot(node);
        if let Some(slot) = rates.channels.iter_mut().find(|slot| slot.index == index) {
            slot.value = value;
        } else {
            rates.channels.push(PaletteMorphChannel {
                index,
                value,
                ramp: None,
            });
        }
    }

    fn next_record_sequence(&mut self) -> u64 {
        let sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.wrapping_add(1);
        sequence
    }

    fn replace_named_order(&mut self, node: u32, kind: u8, index: u32, has_new_record: bool) {
        self.named_order
            .retain(|row| !(row.node == node && row.kind == kind && row.index == index));
        if has_new_record {
            let sequence = self.next_record_sequence();
            self.named_order.push(NamedRecordOrder {
                node,
                kind,
                index,
                sequence,
            });
        }
    }

    fn named_slot(&mut self, node: u32) -> &mut CharaAutoRate {
        if let Some(index) = self.named.iter().position(|row| row.node == node) {
            return &mut self.named[index].rates;
        }
        self.named.push(NamedNodeRate {
            node,
            rates: CharaAutoRate {
                channels: self.channels.clone(),
                colour: self.colour.clone(),
                visibility: Vec::new(),
                scale: Vec::new(),
                named: Vec::new(),
                clone_records: Vec::new(),
                next_sequence: 0,
                named_order: Vec::new(),
            },
        });
        &mut self.named.last_mut().unwrap().rates
    }

    pub fn rebind_named_for_clone(&mut self, mapping: &[(u32, u32)]) -> Result<(), &'static str> {
        let old_records = std::mem::take(&mut self.clone_records);
        for record in old_records {
            if let Some((_, node)) = mapping.iter().find(|(source, _)| *source == record.node) {
                self.clone_records.push(ClonedRateRecord {
                    node: *node,
                    curve: record.curve,
                    sequence: record.sequence,
                });
            }
        }
        // Ordinary rows retain their renderer values by source ordinal. Only
        // linked curves move, in the manager's true append order rather than
        // the order in which renderer cache nodes were first addressed.
        let order = std::mem::take(&mut self.named_order);
        for entry in order {
            let curve = if entry.kind == VISIBILITY_KIND {
                self.visibility
                    .iter_mut()
                    .find(|slot| slot.node == entry.node)
                    .and_then(|slot| slot.ramp.take())
                    .map(|ramp| ClonedRateCurve::Visibility { ramp })
            } else if entry.kind == SCALE_KIND {
                self.scale
                    .iter_mut()
                    .find(|slot| slot.node == entry.node)
                    .and_then(|slot| slot.ramp.take())
                    .map(|ramp| ClonedRateCurve::Scale { ramp })
            } else {
                self.named
                    .iter_mut()
                    .find(|row| row.node == entry.node)
                    .and_then(|row| match entry.kind {
                        PALETTE_MORPH_KIND => row
                            .rates
                            .channels
                            .iter_mut()
                            .find(|slot| slot.index == entry.index)
                            .and_then(|slot| slot.ramp.take())
                            .map(|ramp| ClonedRateCurve::Palette {
                                index: entry.index,
                                ramp,
                            }),
                        COLOUR_RATE_KIND => row
                            .rates
                            .colour
                            .iter_mut()
                            .find(|slot| slot.index == entry.index)
                            .and_then(|slot| slot.ramp.take())
                            .map(|ramp| ClonedRateCurve::Colour {
                                index: entry.index,
                                ramp,
                            }),
                        TRANSPARENT_KIND => row
                            .rates
                            .colour
                            .iter_mut()
                            .find(|slot| slot.index == entry.index)
                            .and_then(|slot| slot.alpha_ramp.take())
                            .map(|ramp| ClonedRateCurve::Transparency {
                                index: entry.index,
                                ramp,
                            }),
                        _ => None,
                    })
            };
            if let Some(curve) = curve
                && let Some((_, node)) = mapping.iter().find(|(source, _)| *source == entry.node)
            {
                self.clone_records.push(ClonedRateRecord {
                    node: *node,
                    curve,
                    sequence: entry.sequence,
                });
            }
        }
        // Compatibility path: actor-wide synthetic plays can propagate into
        // named caches without passing through the per-object overload.
        // Those rows followed all recorded plays on this actor.
        let mut sequence = self.next_sequence;
        for row in &mut self.named {
            let target = mapping
                .iter()
                .find(|(node, _)| *node == row.node)
                .map(|(_, target)| *target);
            for channel in &mut row.rates.channels {
                if let Some(ramp) = channel.ramp.take()
                    && let Some(node) = target
                {
                    self.clone_records.push(ClonedRateRecord {
                        node,
                        sequence,
                        curve: ClonedRateCurve::Palette {
                            index: channel.index,
                            ramp,
                        },
                    });
                    sequence = sequence.wrapping_add(1);
                }
            }
            for channel in &mut row.rates.colour {
                if let Some(ramp) = channel.ramp.take()
                    && let Some(node) = target
                {
                    self.clone_records.push(ClonedRateRecord {
                        node,
                        sequence,
                        curve: ClonedRateCurve::Colour {
                            index: channel.index,
                            ramp,
                        },
                    });
                    sequence = sequence.wrapping_add(1);
                }
                if let Some(ramp) = channel.alpha_ramp.take()
                    && let Some(node) = target
                {
                    self.clone_records.push(ClonedRateRecord {
                        node,
                        sequence,
                        curve: ClonedRateCurve::Transparency {
                            index: channel.index,
                            ramp,
                        },
                    });
                    sequence = sequence.wrapping_add(1);
                }
            }
        }
        for channel in &mut self.visibility {
            if let Some(ramp) = channel.ramp.take()
                && let Some((_, node)) = mapping.iter().find(|(source, _)| *source == channel.node)
            {
                self.clone_records.push(ClonedRateRecord {
                    node: *node,
                    sequence,
                    curve: ClonedRateCurve::Visibility { ramp },
                });
                sequence = sequence.wrapping_add(1);
            }
        }
        for channel in &mut self.scale {
            if let Some(ramp) = channel.ramp.take()
                && let Some((_, node)) = mapping.iter().find(|(source, _)| *source == channel.node)
            {
                self.clone_records.push(ClonedRateRecord {
                    node: *node,
                    sequence,
                    curve: ClonedRateCurve::Scale { ramp },
                });
                sequence = sequence.wrapping_add(1);
            }
        }
        self.next_sequence = sequence;
        self.clone_records.sort_by_key(|record| record.sequence);
        Ok(())
    }

    /// A clone of the character takes over only the records played with the
    /// copy flag; every other running record stops here and leaves its object
    /// at the value it holds now.
    pub fn retain_clone_copied_records(&mut self) {
        for channel in &mut self.channels {
            if channel.ramp.is_some_and(|ramp| !ramp.copies_to_clone()) {
                channel.ramp = None;
            }
        }
        for channel in &mut self.colour {
            if channel.ramp.is_some_and(|ramp| !ramp.copies_to_clone()) {
                channel.ramp = None;
            }
            if channel
                .alpha_ramp
                .is_some_and(|ramp| !ramp.copies_to_clone())
            {
                channel.alpha_ramp = None;
            }
        }
        for channel in &mut self.visibility {
            if channel.ramp.is_some_and(|ramp| !ramp.copies_to_clone()) {
                channel.ramp = None;
            }
        }
        for channel in &mut self.scale {
            if channel.ramp.is_some_and(|ramp| !ramp.copies_to_clone()) {
                channel.ramp = None;
            }
        }
        for row in &mut self.named {
            row.rates.retain_clone_copied_records();
        }
        self.clone_records
            .retain(|record| record.curve.copies_to_clone());
        self.retain_running_order();
    }

    /// Records taken over from a clone source answer an object-wide play like
    /// any record on their object: on each object the first one whose compared
    /// key bits match either holds the object (keep-running flag) or is
    /// removed so the play sets the object afresh. Returns the held objects and
    /// whether a record was removed.
    fn settle_linked_records(
        &mut self,
        kind: u8,
        index: u32,
        flags: u32,
        keep_running: bool,
    ) -> (Vec<u32>, bool) {
        let key = record_key(kind, flags);
        let mut held = Vec::new();
        let mut freed = Vec::new();
        self.clone_records.retain(|record| {
            let slot = match record.curve {
                ClonedRateCurve::Palette { index: slot, .. } if kind == PALETTE_MORPH_KIND => slot,
                ClonedRateCurve::Colour { index: slot, .. } if kind == COLOUR_RATE_KIND => slot,
                ClonedRateCurve::Transparency { index: slot, .. } if kind == TRANSPARENT_KIND => {
                    slot
                }
                _ => return true,
            };
            if slot != index
                || !key_matches(kind, record.curve.key(), key)
                || held.contains(&record.node)
                || freed.contains(&record.node)
            {
                return true;
            }
            if keep_running {
                held.push(record.node);
                true
            } else {
                freed.push(record.node);
                false
            }
        });
        for &node in &freed {
            self.named_slot(node);
        }
        (held, !freed.is_empty())
    }

    /// Named overload: each selected object gets its own kind-2 row.
    pub fn play_palette_morph_nodes(
        &mut self,
        nodes: &[u32],
        flags: u32,
        index: u32,
        rate: f32,
        from: Option<f32>,
        to: f32,
    ) -> bool {
        let key = record_key(PALETTE_MORPH_KIND, flags);
        let mut changed = false;
        for &node in nodes {
            if let Some(position) = self.clone_records.iter().position(|record| {
                record.node == node
                    && matches!(record.curve,
                    ClonedRateCurve::Palette { index: slot, .. } if slot == index)
                    && key_matches(PALETTE_MORPH_KIND, record.curve.key(), key)
            }) {
                if flags & FLAG_KEEP_RUNNING != 0 {
                    continue;
                }
                self.clone_records.remove(position);
                let start = from
                    .filter(|value| *value >= 0.0)
                    .unwrap_or_else(|| self.named_slot(node).value(index));
                if start == to {
                    continue;
                }
                if rate <= 0.0 {
                    if let Some(slot) = self.named_slot(node).slot(index) {
                        slot.value = to;
                    }
                } else {
                    let sequence = self.next_record_sequence();
                    self.clone_records.push(ClonedRateRecord {
                        node,
                        sequence,
                        curve: ClonedRateCurve::Palette {
                            index,
                            ramp: AutoRate::set_param(key, rate, start, to),
                        },
                    });
                }
                changed = true;
            } else {
                let was_active = self.named_slot(node).is_working(index);
                let did = self
                    .named_slot(node)
                    .play_palette_morph(flags, index, rate, from, to);
                if !(was_active && flags & FLAG_KEEP_RUNNING != 0) {
                    let has_active = self.named_slot(node).is_working(index);
                    if was_active || has_active {
                        self.replace_named_order(node, PALETTE_MORPH_KIND, index, has_active);
                    }
                }
                changed |= did;
            }
        }
        changed
    }

    /// Named overload: independently updates RGB at each object.
    pub fn play_colour_rate_nodes(
        &mut self,
        nodes: &[u32],
        flags: u32,
        index: u32,
        rate: f32,
        from: Option<[f32; 3]>,
        to: [f32; 3],
    ) -> bool {
        let key = record_key(COLOUR_RATE_KIND, flags);
        let mut changed = false;
        for &node in nodes {
            if let Some(position) = self.clone_records.iter().position(|record| {
                record.node == node
                    && matches!(record.curve,
                    ClonedRateCurve::Colour { index: slot, .. } if slot == index)
                    && key_matches(COLOUR_RATE_KIND, record.curve.key(), key)
            }) {
                if flags & COLOUR_FLAG_KEEP_RUNNING != 0 {
                    continue;
                }
                self.clone_records.remove(position);
                let start = from.unwrap_or_else(|| self.named_slot(node).colour_rate(index));
                if start == to {
                    continue;
                }
                if rate <= 0.0 {
                    if let Some(slot) = self.named_slot(node).colour_slot(index) {
                        write_key_lanes(key, to, &mut slot.value);
                    }
                } else {
                    let sequence = self.next_record_sequence();
                    self.clone_records.push(ClonedRateRecord {
                        node,
                        sequence,
                        curve: ClonedRateCurve::Colour {
                            index,
                            ramp: crate::movement::VectorRate::set_key_param(key, rate, start, to),
                        },
                    });
                }
                changed = true;
            } else {
                let was_active = self.named_slot(node).colour_is_working(index);
                let did = self
                    .named_slot(node)
                    .play_colour_rate(flags, index, rate, from, to);
                if !(was_active && flags & COLOUR_FLAG_KEEP_RUNNING != 0) {
                    let has_active = self.named_slot(node).colour_is_working(index);
                    if was_active || has_active {
                        self.replace_named_order(node, COLOUR_RATE_KIND, index, has_active);
                    }
                }
                changed |= did;
            }
        }
        changed
    }

    /// Named overload: independently updates lane 3 at each object.
    pub fn play_transparency_nodes(
        &mut self,
        nodes: &[u32],
        flags: u32,
        index: u32,
        rate: f32,
        from: Option<f32>,
        to: f32,
    ) -> bool {
        let key = record_key(TRANSPARENT_KIND, flags);
        let mut changed = false;
        for &node in nodes {
            if let Some(position) = self.clone_records.iter().position(|record| {
                record.node == node
                    && matches!(record.curve,
                    ClonedRateCurve::Transparency { index: slot, .. } if slot == index)
                    && key_matches(TRANSPARENT_KIND, record.curve.key(), key)
            }) {
                if flags & TRANSPARENT_FLAG_KEEP_RUNNING != 0 {
                    continue;
                }
                self.clone_records.remove(position);
                let start = from
                    .filter(|value| *value >= 0.0)
                    .unwrap_or_else(|| self.named_slot(node).transparency(index));
                if start == to {
                    continue;
                }
                if rate <= 0.0 {
                    if let Some(slot) = self.named_slot(node).colour_slot(index) {
                        slot.alpha = to;
                    }
                } else {
                    let sequence = self.next_record_sequence();
                    self.clone_records.push(ClonedRateRecord {
                        node,
                        sequence,
                        curve: ClonedRateCurve::Transparency {
                            index,
                            ramp: AutoRate::set_param(key, rate, start, to),
                        },
                    });
                }
                changed = true;
            } else {
                let was_active = self.named_slot(node).transparency_is_working(index);
                let did = self
                    .named_slot(node)
                    .play_transparency(flags, index, rate, from, to);
                if !(was_active && flags & TRANSPARENT_FLAG_KEEP_RUNNING != 0) {
                    let has_active = self.named_slot(node).transparency_is_working(index);
                    if was_active || has_active {
                        self.replace_named_order(node, TRANSPARENT_KIND, index, has_active);
                    }
                }
                changed |= did;
            }
        }
        changed
    }

    pub fn named_transparency_is_working(&self) -> bool {
        self.named.iter().any(|row| {
            row.rates
                .colour
                .iter()
                .any(|slot| slot.alpha_ramp.is_some())
        }) || self
            .clone_records
            .iter()
            .any(|record| matches!(record.curve, ClonedRateCurve::Transparency { .. }))
    }
    pub fn named_colour_is_working(&self) -> bool {
        self.named
            .iter()
            .any(|row| row.rates.colour.iter().any(|slot| slot.ramp.is_some()))
            || self
                .clone_records
                .iter()
                .any(|record| matches!(record.curve, ClonedRateCurve::Colour { .. }))
    }
    /// A working check by kind/index and mask with no object: a battle
    /// colour controller polls RGB/alpha index one, independently of index
    /// zero SAF writes and other live colour effects.
    pub fn colour_index_is_working(&self, index: u32) -> bool {
        self.colour_is_working(index)||self.transparency_is_working(index)
            ||self.named.iter().any(|row|row.rates.colour_index_is_working(index))
            ||self.clone_records.iter().any(|record|matches!(record.curve,
                ClonedRateCurve::Colour{index:slot,..}|ClonedRateCurve::Transparency{index:slot,..} if slot==index))
    }
    fn colour_slot(&mut self, index: u32) -> Option<&mut ColourRateChannel> {
        let position = match self
            .colour
            .iter()
            .position(|channel| channel.index == index)
        {
            Some(position) => position,
            None => {
                self.colour.push(ColourRateChannel {
                    index,
                    value: [1.0; 3],
                    ramp: None,
                    alpha: 1.0,
                    alpha_ramp: None,
                });
                self.colour.len().checked_sub(1)?
            }
        };
        self.colour.get_mut(position)
    }

    fn slot(&mut self, index: u32) -> Option<&mut PaletteMorphChannel> {
        let position = match self
            .channels
            .iter()
            .position(|channel| channel.index == index)
        {
            Some(position) => position,
            None => {
                self.channels.push(PaletteMorphChannel {
                    index,
                    value: 0.0,
                    ramp: None,
                });
                self.channels.len().checked_sub(1)?
            }
        };
        self.channels.get_mut(position)
    }
}

#[cfg(test)]
#[path = "../tests/unit/auto_rate/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/auto_rate/named_object_tests.rs"]
mod named_object_tests;

#[cfg(test)]
#[path = "../tests/unit/auto_rate/named_digest_tests.rs"]
mod named_digest_tests;

#[cfg(test)]
#[path = "../tests/unit/auto_rate/world_admission_tests.rs"]
mod world_admission_tests;

#[cfg(test)]
#[path = "../tests/unit/auto_rate/scale_kind_tests.rs"]
mod scale_kind_tests;
