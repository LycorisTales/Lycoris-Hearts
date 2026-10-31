use super::Args;
use clap::Parser;

#[test]
fn movie_cli_needs_no_decoder_and_has_no_decoder_option() -> Result<(), clap::Error> {
    let args = Args::try_parse_from(["lycoris-viewer", "--game-path", "source", "--movie", "7"])?;
    assert_eq!(args.movie, Some(7));
    assert!(
        Args::try_parse_from([
            "lycoris-viewer",
            "--game-path",
            "source",
            "--movie",
            "7",
            "--movie-decoder",
            "decoder.exe",
        ])
        .is_err()
    );
    Ok(())
}
