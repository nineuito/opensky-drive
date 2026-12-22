//! Words that control a running task, recognised on the person's transcript without
//! waiting for the model: "stop", "pause", "continue" and their close variants, in English,
//! Ukrainian and Russian.
//!
//! Only a whole utterance counts. "Stop" is a command; "stop the music and open Spotify" is
//! a request for the model. Polite and filler words around the command are allowed.

/// A command for the task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskWord {
    /// End the task.
    Stop,
    /// Hold the task until the person says to go on.
    Pause,
    /// Go on with a paused task.
    Continue,
}

/// Words that may surround a command without changing it.
const EXTRA_WORDS: &[&str] = &[
    "please",
    "now",
    "the",
    "task",
    "it",
    "that",
    "this",
    "ok",
    "okay",
    "hey",
    "sky",
    "skydrive",
    "openskydrive",
    "just",
    "right",
    "thanks",
    "so",
    "будь",
    "ласка",
    "пожалуйста",
    "дякую",
    "спасибо",
    "зараз",
    "сейчас",
    "вже",
    "уже",
    "поки",
    "пока",
    "все",
    "всё",
    "всьо",
    "це",
    "то",
    "это",
    "його",
    "її",
    "его",
    "её",
    "завдання",
    "задачу",
    "ок",
    "окей",
    "добре",
    "хорошо",
    "ладно",
    "так",
    "да",
    "ну",
    "давай",
    "просто",
    "слухай",
    "слушай",
    "гей",
    "ей",
    "скай",
    "блін",
    "блин",
    "бля",
];

/// The commands, written with their extra words removed.
const PHRASES: &[(&str, TaskWord)] = &[
    ("stop", TaskWord::Stop),
    ("stop stop", TaskWord::Stop),
    ("cancel", TaskWord::Stop),
    ("abort", TaskWord::Stop),
    ("never mind", TaskWord::Stop),
    ("nevermind", TaskWord::Stop),
    ("enough", TaskWord::Stop),
    ("forget", TaskWord::Stop),
    ("stop doing", TaskWord::Stop),
    ("pause", TaskWord::Pause),
    ("hold on", TaskWord::Pause),
    ("hang on", TaskWord::Pause),
    ("wait", TaskWord::Pause),
    ("wait a second", TaskWord::Pause),
    ("wait a moment", TaskWord::Pause),
    ("wait a minute", TaskWord::Pause),
    ("one moment", TaskWord::Pause),
    ("one second", TaskWord::Pause),
    ("continue", TaskWord::Continue),
    ("carry on", TaskWord::Continue),
    ("go on", TaskWord::Continue),
    ("resume", TaskWord::Continue),
    ("keep going", TaskWord::Continue),
    ("go ahead", TaskWord::Continue),
    ("unpause", TaskWord::Continue),
    ("you can continue", TaskWord::Continue),
    ("стоп", TaskWord::Stop),
    ("стоп стоп", TaskWord::Stop),
    ("зупинись", TaskWord::Stop),
    ("зупини", TaskWord::Stop),
    ("остановись", TaskWord::Stop),
    ("останови", TaskWord::Stop),
    ("припини", TaskWord::Stop),
    ("прекрати", TaskWord::Stop),
    ("перестань", TaskWord::Stop),
    ("скасуй", TaskWord::Stop),
    ("відміни", TaskWord::Stop),
    ("отмени", TaskWord::Stop),
    ("відміна", TaskWord::Stop),
    ("отмена", TaskWord::Stop),
    ("відбій", TaskWord::Stop),
    ("отбой", TaskWord::Stop),
    ("досить", TaskWord::Stop),
    ("годі", TaskWord::Stop),
    ("хватит", TaskWord::Stop),
    ("хватить", TaskWord::Stop),
    ("забудь", TaskWord::Stop),
    ("не треба", TaskWord::Stop),
    ("не надо", TaskWord::Stop),
    ("не нужно", TaskWord::Stop),
    ("пауза", TaskWord::Pause),
    ("почекай", TaskWord::Pause),
    ("зачекай", TaskWord::Pause),
    ("чекай", TaskWord::Pause),
    ("подожди", TaskWord::Pause),
    ("погоди", TaskWord::Pause),
    ("стій", TaskWord::Pause),
    ("стой", TaskWord::Pause),
    ("постій", TaskWord::Pause),
    ("постой", TaskWord::Pause),
    ("секунду", TaskWord::Pause),
    ("секундочку", TaskWord::Pause),
    ("хвилину", TaskWord::Pause),
    ("хвилинку", TaskWord::Pause),
    ("минуту", TaskWord::Pause),
    ("минутку", TaskWord::Pause),
    ("одну секунду", TaskWord::Pause),
    ("одну хвилину", TaskWord::Pause),
    ("одну минуту", TaskWord::Pause),
    ("почекай секунду", TaskWord::Pause),
    ("почекай хвилину", TaskWord::Pause),
    ("почекай хвилинку", TaskWord::Pause),
    ("зачекай хвилинку", TaskWord::Pause),
    ("подожди секунду", TaskWord::Pause),
    ("подожди минуту", TaskWord::Pause),
    ("подожди минутку", TaskWord::Pause),
    ("продовжуй", TaskWord::Continue),
    ("продовжуємо", TaskWord::Continue),
    ("продолжай", TaskWord::Continue),
    ("продолжаем", TaskWord::Continue),
    ("далі", TaskWord::Continue),
    ("дальше", TaskWord::Continue),
    ("поїхали", TaskWord::Continue),
    ("поехали", TaskWord::Continue),
    ("можеш продовжувати", TaskWord::Continue),
    ("можешь продолжать", TaskWord::Continue),
];

