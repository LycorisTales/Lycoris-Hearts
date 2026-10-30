//! Persistent, sparse host diagnostics. Never called for ordinary frame data.
use std::{
    collections::VecDeque,
    fs::File,
    io::Write,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

static LOG: OnceLock<Option<Mutex<File>>> = OnceLock::new();
static NOTICES: OnceLock<Mutex<Notices>> = OnceLock::new();
const NOTICE_LIFETIME: Duration = Duration::from_secs(8);
const NOTICE_LIMIT: usize = 3;

#[derive(Default)]
struct Notices(VecDeque<(String, Instant)>);

impl Notices {
    fn expire(&mut self, now: Instant) {
        self.0
            .retain(|(_, at)| now.saturating_duration_since(*at) < NOTICE_LIFETIME);
    }

    fn record(&mut self, message: &str, now: Instant) {
        // Parsing is presentation-only. Recovery decisions belong to the
        // subsystem that already logged its explicit continuation.
        let Some((fields, tail)) = message
            .strip_prefix("accuracy limitation ")
            .and_then(|message| message.split_once(" reason="))
        else {
            return;
        };
        let Some((reason, _)) = tail.split_once(" continuation=") else {
            return;
        };
        let Some(code) = fields
            .split_whitespace()
            .find_map(|field| field.strip_prefix("code="))
        else {
            return;
        };
        let text = format!("[{code}] {}", reason.chars().take(240).collect::<String>());
        self.expire(now);
        if self.0.iter().any(|(old, _)| old == &text) {
            return; // Repetition must not keep a toast pinned on screen.
        }
        self.0.push_back((text, now));
        while self.0.len() > NOTICE_LIMIT {
            self.0.pop_front();
        }
    }
}

/// Shared by simulation, presentation and audio recoveries, with or without
/// an active playtest recorder. No window focus or simulation pause is taken.
/// The game draws these only in a `--playtest` launch; ordinary play keeps
/// them in the accuracy log alone, as the console shows nothing.
pub(crate) fn show_notices(ctx: &egui::Context, top: f32) {
    let Some(notices) = NOTICES.get() else {
        return;
    };
    let messages = match notices.lock() {
        Ok(mut notices) => {
            notices.expire(Instant::now());
            notices
                .0
                .iter()
                .map(|(text, _)| text.clone())
                .collect::<Vec<_>>()
        }
        Err(_) => return,
    };
    if messages.is_empty() {
        return;
    }
    egui::Area::new(egui::Id::new("runtime-diagnostic-notices"))
        .anchor(egui::Align2::LEFT_TOP, egui::vec2(12.0, top))
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_max_width(460.0);
                for message in messages {
                    ui.label(egui::RichText::new(message).color(egui::Color32::LIGHT_YELLOW));
                }
                ui.small("Runtime issue recorded · details in diagnostics");
            });
        });
    ctx.request_repaint_after(Duration::from_millis(250));
}

pub(crate) fn record(message: &str) {
    if let Ok(mut notices) = NOTICES
        .get_or_init(|| Mutex::new(Notices::default()))
        .lock()
    {
        notices.record(message, Instant::now());
    }
    if crate::playtest_log::record(message) {
        return;
    }
    eprintln!("simulation: {message}");
    let log = LOG.get_or_init(|| {
        let path = choose_log_path(
            std::env::var_os("LYCORIS_ACCURACY_LOG").map(PathBuf::from),
            || {
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()?
                    .as_secs();
                Some(
                    crate::config::config_dir()?
                        .join("diagnostics")
                        .join(format!("accuracy-{stamp}-{}.log", std::process::id())),
                )
            },
        )?;
        let result = (|| {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            File::options().create_new(true).write(true).open(&path)
        })();
        match result {
            Ok(file) => {
                eprintln!("accuracy diagnostics persisted at {}", path.display());
                Some(Mutex::new(file))
            }
            Err(error) => {
                eprintln!(
                    "accuracy diagnostic file unavailable at {}: {error}; stderr remains active",
                    path.display()
                );
                None
            }
        }
    });
    if let Some(log) = log
        && let Ok(mut file) = log.lock()
    {
        if let Err(error) = writeln!(file, "{message}").and_then(|()| file.flush()) {
            eprintln!("accuracy diagnostic write failed: {error}");
        }
    }
}

fn choose_log_path(
    explicit: Option<PathBuf>,
    default_path: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    if explicit.is_some() {
        return explicit;
    }
    #[cfg(test)]
    {
        let _ = default_path;
        None
    }
    #[cfg(not(test))]
    {
        default_path()
    }
}

#[cfg(test)]
#[path = "../tests/unit/accuracy_log/tests.rs"]
mod tests;
