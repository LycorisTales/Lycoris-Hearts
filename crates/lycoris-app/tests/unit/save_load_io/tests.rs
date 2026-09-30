use super::*;

struct StorageFixture(std::path::PathBuf);

impl StorageFixture {
    fn new() -> io::Result<Self> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let base = workspace.join("target").join("save-storage-tests");
        std::fs::create_dir_all(&base)?;
        let path = base.join(format!(
            "{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for StorageFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn region_storage_isolated_slots_never_fall_back_to_flat_or_other_region_files() -> io::Result<()> {
    use lycoris_core::GameBuild;
    let fixture = StorageFixture::new()?;
    let root = fixture.0.join("Lycoris Tales").join("saves");
    std::fs::create_dir_all(&root)?;
    let unclassified = root.join("slot-03.lycorissave");
    std::fs::write(&unclassified, b"unclassified legacy save")?;
    let english = store_for_build(&root, GameBuild::Usa)?;
    let japanese = store_for_build(&root, GameBuild::Japan)?;
    assert_eq!(english.directory(), root.join("eng"));
    assert_eq!(japanese.directory(), root.join("jpn"));
    assert!(english.list_slots()?.is_empty());
    assert!(japanese.list_slots()?.is_empty());
    let state = lycoris_engine::game_state::PersistentGameState::blank()?;
    assert_eq!(
        english.save(3, GameBuild::Usa, &state, 123, SaveDecision::SaveIfEmpty)?,
        SaveOutcome::Saved
    );
    assert_eq!(
        japanese.load(3).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert!(japanese.list_slots()?.is_empty());
    assert_eq!(
        japanese.save(3, GameBuild::Japan, &state, 456, SaveDecision::SaveIfEmpty)?,
        SaveOutcome::Saved
    );
    assert_eq!(english.load(3)?.playtime, 123);
    assert_eq!(japanese.load(3)?.playtime, 456);
    assert_eq!(
        english.save(3, GameBuild::Usa, &state, 789, SaveDecision::SaveIfEmpty)?,
        SaveOutcome::NeedsOverwrite
    );
    assert_eq!(english.load(3)?.playtime, 123);
    assert_eq!(std::fs::read(&unclassified)?, b"unclassified legacy save");
    Ok(())
}

#[test]
fn region_storage_rejects_unidentified_sources_without_creating_directories() -> io::Result<()> {
    let fixture = StorageFixture::new()?;
    let root = fixture.0.join("saves");
    for build in [
        lycoris_core::GameBuild::Unknown,
        lycoris_core::GameBuild::Debug,
    ] {
        assert_eq!(
            store_for_build(&root, build).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    assert!(!root.exists());
    Ok(())
}

#[test]
fn disconnected_job_reports_original_sequence_and_releases_busy_state() {
    let (sender, receiver) = mpsc::sync_channel(1);
    let mut owner = SaveLoadIo::new(SaveStore::new("unused-save-io-test"));
    owner.pending = Some(Pending {
        sequence: 91,
        receiver,
    });
    assert!(owner.poll().is_none());
    assert_eq!(
        owner.start(92, Operation::Catalog).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(owner.pending_sequence(), Some(91));
    drop(sender);
    let reply = owner.poll().expect("disconnection completion");
    assert_eq!(reply.sequence, 91);
    assert_eq!(reply.result.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    assert_eq!(owner.pending_sequence(), None);
    assert!(owner.poll().is_none());
}

#[test]
fn unconsumed_completion_cannot_be_replaced() {
    let (sender, receiver) = mpsc::sync_channel(1);
    sender
        .send(Ok(Output::Saved(SaveOutcome::NeedsOverwrite)))
        .unwrap();
    let mut owner = SaveLoadIo::new(SaveStore::new("unused-save-io-test"));
    owner.pending = Some(Pending {
        sequence: 17,
        receiver,
    });
    assert_eq!(
        owner
            .start(18, Operation::Load { slot: 1 })
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    let reply = owner.poll().unwrap();
    assert_eq!(reply.sequence, 17);
    assert!(matches!(
        reply.result,
        Ok(Output::Saved(SaveOutcome::NeedsOverwrite))
    ));
    assert!(owner.poll().is_none());
}
