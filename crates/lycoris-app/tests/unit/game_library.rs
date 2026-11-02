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
