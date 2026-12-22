//! The `doctor` subcommand: reports the permissions, who answers and what is missing for it.

use crate::accounts::Accounts;
use crate::brains;
use objc2_foundation::{NSBundle, ns_string};
use osd_input::macos::{can_post_events, is_accessibility_trusted, request_input_permission};
use std::io::Write;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

// Linked so the `AVCaptureDevice` class exists at run time.
#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {}

/// Whether this app may use the microphone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicrophoneAccess {
    /// macOS has not asked yet; it will on first use.
    NotAsked,
    /// The person or a policy refused.
    Denied,
    /// Allowed.
    Granted,
}

/// Reads the Microphone permission without triggering a prompt.
pub fn microphone_access() -> MicrophoneAccess {
    let audio = objc2_foundation::ns_string!("soun");
    // SAFETY: a class method taking the audio media type constant and returning the
    // AVAuthorizationStatus integer; it only reads system state.
    let status: isize =
        unsafe { objc2::msg_send![objc2::class!(AVCaptureDevice), authorizationStatusForMediaType: audio] };
    match status {
        0 => MicrophoneAccess::NotAsked,
        3 => MicrophoneAccess::Granted,
        _ => MicrophoneAccess::Denied,
    }
}

/// What System Settings calls the list of apps that may control this Mac. The name changes between
/// versions of macOS (27.2 says "Device Control and Data Access"), so its own words are looked up.
pub fn accessibility_list_name() -> String {
    let name = ns_string!("Accessibility");
    let settings = NSBundle::bundleWithPath(ns_string!(
        "/System/Library/ExtensionKit/Extensions/SecurityPrivacyExtension.appex"
    ));
    let name_there = settings.map(|settings| {
        settings.localizedStringForKey_value_table(ns_string!("ACCESSIBILITY"), Some(name), None)
    });
    name_there.map_or_else(|| name.to_string(), |name| name.to_string())
}

/// Prints which permissions are granted, and whether the chosen model can answer with what
/// `accounts` have for it. With `should_request`, first asks macOS to show its prompts for the
/// missing ones, which also adds this app to the lists in System Settings.
///
/// # Errors
/// Returns an error if standard output cannot be written.
pub fn report(should_request: bool, accounts: &Accounts) -> anyhow::Result<()> {
    if should_request {
        request_missing();
    }
    // SAFETY: takes no arguments, has no preconditions and only reads system state.
    let can_capture = unsafe { CGPreflightScreenCaptureAccess() };
    let control_list = accessibility_list_name();
    let checks = [
        ("Accessibility (read and control other apps)", is_accessibility_trusted(), control_list.as_str()),
        ("Posting mouse and keyboard events", can_post_events(), control_list.as_str()),
        ("Screen recording (seeing the screen)", can_capture, "Screen & System Audio Recording"),
    ];
    let mut out = std::io::stdout().lock();
    for (label, is_granted, pane) in checks {
        writeln!(out, "{label}: {}", if is_granted { "granted" } else { "missing" })?;
        if !is_granted {
            writeln!(out, "  Turn on OpenSkyDrive in System Settings > Privacy & Security > {pane}.")?;
        }
    }
    let microphone = match microphone_access() {
        MicrophoneAccess::Granted => "granted",
        MicrophoneAccess::NotAsked => "not asked yet; macOS will ask when a voice session first starts",
        MicrophoneAccess::Denied => {
            "denied\n  Turn on OpenSkyDrive in System Settings > Privacy & Security > Microphone."
        }
    };
    writeln!(out, "Microphone (hearing you): {microphone}")?;
    let speech = match osd_audio::speech::access() {
        osd_audio::SpeechAccess::Granted => "granted",
        osd_audio::SpeechAccess::NotAsked => "not asked yet; only the wake word needs it",
        osd_audio::SpeechAccess::Denied => {
            "denied\n  Turn on OpenSkyDrive in System Settings > Privacy & Security > Speech Recognition."
        }
    };
    writeln!(out, "Speech Recognition (the wake word, on this Mac only): {speech}")?;
    match osd_audio::speech::on_device_language(osd_audio::speech::STANDARD_LANGUAGE) {
        Some(language) => writeln!(out, "Recognising speech without the network: available ({language})")?,
        None => writeln!(
            out,
            "Recognising speech without the network: not available\n  Turn on Dictation in System Settings > Keyboard so macOS downloads what it needs."
        )?,
    }
    match osd_engine::local::missing_speech_bytes(&crate::live::speech_models_folder()?) {
        0 => writeln!(out, "Models that hear and speak on this Mac: ready")?,
        bytes => writeln!(
            out,
            "Models that hear and speak on this Mac: {} MB to fetch, which a session does as it starts",
            bytes.div_ceil(1_000_000)
        )?,
    }
    let model = brains::load().unwrap_or_else(|| brains::CLAUDE.to_owned());
    match accounts.access(&model) {
        Ok(_) => writeln!(out, "Who answers: {model}, for which everything is there")?,
        Err(missing) => writeln!(out, "Who answers: {model}, which cannot yet\n  {missing}")?,
    }
    let account = accounts.chatgpt();
    match account.email().filter(|_| account.is_signed_in()) {
        Some(person) => writeln!(out, "ChatGPT plan: signed in as {person}")?,
        None if account.is_signed_in() => writeln!(out, "ChatGPT plan: signed in")?,
        None => writeln!(out, "ChatGPT plan: not signed in")?,
    }
    if checks.iter().any(|(_, is_granted, _)| !is_granted) {
        writeln!(
            out,
            "Permissions belong to the app that launched this command; quit and reopen it after changing them."
        )?;
    }
    Ok(())
}

/// Whether this app may take pictures of the screen.
pub fn can_capture_screen() -> bool {
    // SAFETY: takes no arguments, has no preconditions and only reads system state.
    unsafe { CGPreflightScreenCaptureAccess() }
}

/// Asks macOS to show its prompts for the missing permissions, which also adds this app to
/// the lists in System Settings.
pub fn request_missing() {
    if !can_post_events() {
        request_input_permission();
    }
    request_screen_recording();
}

/// Asks macOS to show its prompt for Screen Recording if that is missing, which also adds this
/// app to its list in System Settings.
pub fn request_screen_recording() {
    // SAFETY: both take no arguments and have no preconditions; the second may show a dialog.
    unsafe {
        if !CGPreflightScreenCaptureAccess() {
            CGRequestScreenCaptureAccess();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_has_a_name_and_not_just_the_key_of_one() {
        let name = accessibility_list_name();
        assert!(!name.is_empty() && name != "ACCESSIBILITY", "{name}");
    }
}
