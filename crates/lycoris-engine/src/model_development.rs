//! USA DevelopCharaModelingData2AC110; jump table372660.
//! The owner retains source bytes, allocations and the incremental decoder.
//! Read completion and model development are deliberately separate operations.
use std::io;
pub mod split;

const ANIMATION_PREFIXES: [u16; 4] = [0x400, 0xc00, 0x1400, 0x1800];

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Buffer {
    Model,
    Action,
    Animation(u8),
}

/// Required resource operations. Implementations must retain decoder/allocation
/// state in checkpoints. An unowned operation returns an error, never readiness.
pub trait DevelopmentOwner {
    /// Native source pointer is usable only with FileObject status&54 !=0.
    fn source_available(&mut self) -> io::Result<bool>;
    /// Member0 -> entry+18/+1C; member2 -> entry+10/+14. Missing compression
    /// header/allocation leaves that destination empty, as native does.
    fn decode_auxiliary(&mut self, member: u8) -> io::Result<()>;
    fn set_file_status(&mut self, status: u16) -> io::Result<()>;
    /// GetKodsAddress returning -1 is false, not an invented empty stream.
    fn member_exists(&mut self, member: u8) -> io::Result<bool>;
    fn animation_available(&mut self, selector: u16) -> io::Result<bool>;
    /// Allocate raw_size+padding, align the output, then decode immediately or
    /// initialize the split decoder. False is native missing-header/allocation.
    fn begin_decode(
        &mut self,
        member: u8,
        destination: Buffer,
        padding: usize,
        alignment: usize,
        split: bool,
    ) -> io::Result<bool>;

    fn continue_decode(&mut self, budget: u32) -> io::Result<bool>;

    fn publish_model(&mut self) -> io::Result<()>;
    fn has_buffer(&self, buffer: Buffer) -> bool;
    /// LoadChara{Action,Animation}DataMain(...,count0,from_model=true,buffer).
    /// Preserve native transfer/free behavior for the returned result.
    fn publish_buffer(&mut self, buffer: Buffer, selector: u16) -> io::Result<()>;
    /// Free remaining temporary allocations and the development record.
    fn release_development(&mut self) -> io::Result<()>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DevelopmentResult {
    SourceUnavailable,
    Pending,
    Complete,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModelDevelopment {
    pub phase: u8,
    pub cursor: u8,
    pub requested: u8,
    pub selector: u16,
    finished: bool,
    failed: bool,
}
impl ModelDevelopment {
    pub(crate) fn fold_digest(&self, bytes: &mut dyn FnMut(&[u8])) {
        bytes(&[
            self.phase,
            self.cursor,
            self.requested,
            self.finished as u8,
            self.failed as u8,
        ]);
        bytes(&self.selector.to_le_bytes());
    }
    pub fn new(selector: u16, requested: u8) -> Self {
        Self {
            phase: 0,
            cursor: 0,
            requested,
            selector,
            finished: false,
            failed: false,
        }
    }
    pub fn run(
        &mut self,
        fast: bool,
        owner: &mut impl DevelopmentOwner,
    ) -> io::Result<DevelopmentResult> {
        if self.failed {
            return Err(io::Error::other("model development previously failed"));
        }
        if self.finished {
            return Ok(DevelopmentResult::Complete);
        }
        let result = self.run_inner(fast, owner);
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    fn run_inner(
        &mut self,
        fast: bool,
        owner: &mut impl DevelopmentOwner,
    ) -> io::Result<DevelopmentResult> {
        if !owner.source_available()? {
            return Ok(DevelopmentResult::SourceUnavailable);
        }
        loop {
            match self.phase {
                0 => {
                    owner.decode_auxiliary(0)?;
                    owner.decode_auxiliary(2)?;
                    owner.set_file_status(0x0c)?;
                    self.phase = 3;
                }
                3 => {
                    self.phase = if self.requested & 15 == 0 { 4 } else { 1 };
                    self.cursor = 0;
                }
                1 => {
                    let index = self.cursor;
                    if index >= 4 {
                        return Err(io::Error::other("model animation cursor outside4"));
                    }
                    self.cursor = self.cursor.wrapping_add(1);
                    let selector = self.selector | ANIMATION_PREFIXES[index as usize];
                    let started = self.requested & (1 << index) != 0
                        && owner.member_exists(index + 4)?
                        && !owner.animation_available(selector)?
                        && owner.begin_decode(
                            index + 4,
                            Buffer::Animation(index),
                            64,
                            64,
                            !fast,
                        )?;
                    if started && !fast {
                        self.phase = 2;
                    } else if self.cursor == 4 {
                        self.phase = 4;
                        self.cursor = 0;
                    }
                }
                2 => {
                    if owner.continue_decode(0x10000)? {
                        if self.cursor == 4 {
                            self.phase = 4;
                            self.cursor = 0;
                        } else {
                            self.phase = 1;
                        }
                    }
                }
                4 => {
                    let started = owner.begin_decode(1, Buffer::Model, 128, 128, !fast)?;
                    self.phase = if started && !fast { 5 } else { 6 };
                }
                5 => {
                    if owner.continue_decode(0x10000)? {
                        self.phase = 6;
                    }
                }
                6 => {
                    owner.publish_model()?;
                    if owner.has_buffer(Buffer::Action) {
                        owner.publish_buffer(Buffer::Action, self.selector)?;
                    }
                    for index in 0..4 {
                        let buffer = Buffer::Animation(index);
                        if owner.has_buffer(buffer) {
                            owner.publish_buffer(
                                buffer,
                                self.selector | ANIMATION_PREFIXES[index as usize],
                            )?;
                        }
                    }
                    owner.release_development()?;
                    self.finished = true;
                    return Ok(DevelopmentResult::Complete);
                }
                _ => return Err(io::Error::other("model development phase outside7")),
            }
            if !fast {
                return Ok(DevelopmentResult::Pending);
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/model_development/tests.rs"]
mod tests;
