//! Tells which language to read a text in, and which one a person speaks.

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
    /// Every language there is.
    pub const ALL: [Self; 3] = [Self::Ukrainian, Self::Russian, Self::English];

    /// Its two-letter code.
    pub fn code(self) -> &'static str {
        match self {
            Self::Ukrainian => "uk",
            Self::Russian => "ru",
            Self::English => "en",
        }
    }

    /// The language with this two-letter code.
    pub fn with_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|language| language.code() == code)
    }

    /// Its name in English.
    pub fn name(self) -> &'static str {
        match self {
            Self::Ukrainian => "Ukrainian",
            Self::Russian => "Russian",
            Self::English => "English",
        }
    }

    /// The language `text` is written in. English names in a Ukrainian or Russian sentence do
    /// not make it English. When its words fit both of those, it is taken to go on in
    /// `previous`.
    pub fn of(text: &str, previous: Self) -> Self {
        let text = text.to_lowercase();
        if !has_cyrillic(&text) && text.contains(|letter: char| letter.is_ascii_alphabetic()) {
            return Self::English;
        }
        let signs = Signs::in_text(&text);
        match signs.ukrainian.cmp(&signs.russian) {
            std::cmp::Ordering::Greater => Self::Ukrainian,
            std::cmp::Ordering::Less => Self::Russian,
            std::cmp::Ordering::Equal if previous == Self::Russian => Self::Russian,
            std::cmp::Ordering::Equal => Self::Ukrainian,
        }
    }
}

/// How much of what spoke for a language counts when a new phrase comes.
const FADE: f32 = 1.0 / 3.0;
/// The most that can speak for a language: who goes over to another one is followed soon.
const MOST_EVIDENCE: f32 = 3.0;
/// How much more has to speak for another language than for the one spoken so far.
const LEAD: f32 = 0.9;

/// Which language a person speaks, judging by what they said lately. One phrase can mislead: it
/// may be a word that all the languages share, or be written down in the wrong one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Impression {
    language: Language,
    /// How much speaks for each language, in the order of [`Language::ALL`].
    evidence: [f32; 3],
}

impl Impression {
    /// Begins with `language`, until the person says something that tells.
    pub fn of(language: Language) -> Self {
        Self { language, evidence: [0.0; 3] }
    }

    /// Takes in what the person said. Returns the language they speak.
    pub fn take_in(&mut self, text: &str) -> Language {
        let signs = Signs::in_text(&text.to_lowercase());
        let signs = [signs.ukrainian, signs.russian, signs.english];
        if signs == [0; 3] {
            return self.language;
        }
        for (evidence, signs) in self.evidence.iter_mut().zip(signs) {
            *evidence = (*evidence * FADE + f32::from(signs)).min(MOST_EVIDENCE);
        }
        let so_far = self.evidence[self.language as usize];
        for (language, evidence) in Language::ALL.into_iter().zip(self.evidence) {
            if evidence >= so_far + LEAD && evidence > self.evidence[self.language as usize] {
                self.language = language;
            }
        }
        self.language
    }
}

/// How many words of a text tell its language.
#[derive(Debug, Default)]
struct Signs {
    ukrainian: u8,
    russian: u8,
    english: u8,
}

impl Signs {
    /// Counts them in a text of small letters.
    fn in_text(text: &str) -> Self {
        let mut signs = Self::default();
        let is_english = !has_cyrillic(text);
        for word in text.split(|letter: char| !letter.is_alphanumeric()).filter(|word| !word.is_empty()) {
            let count = match () {
                () if is_english => ENGLISH.contains(&word).then_some(&mut signs.english),
                () if is_ukrainian(word) => Some(&mut signs.ukrainian),
                () if is_russian(word) => Some(&mut signs.russian),
                () => None,
            };
            if let Some(count) = count {
                *count = count.saturating_add(1);
            }
        }
        signs
    }
}

fn has_cyrillic(text: &str) -> bool {
    text.contains(|letter| ('а'..='ґ').contains(&letter))
}

fn is_ukrainian(word: &str) -> bool {
    word.contains(['і', 'ї', 'є', 'ґ']) || UKRAINIAN.contains(&word)
}

fn is_russian(word: &str) -> bool {
    let has_ending = word.chars().count() > 3 && RUSSIAN_ENDINGS.iter().any(|ending| word.ends_with(ending));
    word.contains(['ы', 'э', 'ё', 'ъ']) || has_ending || RUSSIAN.contains(&word)
}

/// Endings no Ukrainian word has.
const RUSSIAN_ENDINGS: [&str; 4] = ["шь", "тся", "ое", "ая"];

/// Common Ukrainian words that Russian does not have and whose letters do not tell.
const UKRAINIAN: [&str; 65] = [
    "що",
    "щоб",
    "як",
    "де",
    "коли",
    "якщо",
    "можна",
    "треба",
    "зараз",
    "тепер",
    "мене",
    "його",
    "або",
    "чи",
    "ось",
    "ще",
    "закрий",
    "зроби",
    "зробити",
    "робити",
    "дякую",
    "ласка",
    "будь",
    "знайди",
    "увімкни",
    "вимкни",
    "чому",
    "навіщо",
    "хто",
    "який",
    "яка",
    "яке",
    "добре",
    "дуже",
    "вчора",
    "цей",
    "ця",
    "це",
    "цю",
    "цього",
    "видали",
    "менше",
    "швидше",
    "буде",
    "дивись",
    "подивись",
    "поверни",
    "розкажи",
    "постав",
    "прибери",
    "вона",
    "вони",
    "хочеш",
    "можеш",
    "вже",
    "знову",
    "спочатку",
    "наступний",
    "перший",
    "другий",
    "краще",
    "також",
    "вгору",
    "пошту",
    "писати",
];

