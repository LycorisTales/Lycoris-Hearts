use lycoris_core::digest::Digest;
use std::sync::Arc;

pub const SLOT_COUNT: usize = 4;
pub const FIXED_SLOT: u8 = 1;
pub const SCRIPT_SLOT: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SourceSpan {
    pub disk: u32,
    pub length: u32,
    pub sector: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SlotSource {
    Fixed { number: u16, span: SourceSpan },
    Attached { identity: u32 },
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LoadAdmission {
    /// The source service accepted the load and will signal completion later.
    Pending,
    /// A prepared source already has the exact bytes available.
    Ready(#[serde_as(as = "crate::snapshot::SharedBytes")] Arc<[u8]>),

    Refused,
}

#[serde_with::serde_as]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SlotPhase {
    Pending {
        ticket: u64,
    },
    Ready {
        #[serde_as(as = "crate::snapshot::SharedBytes")]
        bytes: Arc<[u8]>,
        digest: [u8; 32],
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Slot {
    pub source: SlotSource,
    pub phase: SlotPhase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Release {
    pub had_file: bool,

    pub closed_window: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LoadResult {
    /// Same native source span while the file object still has status.
    Reused,
    Started {
        ticket: u64,
        closed_window: bool,
    },
    Ready {
        closed_window: bool,
    },
    Refused {
        closed_window: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CompleteResult {
    Installed,
    Refused,
    Stale,
}

/// Clone is the checkpoint contract: a pending ticket and its source identity
/// survive restoration, and a later completion still has to match that ticket.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TalkResources {
    slots: [Option<Slot>; SLOT_COUNT],
    active_window: Option<u8>,
    next_ticket: u64,
}

impl Default for TalkResources {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|_| None),
            active_window: None,
            next_ticket: 1,
        }
    }
}

impl TalkResources {
    #[must_use]
    pub fn slot(&self, index: u8) -> Option<&Slot> {
        self.slots.get(usize::from(index))?.as_ref()
    }

    #[must_use]
    pub fn active_window(&self) -> Option<u8> {
        self.active_window
    }

    #[must_use]
    pub fn ready_bytes(&self, index: u8) -> Option<&Arc<[u8]>> {
        match &self.slot(index)?.phase {
            SlotPhase::Ready { bytes, .. } => Some(bytes),
            SlotPhase::Pending { .. } => None,
        }
    }

    pub fn load_fixed(
        &mut self,
        number: u16,
        span: SourceSpan,
        admission: LoadAdmission,
    ) -> LoadResult {
        self.load_fixed_at(FIXED_SLOT, number, span, admission)
    }

    /// CTalk::LoadData accepts any of its four file slots (USA2EC9B8).
    /// Event Command88 selects slot1; battle additionally owns slot2.
    pub fn load_fixed_at(
        &mut self,
        index: u8,
        number: u16,
        span: SourceSpan,
        admission: LoadAdmission,
    ) -> LoadResult {
        if usize::from(index) >= SLOT_COUNT {
            return LoadResult::Refused {
                closed_window: false,
            };
        }
        if matches!(self.slot(index), Some(Slot {
            source: SlotSource::Fixed { span: old, .. }, ..
        }) if *old == span)
        {
            return LoadResult::Reused;
        }
        let released = self.release(index);
        match admission {
            LoadAdmission::Refused => LoadResult::Refused {
                closed_window: released.closed_window,
            },
            LoadAdmission::Pending => {
                let ticket = self.allocate_ticket();
                self.slots[usize::from(index)] = Some(Slot {
                    source: SlotSource::Fixed { number, span },
                    phase: SlotPhase::Pending { ticket },
                });
                LoadResult::Started {
                    ticket,
                    closed_window: released.closed_window,
                }
            }
            LoadAdmission::Ready(bytes) => {
                self.slots[usize::from(index)] = Some(Slot {
                    source: SlotSource::Fixed { number, span },
                    phase: ready_phase(bytes),
                });
                LoadResult::Ready {
                    closed_window: released.closed_window,
                }
            }
        }
    }

    #[must_use]
    pub fn mode_zero_bytes(&self) -> Option<&Arc<[u8]>> {
        self.ready_bytes(FIXED_SLOT)
    }

    pub fn attach_ready(&mut self, index: u8, identity: u32, bytes: Arc<[u8]>) -> Option<Release> {
        if usize::from(index) >= SLOT_COUNT {
            return None;
        }
        // Content, not allocation: a loaded snapshot holds its own copy of a
        // file the provider hands out again as a fresh allocation.
        if matches!(self.slot(index), Some(Slot {
            phase: SlotPhase::Ready { bytes: old_bytes, .. },
            ..
        }) if *old_bytes == bytes)
        {
            return Some(Release {
                had_file: false,
                closed_window: false,
            });
        }
        if self.active_window == Some(index) {
            return None;
        }
        let released = self.release(index);
        self.slots[usize::from(index)] = Some(Slot {
            source: SlotSource::Attached { identity },
            phase: ready_phase(bytes),
        });
        Some(released)
    }

    pub fn open_window(&mut self, index: u8) -> bool {
        if self.active_window.is_some() || self.ready_bytes(index).is_none() {
            return false;
        }
        self.active_window = Some(index);
        true
    }

    pub fn close_window(&mut self) {
        self.active_window = None;
    }

    pub fn release(&mut self, index: u8) -> Release {
        let Some(slot) = self.slots.get_mut(usize::from(index)) else {
            return Release {
                had_file: false,
                closed_window: false,
            };
        };
        let had_file = slot.take().is_some();
        let closed_window = self.active_window == Some(index);
        if closed_window {
            self.active_window = None;
        }
        Release {
            had_file,
            closed_window,
        }
    }

    pub fn release_script(&mut self, script: u32) -> Option<Release> {
        if !matches!(self.slot(SCRIPT_SLOT), Some(Slot {
            source: SlotSource::Attached { identity }, ..
        }) if *identity == script)
        {
            return None;
        }
        Some(self.release(SCRIPT_SLOT))
    }

    /// The caller may pass `None` for a failed load. A completion from an old
    /// request cannot replace a newer owner, even after checkpoint restore.
    pub fn complete(&mut self, index: u8, ticket: u64, bytes: Option<Arc<[u8]>>) -> CompleteResult {
        let Some(slot) = self
            .slots
            .get_mut(usize::from(index))
            .and_then(Option::as_mut)
        else {
            return CompleteResult::Stale;
        };
        if !matches!(slot.phase, SlotPhase::Pending { ticket: current } if current == ticket) {
            return CompleteResult::Stale;
        }
        match bytes {
            Some(bytes) => {
                slot.phase = ready_phase(bytes);
                CompleteResult::Installed
            }
            None => {
                self.release(index);
                CompleteResult::Refused
            }
        }
    }

    /// Fixed-file host reads still owed, in native file-slot order.
    pub fn pending(&self) -> impl Iterator<Item = (usize, u16, u64)> + '_ {
        self.slots.iter().enumerate().filter_map(|(index, slot)| {
            if let Some(Slot {
                source: SlotSource::Fixed { number, .. },
                phase: SlotPhase::Pending { ticket },
            }) = slot
            {
                Some((index, *number, *ticket))
            } else {
                None
            }
        })
    }

    #[must_use]
    pub fn is_loading(&self, index: i32) -> bool {
        if index < 0 {
            self.slots.iter().any(|slot| {
                matches!(
                    slot,
                    Some(Slot {
                        phase: SlotPhase::Pending { .. },
                        ..
                    })
                )
            })
        } else {
            matches!(
                self.slot(index as u8),
                Some(Slot {
                    phase: SlotPhase::Pending { .. },
                    ..
                })
            )
        }
    }

    #[must_use]
    pub fn retained_bytes(&self) -> usize {
        self.slots
            .iter()
            .map(|slot| match slot {
                Some(Slot {
                    phase: SlotPhase::Ready { bytes, .. },
                    ..
                }) => bytes.len(),
                _ => 0,
            })
            .sum::<usize>()
    }

    #[must_use]
    pub fn is_pristine(&self) -> bool {
        self.next_ticket == 1
            && self.slots.iter().all(Option::is_none)
            && self.active_window.is_none()
    }

    /// Fold source identity and precomputed byte digests without rereading a
    /// complete RMF during every session snapshot.
    pub fn fold_digest(&self, word: &mut dyn FnMut(u32)) {
        word(self.next_ticket as u32);
        word((self.next_ticket >> 32) as u32);
        word(self.active_window.map_or(u32::MAX, u32::from));
        for slot in &self.slots {
            let Some(slot) = slot else {
                word(0);
                continue;
            };
            match slot.source {
                SlotSource::Fixed { number, span } => {
                    word(1);
                    word(u32::from(number));
                    word(span.disk);
                    word(span.length);
                    word(span.sector);
                }
                SlotSource::Attached { identity } => {
                    word(2);
                    word(identity);
                }
            }
            match &slot.phase {
                SlotPhase::Pending { ticket } => {
                    word(3);
                    word(*ticket as u32);
                    word((*ticket >> 32) as u32);
                }
                SlotPhase::Ready { bytes, digest } => {
                    word(4);
                    word(bytes.len() as u32);
                    word((bytes.len() >> 32) as u32);
                    for chunk in digest.chunks_exact(4) {
                        word(u32::from_le_bytes(chunk.try_into().unwrap_or_default()));
                    }
                }
            }
        }
    }

    fn allocate_ticket(&mut self) -> u64 {
        let ticket = self.next_ticket;
        self.next_ticket = self.next_ticket.wrapping_add(1).max(1);
        ticket
    }
}

fn ready_phase(bytes: Arc<[u8]>) -> SlotPhase {
    let mut hasher = Digest::new();
    hasher.update(&bytes);
    SlotPhase::Ready {
        bytes,
        digest: hasher.finish(),
    }
}
