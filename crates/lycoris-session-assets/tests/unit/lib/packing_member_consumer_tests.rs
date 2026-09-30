use super::*;
use lycoris_engine::world::packing_files::{Completion, LoadResult, PackingFiles};

struct NoDirectSource;
impl AssetSource for NoDirectSource {
    fn indices(&self) -> Vec<DiskIndex> {
        Vec::new()
    }
    fn size(&self, _: DiskIndex) -> io::Result<u64> {
        panic!("packed alias must precede direct character source")
    }
    fn read_range(&self, _: DiskIndex, _: u64, _: u64) -> io::Result<Vec<u8>> {
        panic!("packed alias must precede direct character source")
    }
}

#[test]
fn action_member_reaches_vfs_consumer_before_direct_source() -> io::Result<()> {
    // Inner action Kods has one member; its own packed extent, not an
    // indexed direct-region length, determines the script bytes.
    let mut action = b"Kods".to_vec();
    action.extend_from_slice(&1u32.to_le_bytes());
    action.extend_from_slice(&0u32.to_le_bytes());
    action.extend_from_slice(b"packed action");
    let mut pack = b"Kods".to_vec();
    pack.extend_from_slice(&0x2000_0002u32.to_le_bytes());
    pack.extend_from_slice(&0u32.to_le_bytes());
    pack.extend_from_slice(&(action.len() as u32).to_le_bytes());
    // Character 1, native action category 7, action entry 2.
    pack.extend_from_slice(&0x7002_0001u32.to_le_bytes());
    pack.extend_from_slice(&0u32.to_le_bytes());
    pack.extend_from_slice(&action);
    let bytes: Arc<[u8]> = pack.into();
    let mut files = PackingFiles::default();
    let LoadResult::Started { generation, .. } = files.load(0, 1, Some(bytes.len() as u64), true)
    else {
        panic!("fixture pack must start")
    };
    assert_eq!(files.complete(0, generation, bytes)?, Completion::Installed);
    let address: vfs::Address = "1207#7.2/0".parse()?;
    let mut reader = vfs::Vfs::new(&NoDirectSource, 1024);
    assert_eq!(
        SourceAssets::read_character_vfs(&files, &mut reader, &address)?,
        b"packed action"
    );
    Ok(())
}

#[test]
fn public_action_script_lookup_uses_packed_record_then_direct_fallback() -> io::Result<()> {
    use std::{cell::Cell, rc::Rc};
    struct Source {
        index: Vec<u8>,
        direct_queries: Rc<Cell<u32>>,
    }
    impl AssetSource for Source {
        fn indices(&self) -> Vec<DiskIndex> {
            vec![DiskIndex(5)]
        }
        fn size(&self, disk: DiskIndex) -> io::Result<u64> {
            if disk.0 == 5 {
                return Ok(self.index.len() as u64);
            }
            if disk.0 == 1207 {
                self.direct_queries.set(self.direct_queries.get() + 1);
            }
            Err(io::ErrorKind::NotFound.into())
        }
        fn read_range(&self, disk: DiskIndex, offset: u64, length: u64) -> io::Result<Vec<u8>> {
            if disk.0 != 5 {
                return Err(io::ErrorKind::NotFound.into());
            }
            let start = offset as usize;
            Ok(self.index[start..start + length as usize].to_vec())
        }
    }
    let mut index = b"Kods".to_vec();
    index.extend_from_slice(&1u32.to_le_bytes());
    index.extend_from_slice(&u32::MAX.to_le_bytes());
    let direct_queries = Rc::new(Cell::new(0));
    let source = Source {
        index,
        direct_queries: Rc::clone(&direct_queries),
    };
    let mut assets = SourceAssets::new(Box::new(source), GameBuild::Usa)?;

    // Action record member 4 is the authored mode-D EVD; direct disk 1207
    // is intentionally unavailable, so only a real packed consumer works.
    let evd = b"EVD\x01packed-action-script";
    let mut action = b"Kods".to_vec();
    action.extend_from_slice(&5u32.to_le_bytes());
    for _ in 0..4 {
        action.extend_from_slice(&u32::MAX.to_le_bytes());
    }
    action.extend_from_slice(&0u32.to_le_bytes());
    action.extend_from_slice(evd);
    let mut pack = b"Kods".to_vec();
    pack.extend_from_slice(&0x2000_0002u32.to_le_bytes());
    pack.extend_from_slice(&0u32.to_le_bytes());
    pack.extend_from_slice(&(action.len() as u32).to_le_bytes());
    pack.extend_from_slice(&0x7002_0001u32.to_le_bytes());
    pack.extend_from_slice(&0u32.to_le_bytes());
    pack.extend_from_slice(&action);
    let bytes: Arc<[u8]> = pack.into();
    let mut files = PackingFiles::default();
    let LoadResult::Started { generation, .. } = files.load(0, 1, Some(bytes.len() as u64), true)
    else {
        panic!("fixture pack must start")
    };
    files.complete(0, generation, bytes)?;
    assets.set_packing_files(&files);
    let script = assets.person_act_script_for_action(1, 0, 2, 4, None)?;
    assert_eq!(script.as_deref(), Some(&evd[..]));
    assert_eq!(direct_queries.get(), 0);

    files.release(0);
    assets.set_packing_files(&files);
    let err = assets
        .person_act_script_for_action(1, 0, 2, 4, None)
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
    assert_eq!(direct_queries.get(), 1);
    Ok(())
}
