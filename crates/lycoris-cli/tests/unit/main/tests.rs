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
