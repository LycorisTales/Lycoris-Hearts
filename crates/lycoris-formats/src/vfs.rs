//! Typed virtual addresses and bounded preparation-time traversal.
use crate::{
    chain,
    datacenter::{self, DataCenter},
    kods::Kods,
    slz,
    source::AssetSource,
};
use lycoris_core::DiskIndex;
use std::{io, str::FromStr};
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Step {
    Internal(usize),
    Decompress(usize),
    Segment(usize),
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Address {
    pub disk: DiskIndex,
    pub region: Option<(usize, Option<usize>)>,
    pub steps: Vec<Step>,
}
impl FromStr for Address {
    type Err = io::Error;
    fn from_str(text: &str) -> io::Result<Self> {
        if text.len() > 4096 {
            return Err(invalid("VFS path too long"));
        }
        let mut rest = text;
        fn number(rest: &mut &str) -> io::Result<usize> {
            let length = rest.bytes().take_while(u8::is_ascii_digit).count();
            if length == 0 {
                return Err(invalid("VFS path requires an unsigned index"));
            }
            let value = rest[..length]
                .parse()
                .map_err(|_| invalid("VFS index overflow"))?;
            *rest = &rest[length..];
            Ok(value)
        }
        let disk = DiskIndex(
            u32::try_from(number(&mut rest)?).map_err(|_| invalid("disk index overflow"))?,
        );
        let region = if let Some(tail) = rest.strip_prefix('#') {
            rest = tail;
            let kind = number(&mut rest)?;
            if kind >= 9 {
                return Err(invalid("datacenter kind must be below nine"));
            }
            let entry = if let Some(tail) = rest.strip_prefix('.') {
                rest = tail;
                Some(number(&mut rest)?)
            } else {
                None
            };
            Some((kind, entry))
        } else {
            None
        };
        let mut steps = Vec::new();
        while !rest.is_empty() {
            if steps.len() == 64 {
                return Err(invalid("VFS traversal exceeds step budget"));
            }
            let delimiter = rest.as_bytes()[0];
            rest = rest
                .get(1..)
                .ok_or_else(|| invalid("invalid VFS delimiter"))?;
            let index = number(&mut rest)?;
            steps.push(match delimiter {
                b'/' => Step::Internal(index),
                b'~' => Step::Decompress(index),
                b':' => Step::Segment(index),
                _ => return Err(invalid("invalid VFS delimiter")),
            });
        }
        Ok(Self {
            disk,
            region,
            steps,
        })
    }
}

/// Whether `error` is [`Vfs::read`]'s answer for an address the engine finds
/// nothing at (no kind region, no entry, no internal slot) rather than data it
/// cannot read.
pub fn is_absent(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::InvalidInput
        && matches!(
            error.to_string().as_str(),
            "missing datacenter region" | "missing datacenter entry" | "missing internal Kods slot"
        )
}

/// Owns datacenter preparation for one source. Caller validates source revisions
/// around preparation; never invoke from simulation or audio callbacks.
pub struct Vfs<'a> {
    source: &'a dyn AssetSource,
    center: Option<DataCenter>,
    limit: usize,
}
impl<'a> Vfs<'a> {
    pub fn new(source: &'a dyn AssetSource, limit: usize) -> Self {
        Self {
            source,
            center: None,
            limit,
        }
    }

    #[must_use]
    pub fn with_center(source: &'a dyn AssetSource, limit: usize, center: DataCenter) -> Self {
        Self {
            source,
            center: Some(center),
            limit,
        }
    }

    /// The datacenter this reader uses, loading it on first use.
    pub fn center(&mut self) -> io::Result<&mut DataCenter> {
        if self.center.is_none() {
            self.center = Some(DataCenter::load(self.source, self.limit)?);
        }
        self.center
            .as_mut()
            .ok_or_else(|| invalid("missing datacenter"))
    }

    /// Hand the datacenter back so the next reader can start from it.
    #[must_use]
    pub fn into_center(self) -> Option<DataCenter> {
        self.center
    }
    pub fn read(&mut self, address: &Address) -> io::Result<Vec<u8>> {
        if address.steps.len() > 64 {
            return Err(invalid("VFS traversal exceeds step budget"));
        }
        let size = self.source.size(address.disk)?;
        let (offset, length) = if let Some((kind, entry)) = address.region {
            let entity = datacenter::entity_for_disk(address.disk)
                .ok_or_else(|| invalid("disk file is not an entity archive"))?;
            let regions = self.center()?.regions(entity, size)?;
            let region = regions
                .iter()
                .find(|r| r.kind == kind)
                .ok_or_else(|| invalid("missing datacenter region"))?;
            if let Some(slot) = entry {
                let entry = region
                    .entries
                    .iter()
                    .find(|e| e.slot == slot)
                    .ok_or_else(|| invalid("missing datacenter entry"))?;
                (entry.offset, entry.bytes)
            } else {
                (region.offset, region.bytes)
            }
        } else {
            (0, size)
        };
        if length > self.limit as u64 {
            return Err(invalid("VFS read exceeds byte budget"));
        }
        let data = self.source.read_range(address.disk, offset, length)?;
        self.read_prepared(address, data)
    }

    pub fn read_prepared(&self, address: &Address, mut data: Vec<u8>) -> io::Result<Vec<u8>> {
        if address.steps.len() > 64 || data.len() > self.limit {
            return Err(invalid("prepared VFS payload exceeds budget"));
        }
        for step in &address.steps {
            match *step {
                Step::Internal(slot) => {
                    // `GetKodsAddress` (USA 0x304DD0..0x304DF4) answers -1 for
                    // a buffer without the `Kods` magic, as for an empty slot.
                    // ReMiX entity 12's model entries 3 and 5 start mid-way
                    // through other bytes (its packer rounded the entry
                    // offsets down to a sector), so they hold no table.
                    if data.get(..4) != Some(b"Kods") {
                        return Err(invalid("missing internal Kods slot"));
                    }
                    let start = Kods::parse(&data, 0)?
                        .internal_address(slot)?
                        .ok_or_else(|| invalid("missing internal Kods slot"))?;
                    // An engine pointer has no size. Keep the enclosing tail until
                    // a self-describing codec/segment supplies its precise extent.
                    data.drain(..start);
                }
                Step::Decompress(block) => {
                    data = slz::decode_chain(&data, self.limit, 1024)?
                        .into_iter()
                        .nth(block)
                        .ok_or_else(|| invalid("missing compressed block"))?;
                }
                Step::Segment(index) => {
                    let segments = chain::segments(&data, 65536)?;
                    let segment = segments
                        .get(index)
                        .ok_or_else(|| invalid("missing package segment"))?;
                    let (start, length) = (segment.offset, segment.data.len());
                    data.truncate(start + length);
                    data.drain(..start);
                }
            }
        }
        Ok(data)
    }
}
