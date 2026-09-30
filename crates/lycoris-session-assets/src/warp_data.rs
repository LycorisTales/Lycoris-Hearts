use lycoris_core::DiskIndex;
use lycoris_formats::{kods::Kods, source::AssetSource};
use std::{io, sync::Arc};

#[derive(Clone)]
pub struct Region {
    pub points: Arc<[u8]>,
    pub names: Arc<[u8]>,
}

#[derive(Clone)]
pub struct WarpSource {
    pub regions: [Region; 3],
}

impl WarpSource {
    pub fn load(source: &dyn AssetSource) -> io::Result<Option<Self>> {
        let index_disk = DiskIndex(5);
        let length = source.size(index_disk)?;
        if length > 32 * 1024 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "warp index disc file 5 exceeds bound",
            ));
        }
        let index = source.read_range(index_disk, 0, length)?;
        let root = Kods::parse(&index, 0)?;
        let Some(directory_at) = root.internal_address(25)? else {
            return Ok(None);
        };
        let directory = Kods::parse(&index, directory_at)?;
        let disk = DiskIndex(206);
        let Some(span) = directory.external_span(8, source.size(disk)?)? else {
            return Ok(None);
        };
        if span.end - span.start > 32 * 1024 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "warp OtherData 8 exceeds bound",
            ));
        }
        let bytes = source.read_range(disk, span.start, span.end - span.start)?;
        let table = Kods::parse(&bytes, 0)?;
        let slices = table.internal_slices()?;
        let member = |slot: usize| -> io::Result<Arc<[u8]>> {
            let slice = slices
                .iter()
                .find(|slice| slice.slot == slot)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("warp OtherData 8 member {slot} absent"),
                    )
                })?;
            Ok(Arc::from(
                bytes
                    .get(slice.offset..slice.offset + slice.bytes)
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            "warp OtherData member range invalid",
                        )
                    })?,
            ))
        };
        Ok(Some(Self {
            regions: [
                Region {
                    points: member(1)?,
                    names: member(2)?,
                },
                Region {
                    points: member(3)?,
                    names: member(4)?,
                },
                Region {
                    points: member(5)?,
                    names: member(6)?,
                },
            ],
        }))
    }
}

#[cfg(test)]
#[path = "../tests/unit/warp_data/tests.rs"]
mod tests;
