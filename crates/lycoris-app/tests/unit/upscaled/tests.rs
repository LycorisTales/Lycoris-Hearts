use super::{BAKE_BYTES, Room, bytes_on_disk, is_complete, remove, room, room_to_rebuild};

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
    std::fs::create_dir_all(&cache)?;
    std::fs::write(cache.join("a.ltx"), [0u8; 4096])?;
    let (resumed, rebuilt) = (room(&cache), room_to_rebuild(&cache));
    remove(&cache)?;
    assert_eq!(resumed.needed, BAKE_BYTES - 4096);
    assert_eq!(rebuilt.needed, BAKE_BYTES);
    // Where the host reports free space, a rebuild counts the old cache's.
    if let (Some(now), Some(after)) = (resumed.free, rebuilt.free) {
        assert!(after >= now);
    }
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
    std::fs::write(cache.join(super::STAMP_FILE), super::STAMP)?;
    assert!(is_complete(&cache));
    remove(&cache)?;
    assert!(!is_complete(&cache));
    Ok(())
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
