use lycoris_engine::world::packing_files::{Completion, LoadRefusal, LoadResult, PackingFiles};
use std::{io, sync::Arc};

fn pack(aliases: &[u32], members: &[&[u8]]) -> Arc<[u8]> {
    assert_eq!(aliases.len(), members.len());
    let count = aliases.len() + 1;
    let mut bytes = b"Kods".to_vec();
    bytes.extend_from_slice(&(0x2000_0000u32 | count as u32).to_le_bytes());
    let mut offset = 0u32;
    for member in members {
        bytes.extend_from_slice(&offset.to_le_bytes());
        offset += member.len() as u32;
    }
    bytes.extend_from_slice(&offset.to_le_bytes());
    for alias in aliases {
        bytes.extend_from_slice(&alias.to_le_bytes());
    }
    bytes.extend_from_slice(&0u32.to_le_bytes());
    for member in members {
        bytes.extend_from_slice(member);
    }
    bytes.into()
}

fn install(rows: &mut PackingFiles, row: usize, file: u16, bytes: Arc<[u8]>) -> io::Result<u64> {
    let LoadResult::Started { generation, disk } =
        rows.load(row, file, Some(bytes.len() as u64), true)
    else {
        panic!("source-backed pack must start");
    };
    assert_eq!(disk, 2425 + u32::from(file));
    assert_eq!(rows.load_status(row as i32), 2);
    assert_eq!(
        rows.complete(row, generation, bytes)?,
        Completion::Installed
    );
    assert_eq!(rows.load_status(row as i32), 4);
    Ok(generation)
}

#[test]
fn packing_rows_replace_release_and_ignore_stale_completion() -> io::Result<()> {
    let mut rows = PackingFiles::default();
    let old = pack(&[0x7002_040d], &[b"old member"]);
    let new = pack(&[0x7002_040d], &[b"new member"]);
    let old_generation = install(&mut rows, 0, 1, Arc::clone(&old))?;
    assert_eq!(
        rows.character_member(1037, 7, 2)?.as_deref(),
        Some(&b"old member"[..])
    );
    assert_eq!(
        rows.load(0, 1, Some(old.len() as u64), false),
        LoadResult::AlreadySelected
    );

    let LoadResult::Started { generation, .. } = rows.load(0, 2, Some(new.len() as u64), true)
    else {
        panic!("replacement must begin")
    };
    assert_eq!(rows.character_member(1037, 7, 2)?, None);
    assert_eq!(rows.complete(0, old_generation, old)?, Completion::Stale);
    assert_eq!(rows.complete(0, generation, new)?, Completion::Installed);
    assert_eq!(
        rows.character_member(1037, 7, 2)?.as_deref(),
        Some(&b"new member"[..])
    );
    assert!(rows.release(0));
    assert_eq!(rows.load_status(-1), 0);
    assert_eq!(rows.character_member(1037, 7, 2)?, None);
    assert!(!rows.release(8));
    assert_eq!(rows.load_status(8), 0);
    Ok(())
}

#[test]
fn packing_lookup_uses_first_ready_alias_then_direct_fallback() -> io::Result<()> {
    let mut rows = PackingFiles::default();
    install(&mut rows, 1, 5, pack(&[0x7002_040d], &[b"second row"]))?;
    install(&mut rows, 0, 6, pack(&[0x7002_040d], &[b"first row"]))?;
    assert_eq!(
        rows.character_member(1037, 7, 2)?.as_deref(),
        Some(&b"first row"[..])
    );
    assert_eq!(rows.character_member(1037, 7, 3)?, None);
    rows.release(0);
    assert_eq!(
        rows.character_member(1037, 7, 2)?.as_deref(),
        Some(&b"second row"[..])
    );
    Ok(())
}

#[test]
fn packing_load_native_refusals_preserve_existing_row() -> io::Result<()> {
    let mut rows = PackingFiles::default();
    let bytes = pack(&[0x7002_040d], &[b"kept"]);
    install(&mut rows, 0, 1, bytes)?;
    assert_eq!(
        rows.load(8, 2, Some(100), true),
        LoadResult::Refused(LoadRefusal::RowOutOfRange)
    );
    assert_eq!(
        rows.load(0, 0, Some(100), true),
        LoadResult::Refused(LoadRefusal::ZeroFile)
    );
    assert_eq!(
        rows.load(0, 2, Some(0), true),
        LoadResult::Refused(LoadRefusal::MissingSource)
    );
    assert_eq!(
        rows.load(0, 2, Some(100), false),
        LoadResult::Refused(LoadRefusal::AdmissionDisabled)
    );
    assert_eq!(
        rows.character_member(1037, 7, 2)?.as_deref(),
        Some(&b"kept"[..])
    );
    Ok(())
}

#[test]
fn packed_member_uses_its_own_extent_for_inner_vfs_traversal() -> io::Result<()> {
    use lycoris_core::DiskIndex;
    use lycoris_formats::{
        source::AssetSource,
        vfs::{Address, Vfs},
    };

    struct NoSource;
    impl AssetSource for NoSource {
        fn indices(&self) -> Vec<DiskIndex> {
            Vec::new()
        }
        fn size(&self, _: DiskIndex) -> io::Result<u64> {
            panic!("prepared member must not read source size")
        }
        fn read_range(&self, _: DiskIndex, _: u64, _: u64) -> io::Result<Vec<u8>> {
            panic!("prepared member must not read source bytes")
        }
    }

    // The ordinary direct region could be a different length (five bytes);
    // the selected pack member itself contains the Kods table and payload.
    let mut member = b"Kods".to_vec();
    member.extend_from_slice(&1u32.to_le_bytes());
    member.extend_from_slice(&0u32.to_le_bytes());
    member.extend_from_slice(b"native payload");
    let address: Address = "1207#0.1/0".parse()?;
    let reader = Vfs::new(&NoSource, 1024);
    assert_eq!(reader.read_prepared(&address, member)?, b"native payload");
    Ok(())
}

