use super::{
    BAKE_BYTES, Budgets, Removal, Room, VERSION, VERSION_FILE, begin, bytes_on_disk, is_complete,
    is_current, remove, room,
};

#[test]
fn a_bake_may_start_with_room_or_where_the_host_cannot_say() {
    let needs = |free| Room { needed: 100, free };
    assert!(needs(Some(100)).enough());
    assert!(!needs(Some(99)).enough());
    assert!(needs(None).enough(), "an unknown volume is not refused");
}

#[test]
fn a_resumed_bake_needs_less_and_a_rebuild_frees_what_is_there() -> std::io::Result<()> {
    let cache = folder("room");
    begin(&cache, false)?;
    std::fs::write(cache.join("a.ltx"), [0u8; 4096])?;
    let held = bytes_on_disk(&cache);
    let (resumed, rebuilt) = (room(&cache, false), room(&cache, true));
    // Another version's files are not resumed from: all of it is needed.
    std::fs::write(cache.join(VERSION_FILE), "0\n")?;
    let stale = room(&cache, false);
    remove(&cache)?;
    assert_eq!(resumed.needed, BAKE_BYTES - held);
    assert_eq!(rebuilt.needed, BAKE_BYTES);
    assert_eq!(stale.needed, BAKE_BYTES);
    Ok(())
}

fn folder(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("lycoris-upscaled-{name}-{}", std::process::id()))
}

#[test]
fn only_this_versions_stamp_marks_a_cache_finished() -> std::io::Result<()> {
    let cache = folder("stamp");
    std::fs::create_dir_all(&cache)?;
    assert!(!is_complete(&cache), "an unstamped folder is not finished");
    std::fs::write(cache.join(super::STAMP_FILE), "0\n")?;
    assert!(!is_complete(&cache), "another version's stamp is not ours");
    std::fs::write(cache.join(super::STAMP_FILE), VERSION)?;
    assert!(is_complete(&cache));
    remove(&cache)?;
    assert!(!is_complete(&cache));
    Ok(())
}

#[test]
fn a_bake_keeps_its_own_versions_files_and_empties_any_other() -> std::io::Result<()> {
    let cache = folder("version");
    // An unversioned folder, as an older build left it, is emptied.
    std::fs::create_dir_all(&cache)?;
    std::fs::write(cache.join("old.ltx"), [0u8; 8])?;
    assert!(!is_current(&cache));
    begin(&cache, false)?;
    assert!(is_current(&cache));
    assert!(!cache.join("old.ltx").exists());
    // This version's files are kept, so an interrupted bake goes on.
    std::fs::write(cache.join("kept.ltx"), [0u8; 8])?;
    begin(&cache, false)?;
    assert!(cache.join("kept.ltx").exists());
    // Unless the bake is to start again.
    begin(&cache, true)?;
    assert!(!cache.join("kept.ltx").exists());
    remove(&cache)
}

#[test]
fn a_cache_reports_its_size_and_is_removed_whole() -> std::io::Result<()> {
    let cache = folder("size");
    std::fs::create_dir_all(&cache)?;
    std::fs::write(cache.join("a.ltx"), [0u8; 300])?;
    std::fs::write(cache.join("b.ltx"), [0u8; 200])?;
    assert_eq!(bytes_on_disk(&cache), 500);
    remove(&cache)?;
    assert_eq!(bytes_on_disk(&cache), 0);
    // A folder that is not there is removed without complaint.
    remove(&cache)
}

#[test]
fn a_cache_is_removed_on_another_thread() -> std::io::Result<()> {
    let cache = folder("removal");
    std::fs::create_dir_all(&cache)?;
    std::fs::write(cache.join("a.ltx"), [0u8; 16])?;
    let first = Removal::start(cache.clone(), None)?;
    // A second removal waits for the first instead of being skipped.
    let other = folder("removal-next");
    std::fs::create_dir_all(&other)?;
    Removal::start(other.clone(), Some(first))?.wait()?;
    assert!(!cache.exists());
    assert!(!other.exists());
    Ok(())
}

#[test]
fn only_another_versions_caches_are_removed_at_start() -> std::io::Result<()> {
    let root = folder("stale");
    let (old, current) = (root.join("old"), root.join("current"));
    std::fs::create_dir_all(&old)?;
    std::fs::write(old.join("a.ltx"), [0u8; 8])?;
    begin(&current, false)?;
    Removal::stale(root.clone())?.wait()?;
    assert!(!old.exists());
    assert!(is_current(&current));
    remove(&root)
}

#[test]
fn budgets_follow_the_machine_and_never_pass_their_ceilings() {
    const GIB: u64 = 1024 * 1024 * 1024;
    let small = Budgets::for_machine(Some(2 * GIB), Some(8 * GIB));
    let large = Budgets::for_machine(Some(64 * GIB), Some(128 * GIB));
    assert_eq!(small.loader_bytes as u64, GIB);
    assert_eq!(small.scene_pixels as u64, 2 * GIB / 8 * 3 / 16);
    assert_eq!(small.overlay_bytes as u64, 2 * GIB / 32);
    assert!(small.scene_pixels < large.scene_pixels);
    assert_eq!(large.scene_pixels, 512 * 1024 * 1024);
    assert_eq!(large.loader_bytes as u64, 4 * GIB);
    assert_eq!(large.overlay_bytes, 448 * 1024 * 1024);
    // A device that does not say is taken to share half the machine's, and
    // never more than a small card has.
    assert_eq!(
        Budgets::for_machine(None, Some(2 * GIB)),
        Budgets::for_machine(Some(GIB), Some(2 * GIB))
    );
    assert_eq!(
        Budgets::for_machine(None, Some(32 * GIB)),
        Budgets::for_machine(Some(2 * GIB), Some(32 * GIB))
    );
}
