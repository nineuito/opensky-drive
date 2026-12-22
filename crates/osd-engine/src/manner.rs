//! How the assistant speaks: the language it answers in and its voice.

use osd_speech::language::Language;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// How the assistant speaks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manner {
    /// The language to answer in, whatever the person speaks. `None` for the one they speak.
    pub chosen: Option<Language>,
    /// The language the person speaks.
    pub spoken: Language,
    /// The voice: one of [`STYLES`](osd_speech::voice::STYLES).
    pub voice: String,
}

impl Manner {
    /// The language to answer in.
    pub fn language(&self) -> Language {
        self.chosen.unwrap_or(self.spoken)
    }

    /// Whether the voice is a woman's.
    fn is_woman(&self) -> bool {
        self.voice.starts_with('F')
    }

    /// What the model has to be told of it: everything, or what is new since it was told of
    /// `before`.
    pub fn note(&self, before: Option<&Self>) -> Option<String> {
        let (language, name) = (self.language(), self.language().name());
        let has_same_language = |before: &Self| (before.language(), before.chosen) == (language, self.chosen);
        let about_language = (!before.is_some_and(has_same_language)).then(|| match self.chosen {
            Some(_) => format!("Answer in {name}, whatever language they speak."),
            None => format!("They speak {name}: answer in {name}."),
        });
        let has_same_voice = before.is_some_and(|before| before.is_woman() == self.is_woman());
        let about_voice = (!has_same_voice).then(|| {
            let whose = if self.is_woman() { "a woman's" } else { "a man's" };
            let example = match (self.is_woman(), language) {
                (true, Language::Ukrainian) => ", as in \"Відкрила\"",
                (true, Language::Russian) => ", as in \"Открыла\"",
                (false, Language::Ukrainian) => ", as in \"Відкрив\"",
                (false, Language::Russian) => ", as in \"Открыл\"",
                (_, Language::English) => "",
            };
            format!("Your voice is {whose}: speak of yourself that way{example}.")
        });
        let parts: Vec<String> = about_language.into_iter().chain(about_voice).collect();
        (!parts.is_empty()).then(|| parts.join(" "))
    }
}

/// The manner, shared between the settings and the session, so that a change applies to the next
/// reply.
#[derive(Debug, Clone)]
pub struct SharedManner(Arc<Mutex<Manner>>);

impl SharedManner {
    /// A shared manner that starts as `manner`.
    pub fn new(manner: Manner) -> Self {
        Self(Arc::new(Mutex::new(manner)))
    }

    /// The manner now.
    pub fn get(&self) -> Manner {
        self.lock().clone()
    }

    /// Has it answer in `chosen`, or in the language the person speaks.
    pub fn choose_language(&self, chosen: Option<Language>) {
        self.lock().chosen = chosen;
    }

    /// Has it speak in `voice`.
    pub fn choose_voice(&self, voice: &str) {
        voice.clone_into(&mut self.lock().voice);
    }

    /// Notes which language the person speaks.
    pub fn hear(&self, spoken: Language) {
        self.lock().spoken = spoken;
    }

    /// The value is whole even if a thread stopped while it held the lock.
    fn lock(&self) -> MutexGuard<'_, Manner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Default for SharedManner {
    fn default() -> Self {
        Self::new(Manner {
            chosen: None,
            spoken: Language::default(),
            voice: osd_speech::voice::STANDARD_STYLE.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Language, Manner, SharedManner};

    fn manner(chosen: Option<Language>, spoken: Language, voice: &str) -> Manner {
        Manner { chosen, spoken, voice: voice.to_owned() }
    }

    #[test]
    fn the_model_is_told_everything_first_and_then_only_what_is_new() {
        let first = manner(None, Language::Russian, "F1");
        assert_eq!(
            first.note(None).as_deref(),
            Some(
                "They speak Russian: answer in Russian. Your voice is a woman's: speak of yourself that way, as in \"Открыла\"."
            )
        );
        assert_eq!(first.note(Some(&first)), None);
        let in_english = manner(None, Language::English, "F1");
        assert_eq!(in_english.note(Some(&first)).as_deref(), Some("They speak English: answer in English."));
        let man = manner(None, Language::English, "M2");
        assert_eq!(
            man.note(Some(&in_english)).as_deref(),
            Some("Your voice is a man's: speak of yourself that way.")
        );
        assert_eq!(manner(None, Language::English, "M5").note(Some(&man)), None, "still a man's");
    }

    #[test]
    fn a_chosen_language_stays_whatever_the_person_speaks() {
        let shared = SharedManner::default();
        shared.choose_language(Some(Language::Ukrainian));
        shared.hear(Language::Russian);
        let manner = shared.get();
        assert_eq!(manner.language(), Language::Ukrainian);
        assert!(manner.note(None).is_some_and(|note| note.starts_with("Answer in Ukrainian, whatever")));
        shared.hear(Language::English);
        assert_eq!(shared.get().note(Some(&manner)), None);
        shared.choose_language(None);
        assert_eq!(
            shared.get().note(Some(&manner)).as_deref(),
            Some("They speak English: answer in English.")
        );
    }
}
