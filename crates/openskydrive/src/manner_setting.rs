//! The voice and the language of the replies as the person chose them, each kept between launches
//! in a small file under `~/Library/Application Support/OpenSkyDrive`.

use crate::settings;
use osd_engine::local::{Language, STANDARD_VOICE, VOICES};
use osd_engine::manner::Manner;

const VOICE_FILE: &str = "voice";
const LANGUAGE_FILE: &str = "language";
/// The language the person spoke last, so that the first words of the next session are answered in
/// it even when they are the same in every language.
const SPOKEN_FILE: &str = "spoken-language";
/// Stands for answering in the language the person speaks.
const AS_SPOKEN: &str = "auto";

/// The manner the person left. A `voice` asked for at the start goes before the one they chose.
pub fn load(voice: Option<&str>) -> Manner {
    let chosen = settings::read(VOICE_FILE);
    Manner {
        chosen: settings::read(LANGUAGE_FILE).and_then(|text| Language::with_code(text.trim())),
        spoken: settings::read(SPOKEN_FILE)
            .and_then(|text| Language::with_code(text.trim()))
            .unwrap_or_default(),
        voice: voice.or(chosen.as_deref()).and_then(known_voice).unwrap_or(STANDARD_VOICE).to_owned(),
    }
}

/// The voice with this name, if there is one.
pub fn known_voice(name: &str) -> Option<&'static str> {
    VOICES.into_iter().find(|voice| voice.eq_ignore_ascii_case(name.trim()))
}

/// Saves the voice `current` gives for the next launch.
///
/// # Errors
/// Returns an error when the home folder is unknown or the file cannot be written.
pub fn save_voice(current: impl FnOnce() -> String) -> std::io::Result<()> {
    settings::write_current(VOICE_FILE, || format!("{}\n", current()))
}

/// Saves the language to answer in that `current` gives for the next launch.
///
/// # Errors
/// Returns an error when the home folder is unknown or the file cannot be written.
pub fn save_language(current: impl FnOnce() -> Option<Language>) -> std::io::Result<()> {
    settings::write_current(LANGUAGE_FILE, || format!("{}\n", current().map_or(AS_SPOKEN, Language::code)))
}

/// Saves the language the person speaks for the next launch.
///
/// # Errors
/// Returns an error when the home folder is unknown or the file cannot be written.
pub fn save_spoken(spoken: Language) -> std::io::Result<()> {
    settings::write_current(SPOKEN_FILE, || format!("{}\n", spoken.code()))
}

#[cfg(test)]
mod tests {
    use super::known_voice;

    #[test]
    fn a_voice_is_known_by_its_name_only() {
        assert_eq!(known_voice(" f3\n"), Some("F3"));
        assert_eq!(known_voice("M5"), Some("M5"));
        for name in ["", "F6", "marin", "F1 M1"] {
            assert_eq!(known_voice(name), None, "{name:?}");
        }
    }
}
