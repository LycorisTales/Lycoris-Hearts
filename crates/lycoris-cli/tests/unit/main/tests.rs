use super::*;

fn parse_on_cli_stack<I, T>(args: I) -> Result<Args, clap::Error>
where
    I: IntoIterator<Item = T> + Send + 'static,
    T: Into<std::ffi::OsString> + Clone,
{
    std::thread::Builder::new()
        .stack_size(CLI_STACK_BYTES)
        .spawn(move || Args::try_parse_from(args))
        .and_then(|handle| {
            handle
                .join()
                .map_err(|_| std::io::Error::other("clap parse thread panicked"))
        })
        .unwrap_or_else(|error| panic!("cli parse thread unavailable: {error}"))
}

#[test]
fn audio_service_wav_is_an_explicit_offline_mode() -> Result<(), clap::Error> {
    let base = [
        "lycoris",
        "audio-service-run",
        "--game-path",
        "source",
        "--trace",
        "session.json",
        "--report",
        "report.json",
        "--wav",
        "listen.wav",
    ];
    let args = parse_on_cli_stack(base)?;
    assert!(matches!(
        args.command,
        Command::AudioServiceRun { wav: Some(_), .. }
    ));
    for conflict in [
        ["--rate", "44100"],
        ["--seek-at", "300"],
        ["--seek-to", "100"],
    ] {
        assert!(parse_on_cli_stack(base.into_iter().chain(conflict)).is_err());
    }
    Ok(())
}

#[test]
fn sac_decode_accepts_negative_gain_and_three_tables() {
    let args = parse_on_cli_stack([
        "lycoris",
        "sac-decode",
        "input.sac",
        "output.wav",
        "--tables",
        "p1",
        "idct",
        "p3",
        "--gain",
        "-32768",
    ])
    .unwrap_or_else(|error| panic!("parser should accept complete SAC decode arguments: {error}"));
    assert!(matches!(
        args.command,
        Command::SacDecode { gain: -32768, .. }
    ));
}

#[test]
fn capture_commands_require_their_explicit_paths() {
    let args = parse_on_cli_stack([
        "lycoris",
        "capture-compare",
        "--expected",
        "a.png",
        "--actual",
        "b.png",
        "--report",
        "r.json",
        "--heatmap",
        "h.png",
    ])
    .unwrap_or_else(|error| panic!("parser should accept a complete comparison: {error}"));
    assert!(matches!(
        args.command,
        Command::CaptureCompare {
            heatmap: Some(_),
            ..
        }
    ));
    // No implicit output path: a missing --report is an error, not a default
    // that two concurrent runs would share.
    assert!(
        parse_on_cli_stack([
            "lycoris",
            "capture-compare",
            "--expected",
            "a.png",
            "--actual",
            "b.png",
        ])
        .is_err()
    );
    assert!(parse_on_cli_stack(["lycoris", "capture-gate"]).is_err());
    assert!(parse_on_cli_stack(["lycoris", "capture-gate", "--report", "r.json"]).is_ok());
}

#[test]
fn sac_decode_rejects_missing_or_incomplete_tables() {
    assert!(parse_on_cli_stack(["lycoris", "sac-decode", "i", "o"]).is_err());
    assert!(matches!(
        parse_on_cli_stack(["lycoris", "sac-decode", "i", "o", "--game-path", "game.iso"])
            .map(|args| args.command),
        Ok(Command::SacDecode { ref tables, game_path: Some(_), .. }) if tables.is_empty()
    ));
    // A game path does not make a partial explicit override valid.
    assert!(
        parse_on_cli_stack([
            "lycoris",
            "sac-decode",
            "i",
            "o",
            "--game-path",
            "game.iso",
            "--tables",
            "p1",
            "idct"
        ])
        .is_err()
    );
}
