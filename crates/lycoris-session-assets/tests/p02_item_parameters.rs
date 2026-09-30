use lycoris_core::{DiskIndex, GameBuild};
use lycoris_engine::world::EventAssets;
use lycoris_formats::source::AssetSource;
use lycoris_session_assets::SourceAssets;
use std::{cell::Cell, io, rc::Rc, sync::Arc};

struct ItemSource {
    encoded: Option<Vec<u8>>,
    reads: Rc<Cell<u32>>,
}

impl AssetSource for ItemSource {
    fn indices(&self) -> Vec<DiskIndex> {
        let mut indices = vec![DiskIndex(5)];
        if self.encoded.is_some() {
            indices.push(DiskIndex(23));
        }
        indices
    }

    fn size(&self, disk: DiskIndex) -> io::Result<u64> {
        match disk.0 {
            5 => Ok(8),
            23 => self
                .encoded
                .as_ref()
                .map(|bytes| bytes.len() as u64)
                .ok_or_else(|| io::ErrorKind::NotFound.into()),
            _ => Err(io::ErrorKind::NotFound.into()),
        }
    }

    fn read_range(&self, disk: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        let index = b"Kods\0\0\0\0";
        let bytes = match disk.0 {
            5 => index.as_slice(),
            23 => {
                self.reads.set(self.reads.get() + 1);
                self.encoded
                    .as_deref()
                    .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?
            }
            _ => return Err(io::ErrorKind::NotFound.into()),
        };
        let start = usize::try_from(offset).map_err(io::Error::other)?;
        let end = start
            .checked_add(usize::try_from(length).map_err(io::Error::other)?)
            .ok_or_else(|| io::Error::other("source range overflow"))?;
        bytes
            .get(start..end)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))
    }
}

fn stored_slz(bytes: &[u8]) -> Vec<u8> {
    let mut out = b"SLZ\0".to_vec();
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(bytes);
    out
}

#[test]
fn source_item_table_is_decoded_once_and_shared() -> io::Result<()> {
    let mut records = vec![0; 28 * 2 + 3];
    records[28 + 0x14] = 0x10;
    let reads = Rc::new(Cell::new(0));
    let mut assets = SourceAssets::new(
        Box::new(ItemSource {
            encoded: Some(stored_slz(&records)),
            reads: reads.clone(),
        }),
        GameBuild::Usa,
    )?;
    let first = assets.item_parameter_table()?.expect("kind-5 data");
    let second = assets.item_parameter_table()?.expect("cached kind-5 data");
    assert_eq!(first.as_ref(), records);
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(reads.get(), 1);
    Ok(())
}

#[test]
fn missing_item_file_is_cached_as_absent() -> io::Result<()> {
    let reads = Rc::new(Cell::new(0));
    let mut assets = SourceAssets::new(
        Box::new(ItemSource {
            encoded: None,
            reads: reads.clone(),
        }),
        GameBuild::Usa,
    )?;
    assert!(assets.item_parameter_table()?.is_none());
    assert!(assets.item_parameter_table()?.is_none());
    assert_eq!(reads.get(), 0);
    Ok(())
}

#[test]
fn malformed_present_item_file_is_refused() -> io::Result<()> {
    let mut assets = SourceAssets::new(
        Box::new(ItemSource {
            encoded: Some(stored_slz(&[0; 27])),
            reads: Rc::new(Cell::new(0)),
        }),
        GameBuild::Usa,
    )?;
    assert_eq!(
        assets.item_parameter_table().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    Ok(())
}
