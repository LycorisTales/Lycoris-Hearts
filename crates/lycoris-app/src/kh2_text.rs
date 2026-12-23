//! Mod feature `kh2-combo`: the Abilities screen's text, which the mod brings
//! in its `builtin/ui/settings-text` file under `[kh2]`.
//!
//! Keys (without the `kh2.` prefix):
//! - `title`, `status`: the camp choice's Abilities and Status.
//! - `customize`: the Customize screen's heading; `customize_empty`: an
//!   empty shortcut slot; `customize_help`: the screen's help line.
//! - `ap`: the AP label; `action`, `growth`, `support`: the pages' names.
//! - `<ability>_name_<level>` / `<ability>_desc_<level>` for growth abilities
//!   (levels 1 to 4), `<ability>_name` / `<ability>_desc` for the others, with
//!   `<ability>` the key of [`lycoris_engine::combat::kh2_abilities::Ability`].
//! - `limit_name`, `limit_repeat_name`, `limit_finish_name`: the limit
//!   command and the repeat and finish its prompt offers.
//!
//! Text uses `\n` for line breaks and `{jump}`, `{square}` and `{stick}` for
//! the button icons.
use std::collections::HashMap;
use std::sync::RwLock;

static TEXT: RwLock<Option<HashMap<String, String>>> = RwLock::new(None);

/// The section the mod's lines use.
pub const SECTION: &str = "kh2.";

/// Replaces the text with the active mods' `kh2.` lines (prefix removed).
pub fn set(lines: HashMap<String, String>) {
    if let Ok(mut text) = TEXT.write() {
        *text = (!lines.is_empty()).then_some(lines);
    }
}

/// One line of the Abilities screen's text.
pub fn get(key: &str) -> Option<String> {
    TEXT.read().ok()?.as_ref()?.get(key).cloned()
}
