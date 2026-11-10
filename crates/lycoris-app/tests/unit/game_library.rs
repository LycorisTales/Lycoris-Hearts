use super::*;

#[test]
fn the_library_adopts_loose_isos_and_numbers_name_clashes() -> io::Result<()> {
    let documents = std::env::temp_dir().join(format!("lycoris-library-{}", std::process::id()));
    let games = documents.join("Games");
    fs::create_dir_all(documents.join("Inbox"))?;
    fs::create_dir_all(games.join("Extracted Game"))?;
    fs::write(games.join("Extracted Game").join("SLUS_212.62"), [0u8; 3])?;
    fs::write(games.join("game.iso"), [0u8; 5])?;
    fs::write(documents.join("game.ISO"), [0u8; 7])?;
    fs::write(documents.join("Inbox").join("remix.iso"), [0u8; 9])?;
    fs::write(documents.join("notes.txt"), "kept")?;

    let moved = adopt_loose(&documents, &games);
    let library = scan(&games);
    let notes_kept = documents.join("notes.txt").exists();
    fs::remove_dir_all(&documents)?;

    assert_eq!(moved.len(), 2);
    assert!(notes_kept);
    let names: Vec<_> = library
        .iter()
        .map(|entry| (entry.name.as_str(), entry.bytes))
        .collect();
    assert_eq!(
        names,
        [
            ("Extracted Game", 3),
            ("game", 5),
            ("game 2", 7),
            ("remix", 9)
        ]
    );
    Ok(())
}

/// The desktop startup list shows recent games that are still there, an ISO
/// by name and size and a folder as a folder; a moved or deleted one has no
/// row.
#[test]
fn recent_rows_exist_only_for_games_still_there() -> io::Result<()> {
    let root = std::env::temp_dir().join(format!("lycoris-recent-{}", std::process::id()));
    fs::create_dir_all(root.join("Extracted"))?;
    fs::write(root.join("Radiata Stories.iso"), [0u8; 11])?;
    let iso = entry_for(&root.join("Radiata Stories.iso"));
    let folder = entry_for(&root.join("Extracted"));
    let gone = entry_for(&root.join("moved.iso"));
    let folder_label = folder.as_ref().map(LibraryEntry::size_label);
    fs::remove_dir_all(&root)?;
    let Some(iso) = iso else {
        unreachable!("the ISO is there")
    };
    assert_eq!((iso.name.as_str(), iso.bytes), ("Radiata Stories", 11));
    assert_eq!(folder_label.as_deref(), Some("Folder"));
    assert!(gone.is_none());
    Ok(())
}
