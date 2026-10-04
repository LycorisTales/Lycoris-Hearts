//! Headless provider preparation and seek, bounded before known Strict gaps.
//! These fixtures do not establish complete playback of their source events.
use std::{io, process::Command};

#[test]
fn headless_preparation_and_seek_preserve_known_strict_boundaries() -> io::Result<()> {
    let Some(game) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped CLI original-source preparation regression: LYCORIS_GAME_PATH unset");
        return Ok(());
    };
    for (event, boundary) in [
        ("500/13", Some((7, "SC17"))),
        ("757/2", Some((2, "SC04"))),
        // Source 0x4C and the original room/bank loading owners now complete
        // this entire bounded prefix under Strict, including seek/replay.
        ("501/1", None),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_lycoris"))
            .args(["session-run", "--game-path"])
            .arg(&game)
            .args(["--event", event, "--ticks", "30", "--seek", "15"])
            .output()?;
        let Some((stop_tick, finding)) = boundary else {
            assert!(
                output.status.success(),
                "{event}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let report: serde_json::Value =
                serde_json::from_slice(&output.stdout).map_err(io::Error::other)?;
            assert_eq!(report["ticks_run"], 30);
            assert_eq!(report["seek"]["target"], 15);
            assert_eq!(report["seek"]["matches"], true);
            continue;
        };
        assert!(
            !output.status.success(),
            "{event}: update this boundary when its owner is implemented"
        );
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains(&format!("accuracy stop [{finding}] tick {stop_tick} ")),
            "{event}: {error}"
        );
        let ticks = stop_tick - 1;
        let output = Command::new(env!("CARGO_BIN_EXE_lycoris"))
            .args(["session-run", "--game-path"])
            .arg(&game)
            .args([
                "--event",
                event,
                "--ticks",
                &ticks.to_string(),
                "--seek",
                &(ticks / 2).max(1).to_string(),
            ])
            .output()?;
        assert!(
            output.status.success(),
            "{event}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: serde_json::Value =
            serde_json::from_slice(&output.stdout).map_err(io::Error::other)?;
        assert_eq!(
            report["ticks_run"], ticks,
            "{event} must run the complete supported prefix"
        );
        assert_eq!(
            report["seek"]["matches"], true,
            "{event} seek: {}",
            report["seek"]
        );
    }
    Ok(())
}
