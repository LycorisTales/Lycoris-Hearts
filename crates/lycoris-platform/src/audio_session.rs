//! The iOS audio session. Sound plays in the solo-ambient category, so the
//! ring/silent switch and screen lock silence it as in most games, and other
//! apps' audio stops while the game plays (decision D15).

/// Set the category and activate the session, before any sound opens.
pub fn activate() -> Result<(), String> {
    #[cfg(target_os = "ios")]
    {
        use objc2_avf_audio::{AVAudioSession, AVAudioSessionCategorySoloAmbient};
        // SAFETY: the shared session and a framework category constant.
        unsafe {
            let session = AVAudioSession::sharedInstance();
            let category = AVAudioSessionCategorySoloAmbient
                .ok_or("the system has no solo-ambient category")?;
            session
                .setCategory_error(category)
                .map_err(|error| error.localizedDescription().to_string())?;
            session
                .setActive_error(true)
                .map_err(|error| error.localizedDescription().to_string())?;
        }
    }
    Ok(())
}
