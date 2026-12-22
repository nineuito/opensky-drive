//! Tells which language to read a text in.

/// A language the voice speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    /// Ukrainian.
    #[default]
    Ukrainian,
    /// Russian.
    Russian,
    /// English.
    English,
}

impl Language {
    /// Its two-letter code.
    pub fn code(self) -> &'static str {
        match self {
            Self::Ukrainian => "uk",
            Self::Russian => "ru",
            Self::English => "en",
        }
    }

    /// The language `text` is written in. English names in a Ukrainian or Russian sentence do
    /// not make it English. When its letters fit both of those, it is taken to go on in
    /// `previous`.
    pub fn of(text: &str, previous: Self) -> Self {
        let text = text.to_lowercase();
        let count = |letters: &str| text.chars().filter(|letter| letters.contains(*letter)).count();
        let cyrillic = text.chars().filter(|letter| ('а'..='ґ').contains(letter)).count();
        let latin = text.chars().filter(char::is_ascii_alphabetic).count();
        if cyrillic == 0 && latin > 0 {
            return Self::English;
        }
        match count("іїєґ").cmp(&count("ыэёъ")) {
            std::cmp::Ordering::Greater => Self::Ukrainian,
            std::cmp::Ordering::Less => Self::Russian,
            std::cmp::Ordering::Equal if previous == Self::Russian => Self::Russian,
            std::cmp::Ordering::Equal => Self::Ukrainian,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Language::{self, English, Russian, Ukrainian};

    #[test]
    fn letters_tell_the_language() {
        for (text, language) in [
            ("Відкрив таблицю.", Ukrainian),
            ("Открыл таблицу, вы её искали.", Russian),
            ("Opened the table.", English),
            ("Відкрив GitHub Desktop і Visual Studio Code.", Ukrainian),
        ] {
            assert_eq!(Language::of(text, English), language, "{text}");
        }
    }

    #[test]
    fn a_text_that_fits_both_goes_on_in_the_language_before_it() {
        assert_eq!(Language::of("Готово.", Russian), Russian);
        assert_eq!(Language::of("Готово.", Ukrainian), Ukrainian);
        assert_eq!(Language::of("Готово.", English), Ukrainian);
        assert_eq!(Language::of("42", Russian), Russian);
    }
}
