#[test]
#[ignore = "requires LYCORIS_GAME_PATH"]
fn original_logo_decodes_from_disc() -> Result<(), String> {
    let path = std::env::var_os("LYCORIS_GAME_PATH").ok_or("LYCORIS_GAME_PATH missing")?;
    let image = super::load_logo(std::path::Path::new(&path))?;
    assert!(image.size[0] >= 398 && image.size[1] >= 62);
    assert!(image.pixels.iter().any(|pixel| pixel.a() != 0));
    Ok(())
}
