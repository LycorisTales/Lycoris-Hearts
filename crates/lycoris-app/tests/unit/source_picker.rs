use super::*;

#[test]
fn macos_dialogs_open_in_an_existing_folder_with_a_save_name() -> io::Result<()> {
    let folder = std::env::temp_dir().join(format!("lycoris-picker-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    let home = Some(std::env::temp_dir());
    let state = folder.join("state-12.lycostate");
    let starts = [
        macos_start(&folder, home.clone()),
        macos_start(&state, home.clone()),
        macos_start(&folder.join("missing").join("a.iso"), home.clone()),
        macos_start(Path::new(""), home.clone()),
    ];
    std::fs::remove_dir_all(&folder)?;
    assert_eq!(starts[0], (folder.clone(), "save.lycostate".to_owned()));
    assert_eq!(starts[1], (folder, "state-12.lycostate".to_owned()));
    assert_eq!(starts[2].0, std::env::temp_dir());
    assert_eq!(
        starts[3],
        (std::env::temp_dir(), "save.lycostate".to_owned())
    );
    Ok(())
}
