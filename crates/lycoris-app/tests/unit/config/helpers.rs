/// The `key = value` grammar, separated so it can be tested without a file.
#[must_use]
pub fn parse_settings(text: &str) -> AudioSettings {
    parse_app_settings(text).audio
}