#[test]
fn authored_packing_load_completes_between_runs_and_restores_on_seek() -> io::Result<()> {
    use crate::common::{self, command, evd};
    use lycoris_core::{DiskIndex, GameBuild, Tick};
    use lycoris_engine::{
        session::PlaybackSession,
        world::{EventAssets, PlaybackPolicy},
    };
    use std::{cell::RefCell, rc::Rc};

    #[derive(Default)]
    struct Calls {
        sizes: usize,
        preparations: usize,
        statuses: Vec<u16>,
        member_values: Vec<Option<Vec<u8>>>,
    }
    struct Assets {
        bytes: Arc<[u8]>,
        calls: Rc<RefCell<Calls>>,
    }
    impl EventAssets for Assets {
        fn packing_file_size(&mut self, file: u16) -> io::Result<Option<u64>> {
            assert_eq!(file, 1);
            self.calls.borrow_mut().sizes += 1;
            Ok(Some(self.bytes.len() as u64))
        }
        fn prepare_packing_file(&mut self, file: u16) -> io::Result<Option<Arc<[u8]>>> {
            assert_eq!(file, 1);
            self.calls.borrow_mut().preparations += 1;
            Ok(Some(Arc::clone(&self.bytes)))
        }
        fn set_packing_files(&mut self, files: &PackingFiles) {
            let mut calls = self.calls.borrow_mut();
            calls.statuses.push(files.load_status(0));
            calls.member_values.push(
                files
                    .character_member(1037, 7, 2)
                    .unwrap()
                    .map(|v| v.to_vec()),
            );
        }
        fn package_facts(
            &mut self,
            _: DiskIndex,
        ) -> io::Result<Option<lycoris_engine::world::PackageFacts>> {
            Ok(None)
        }
    }

    for build in [GameBuild::Usa, GameBuild::Japan] {
        let bytes = pack(&[0x7002_040d], &[b"visible packed member"]);
        let calls = Rc::new(RefCell::new(Calls::default()));
        let mut words = vec![0, 0];
        words.extend(command(0x1e, 0x00, &[1])); // load pack 1 into row 0
        words.extend(command(0x10, 0, &[501 | (1 << 16)])); // observe ready on next Run
        words.extend(command(0x1e, 0x01, &[])); // release row 0
        words.extend(command(0x00, 0, &[]));
        let mut session = PlaybackSession::start(
            common::prepared_for(evd(&words), build),
            Box::new(Assets {
                bytes,
                calls: Rc::clone(&calls),
            }),
            common::session_options(),
        )?;
        assert_eq!(
            session.world().policy.accuracy,
            PlaybackPolicy::default().accuracy
        );
        session.run()?;
        assert_eq!(session.world().packing_files.load_status(0), 2);
        assert_eq!(session.world().packing_files.pending().count(), 1);
        assert_eq!(calls.borrow().preparations, 0);
        session.run()?;
        assert_eq!(session.world().packing_files.load_status(0), 4);
        assert_eq!(
            session
                .world()
                .packing_files
                .character_member(1037, 7, 2)?
                .as_deref(),
            Some(&b"visible packed member"[..])
        );
        let ready_digest = session.last_digest().to_owned();
        session.run()?;
        assert_eq!(session.world().packing_files.load_status(0), 0);
        assert_eq!(calls.borrow().preparations, 1);
        let transitions = {
            let calls = calls.borrow();
            let mut changes = Vec::new();
            for (status, member) in calls.statuses.iter().zip(&calls.member_values) {
                if changes.last().map(|(prior, _)| prior) != Some(status) {
                    changes.push((*status, member.clone()));
                }
            }
            changes
        };
        assert_eq!(
            transitions,
            vec![
                (0, None),
                (2, None),
                (4, Some(b"visible packed member".to_vec())),
                (0, None),
            ]
        );

        session.seek(Tick(1), |_| false)?;
        assert_eq!(session.world().packing_files.load_status(0), 2);
        session.run()?;
        assert_eq!(session.world().packing_files.load_status(0), 4);
        assert_eq!(session.last_digest(), ready_digest);
        assert_eq!(calls.borrow().preparations, 2);
    }
    Ok(())
}

#[test]
fn strict_unowned_packing_source_rolls_back_authored_command() -> io::Result<()> {
    use crate::common::{self, command, evd};
    use lycoris_engine::{
        accuracy::UnsupportedBehavior, session::PlaybackSession, world::EventAssets,
    };
    struct Unowned;
    impl EventAssets for Unowned {}
    let mut words = vec![0, 0];
    words.extend(command(0x1e, 0x00, &[1]));
    words.extend(command(0x00, 0, &[]));
    let mut session = PlaybackSession::start(
        common::prepared_usa(evd(&words)),
        Box::new(Unowned),
        common::session_options(),
    )?;
    let initial_digest = session.last_digest().to_owned();
    let error = session
        .run()
        .expect_err("missing source metadata must stop strictly");
    let fault = error
        .get_ref()
        .and_then(|v| v.downcast_ref::<UnsupportedBehavior>())
        .expect("typed stop");
    assert_eq!(fault.finding, "SC20");
    assert_eq!(session.tick().0, 0);
    assert_eq!(session.last_digest(), initial_digest);
    assert!(session.world().packing_files.is_pristine());
    Ok(())
}