/// The longest utterance looked at, in words: anything longer is a request for the model.
const MAX_WORDS: usize = 6;

/// The task command a transcript is, if it is one.
pub fn task_word(transcript: &str) -> Option<TaskWord> {
    let phrase = bare_phrase(transcript)?;
    PHRASES.iter().find(|(known, _)| *known == phrase).map(|(_, word)| *word)
}

/// The words of a transcript without the polite and filler ones, in small letters. `None` when it
/// is too long to be a command by itself.
pub fn bare_phrase(transcript: &str) -> Option<String> {
    let lowered = transcript.to_lowercase().replace(['\u{2019}', '\u{2bc}'], "'");
    let words: Vec<&str> = lowered
        .split(|character: char| !(character.is_alphanumeric() || character == '\''))
        .map(|word| word.trim_matches('\''))
        .filter(|word| !word.is_empty())
        .collect();
    if words.is_empty() || words.len() > MAX_WORDS {
        return None;
    }
    let kept: Vec<&str> = words.into_iter().filter(|word| !EXTRA_WORDS.contains(word)).collect();
    Some(kept.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_commands_are_recognised_with_punctuation_and_polite_words() {
        for (said, word) in [
            ("Stop.", TaskWord::Stop),
            ("stop it", TaskWord::Stop),
            ("Stop, stop!", TaskWord::Stop),
            ("OK, cancel that.", TaskWord::Stop),
            ("Never mind.", TaskWord::Stop),
            ("Hey Sky, stop the task please.", TaskWord::Stop),
            ("Pause.", TaskWord::Pause),
            ("Hold on.", TaskWord::Pause),
            ("Wait a second.", TaskWord::Pause),
            ("Continue.", TaskWord::Continue),
            ("Carry on, please.", TaskWord::Continue),
            ("OK, go ahead.", TaskWord::Continue),
            ("Resume the task.", TaskWord::Continue),
            ("Стоп, блін!", TaskWord::Stop),
            ("Так, все, зупинись.", TaskWord::Stop),
            ("Не надо.", TaskWord::Stop),
            ("Слухай, почекай хвилинку.", TaskWord::Pause),
            ("Стій!", TaskWord::Pause),
            ("Ну давай далі.", TaskWord::Continue),
            ("Продолжай, пожалуйста.", TaskWord::Continue),
        ] {
            assert_eq!(task_word(said), Some(word), "{said}");
        }
    }

    #[test]
    fn requests_that_merely_contain_a_command_are_left_to_the_model() {
        for said in [
            "Stop the music and open Spotify.",
            "Wait for the page to load.",
            "Continue to the next page.",
            "Don't stop.",
            "How is it going?",
            "Can you pause the video?",
            "Go on to the second result.",
            "",
            "Hmm.",
            "stop stop stop stop stop stop stop",
            "Зупини музику і відкрий пошту.",
            "Не зупиняйся.",
            "Почекай, поки сторінка завантажиться.",
            "Далі до другого результату.",
            "Так, давай.",
        ] {
            assert_eq!(task_word(said), None, "{said}");
        }
    }

    #[test]
    fn apostrophes_and_case_do_not_matter() {
        assert_eq!(task_word("NEVER MIND"), Some(TaskWord::Stop));
        assert_eq!(task_word("'stop'"), Some(TaskWord::Stop));
    }
}
