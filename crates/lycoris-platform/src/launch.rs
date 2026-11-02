//! Launch options for an installed iOS app, which gets no command line:
//! `Documents/lycoris-args.txt` (reachable from the Files app), one option per
//! line. `--flag` and `--option value` lines become arguments; `NAME=value`
//! lines set environment variables (the `LYCORIS_*` diagnostics) before the
//! game reads them; blank lines and lines starting with `#` are skipped.
use std::{ffi::OsString, path::PathBuf};

/// The file's arguments, with its variables set. Call it first thing, before
/// the game starts any thread. Empty off iOS or without the file.
pub fn ios_arguments() -> Vec<OsString> {
    if !cfg!(target_os = "ios") {
        return Vec::new();
    }
    let Some(home) = std::env::var_os("HOME").filter(|home| !home.is_empty()) else {
        return Vec::new();
    };
    let path = PathBuf::from(home)
        .join("Documents")
        .join("lycoris-args.txt");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let (arguments, variables) = parse(&text);
    for (name, value) in variables {
        set_variable(&name, &value);
    }
    arguments
}

/// Arguments and variables, in file order. An option's value is the rest of
/// its line, so a path may contain spaces.
pub fn parse(text: &str) -> (Vec<OsString>, Vec<(String, String)>) {
    let mut arguments = Vec::new();
    let mut variables = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('-') {
            match line.split_once(char::is_whitespace) {
                Some((option, value)) => {
                    arguments.push(option.into());
                    arguments.push(value.trim().into());
                }
                None => arguments.push(line.into()),
            }
        } else if let Some((name, value)) = line.split_once('=')
            && !name.trim().is_empty()
        {
            variables.push((name.trim().to_owned(), value.trim().to_owned()));
        }
    }
    (arguments, variables)
}

#[allow(unsafe_code)]
fn set_variable(name: &str, value: &str) {
    // SAFETY: called by `ios_arguments` while the process is single-threaded,
    // before the game reads or spawns anything.
    unsafe { std::env::set_var(name, value) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_keep_spaces_in_values_and_variables_are_separate() {
        let (arguments, variables) = parse(
            "# options\n--debug-menu\n  --game-path /var/mobile/Documents/Games/game one.iso\n\
             LYCORIS_SCENE_TIMING=1\n\nnot an option\n",
        );
        let arguments: Vec<_> = arguments
            .iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            arguments,
            [
                "--debug-menu",
                "--game-path",
                "/var/mobile/Documents/Games/game one.iso"
            ]
        );
        assert_eq!(
            variables,
            [("LYCORIS_SCENE_TIMING".to_owned(), "1".to_owned())]
        );
    }
}
