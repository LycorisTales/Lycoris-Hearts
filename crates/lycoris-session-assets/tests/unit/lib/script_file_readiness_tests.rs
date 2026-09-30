use super::*;
use std::{cell::Cell, rc::Rc};

fn kods(words: &[u32]) -> Vec<u8> {
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&(words.len() as u32).to_le_bytes());
    for word in words {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes
}

struct EventSource {
    index: Vec<u8>,
    low: Vec<u8>,
    high: Vec<u8>,
    reads: Rc<Cell<[u32; 2]>>,
}

impl AssetSource for EventSource {
    fn indices(&self) -> Vec<DiskIndex> {
        vec![DiskIndex(5), DiskIndex(186), DiskIndex(187)]
    }

    fn size(&self, disk: DiskIndex) -> io::Result<u64> {
        Ok(match disk.0 {
            5 => self.index.len() as u64,
            186 => self.low.len() as u64,
            187 => self.high.len() as u64,
            _ => return Err(io::ErrorKind::NotFound.into()),
        })
    }

    fn read_range(&self, disk: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        let bytes = match disk.0 {
            5 => &self.index,
            186 => {
                let [low, high] = self.reads.get();
                self.reads.set([low + 1, high]);
                &self.low
            }
            187 => {
                let [low, high] = self.reads.get();
                self.reads.set([low, high + 1]);
                &self.high
            }
            _ => return Err(io::ErrorKind::NotFound.into()),
        };
        let start = usize::try_from(offset).map_err(io::Error::other)?;
        let end = start + usize::try_from(length).map_err(io::Error::other)?;
        bytes
            .get(start..end)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| invalid("fixture read outside disk".into()))
    }
}

#[test]
fn selected_script_file_is_ready_from_its_record_and_reuses_resident_bytes() -> io::Result<()> {
    use lycoris_engine::world::EventAssets;

    let empty_record = kods(&[]);
    let mut low = empty_record.clone();
    low.extend_from_slice(&empty_record);
    let high = empty_record;
    let low_directory = kods(&[0, 8, 8, 16]);
    let high_directory = kods(&[0, 8]);
    let mut outer_slots = vec![u32::MAX; 10];
    outer_slots[0] = 0;
    outer_slots[9] = low_directory.len() as u32;
    let mut index = kods(&outer_slots);
    index.extend_from_slice(&low_directory);
    index.extend_from_slice(&high_directory);
    let reads = Rc::new(Cell::new([0, 0]));
    let source = EventSource {
        index,
        low,
        high,
        reads: Rc::clone(&reads),
    };
    let mut assets = SourceAssets::new(Box::new(source), GameBuild::Unknown)?;

    assert_eq!(assets.script_file_ready(0)?, Some(true));
    assert_eq!(assets.script_file_ready(0)?, Some(true));
    assert_eq!(reads.get(), [1, 0]);
    assert_eq!(assets.script_file_ready(2)?, Some(true));
    assert_eq!(assets.script_file_ready(0x8000)?, Some(true));
    assert_eq!(reads.get(), [2, 1]);
    assert_eq!(assets.script_file_ready(1)?, Some(false));
    assert_eq!(assets.script_file_ready(-1)?, Some(false));
    assert_eq!(reads.get(), [2, 1]);
    Ok(())
}
