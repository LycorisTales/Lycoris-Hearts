// A GUI program: a normal launch opens no console window. A launch from a
// command line still prints there (see `lycoris_platform::console`).
#![windows_subsystem = "windows"]

fn main() -> std::process::ExitCode {
    lycoris_app::run_game()
}