/// Common Russian words that Ukrainian does not have and whose letters do not tell.
const RUSSIAN: [&str; 94] = [
    "и",
    "что",
    "чтобы",
    "как",
    "где",
    "когда",
    "если",
    "только",
    "можно",
    "нужно",
    "надо",
    "сейчас",
    "теперь",
    "меня",
    "мне",
    "его",
    "ее",
    "него",
    "них",
    "нет",
    "или",
    "потом",
    "есть",
    "еще",
    "открой",
    "закрой",
    "сделай",
    "сделать",
    "привет",
    "спасибо",
    "пожалуйста",
    "найди",
    "включи",
    "почему",
    "зачем",
    "кто",
    "какой",
    "какие",
    "сколько",
    "хорошо",
    "понял",
    "поняла",
    "понятно",
    "ничего",
    "очень",
    "здесь",
    "сегодня",
    "вчера",
    "после",
    "окно",
    "страница",
    "страницу",
    "удали",
    "отправь",
    "отправляй",
    "вставь",
    "скопируй",
    "мой",
    "моя",
    "меньше",
    "больше",
    "дальше",
    "обратно",
    "конец",
    "разговор",
    "работает",
    "будет",
    "смотри",
    "посмотри",
    "проверь",
    "верни",
    "вернись",
    "расскажи",
    "поставь",
    "убери",
    "они",
    "вот",
    "нужен",
    "должен",
    "нажми",
    "конечно",
    "почти",
    "время",
    "снова",
    "опять",
    "сначала",
    "следующий",
    "последний",
    "лучше",
    "тоже",
    "уже",
    "вверх",
    "почту",
    "писать",
];

/// Common English words. Not the ones that are said in every language, such as "okay" and "stop".
const ENGLISH: [&str; 72] = [
    "the", "a", "is", "are", "what", "where", "how", "when", "why", "who", "this", "that", "it", "and", "or",
    "to", "of", "in", "on", "for", "with", "my", "me", "i", "you", "your", "open", "close", "go", "back",
    "show", "find", "make", "write", "type", "send", "can", "do", "does", "not", "don", "now", "there",
    "here", "up", "down", "please", "tell", "read", "search", "play", "turn", "again", "from", "about",
    "will", "would", "should", "could", "have", "has", "was", "be", "let", "want", "need", "much", "many",
    "time", "take", "put", "give",
];

#[cfg(test)]
mod tests {
    use super::Language::{self, English, Russian, Ukrainian};
    use super::{ENGLISH, Impression, RUSSIAN, UKRAINIAN, is_russian, is_ukrainian};

    #[test]
    fn letters_and_words_tell_the_language() {
        for (text, language) in [
            ("Відкрив таблицю.", Ukrainian),
            ("Открыл таблицу, вы её искали.", Russian),
            ("Opened the table.", English),
            ("Відкрив GitHub Desktop і Visual Studio Code.", Ukrainian),
            ("Закрой почту.", Russian),
            ("Закрий пошту.", Ukrainian),
            ("Привет!", Russian),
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

    #[test]
    fn a_language_is_found_by_its_code() {
        for language in Language::ALL {
            assert_eq!(Language::with_code(language.code()), Some(language));
        }
        assert_eq!(Language::with_code("auto"), None);
    }

    /// The language the person is taken to speak after each phrase.
    fn follow(start: Language, phrases: &[&str]) -> Vec<Language> {
        let mut impression = Impression::of(start);
        phrases.iter().map(|phrase| impression.take_in(phrase)).collect()
    }

    #[test]
    fn the_first_words_that_tell_decide() {
        assert_eq!(follow(Ukrainian, &["Окей.", "Йоу, привет."]), [Ukrainian, Russian]);
        assert_eq!(follow(Ukrainian, &["Open the mail"]), [English]);
        assert_eq!(follow(Russian, &["Відкрий пошту"]), [Ukrainian]);
    }

    #[test]
    fn who_speaks_russian_still_does_when_a_word_is_heard_in_another_language() {
        let phrases = [
            "Закрой мне настройки.",
            "Okay.",
            "На новому екрані",
            "Встав той файл.",
            "That sheet.",
            "Ну, четверте.",
            "Telegram Desktop",
        ];
        assert_eq!(follow(Ukrainian, &phrases), [Russian; 7]);
    }

    #[test]
    fn who_goes_over_to_another_language_is_followed() {
        let start = "Открой почту, а потом сделай её на весь экран";
        assert_eq!(follow(Ukrainian, &[start, "А тепер відкрий мені календар"]), [Russian, Ukrainian]);
        assert_eq!(follow(Ukrainian, &[start, "What is on my screen?"]), [Russian, English]);
    }

    #[test]
    fn no_word_is_on_the_list_of_two_languages() {
        assert!(UKRAINIAN.iter().all(|word| !is_russian(word)));
        assert!(RUSSIAN.iter().all(|word| !is_ukrainian(word)));
        assert!(ENGLISH.iter().all(|word| word.is_ascii()));
    }
}
