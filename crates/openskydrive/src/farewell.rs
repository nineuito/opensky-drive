//! Tells when the person ends the conversation, so that the app closes at once, without asking
//! the model.
//!
//! Only a whole utterance that can be nothing else counts. A plain "bye" may be said to somebody
//! in the room or on the phone, so it is left to the model, which has a tool for it.

use crate::task_words::bare_phrase;
use osd_engine::protocol::ToolSpec;
use serde_json::json;

/// The name of the tool that closes the app.
pub const TOOL_NAME: &str = "end_session";

/// What ends the conversation, written without polite and filler words.
const PHRASES: [&str; 62] = [
    "конец связи",
    "конец разговора",
    "разговор окончен",
    "заканчиваем разговор",
    "заканчивай разговор",
    "закончи разговор",
    "закончим разговор",
    "закончить разговор",
    "закончили разговор",
    "завершаем разговор",
    "завершай разговор",
    "заверши разговор",
    "завершить разговор",
    "завершим разговор",
    "выключись",
    "выключайся",
    "выключи себя",
    "отключись",
    "отключайся",
    "закройся",
    "закрывайся",
    "закрой себя",
    "можешь выключиться",
    "можешь отключиться",
    "можешь закрыться",
    "на сегодня хватит",
    "хватит на сегодня",
    "кінець зв'язку",
    "кінець звязку",
    "кінець розмови",
    "розмову закінчено",
    "закінчуємо розмову",
    "закінчуй розмову",
    "закінчи розмову",
    "закінчимо розмову",
    "закінчити розмову",
    "закінчили розмову",
    "завершуємо розмову",
    "завершуй розмову",
    "заверши розмову",
    "завершити розмову",
    "завершимо розмову",
    "вимкнись",
    "вимикайся",
    "вимкни себе",
    "відключись",
    "відключайся",
    "закрийся",
    "закривайся",
    "закрий себе",
    "можеш вимкнутись",
    "можеш закритись",
    "на сьогодні досить",
    "досить на сьогодні",
    "end conversation",
    "end of conversation",
    "finish conversation",
    "close yourself",
    "quit yourself",
    "shut yourself down",
    "turn yourself off",
    "switch yourself off",
];

/// True when `transcript` is nothing but the end of the conversation.
pub fn is_farewell(transcript: &str) -> bool {
    bare_phrase(transcript).is_some_and(|phrase| PHRASES.contains(&phrase.as_str()))
}

/// The tool, offered to the model like an added app's tool.
pub fn tool_spec() -> ToolSpec {
    ToolSpec {
        name: TOOL_NAME.to_owned(),
        description: "Closes you, OpenSkyDrive, for good. Use when the person says goodbye to you, says that \
                      you are done for now, or asks to end the conversation, to switch you off or to close \
                      OpenSkyDrive. Write a word or two of goodbye in the same reply, before the call. Not for \
                      closing another app or window."
            .to_owned(),
        parameters: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
    }
}

#[cfg(test)]
mod tests {
    use super::{PHRASES, is_farewell};
    use crate::task_words::{bare_phrase, task_word};

    #[test]
    fn the_end_of_the_conversation_is_recognised_with_polite_words_around_it() {
        for said in [
            "Окей, конец связи.",
            "Заканчивай разговор.",
            "Заканчиваем разговор",
            "Ну всё, давай, выключись, пожалуйста.",
            "Скай, закройся!",
            "Все, кінець зв’язку.",
            "Окей, закінчуємо розмову.",
            "Вимкнись, будь ласка.",
            "Okay, end the conversation please.",
            "Turn yourself off.",
        ] {
            assert!(is_farewell(said), "{said}");
        }
    }

    #[test]
    fn anything_that_may_mean_something_else_is_left_to_the_model() {
        for said in [
            "Закрой приложение.",
            "Выключи музыку.",
            "Заканчивай.",
            "Ну всё, пока!",
            "Бувай.",
            "Shut down the computer.",
            "Как тебя выключить?",
            "Напиши ему, что разговор окончен",
            "Close the window.",
            "",
        ] {
            assert!(!is_farewell(said), "{said}");
        }
    }

    #[test]
    fn every_phrase_can_be_said_and_is_not_a_command_for_the_task() {
        for phrase in PHRASES {
            assert_eq!(bare_phrase(phrase).as_deref(), Some(phrase));
            assert_eq!(task_word(phrase), None, "{phrase}");
        }
    }
}
