//! The `settings` tool: the model changes the voice and the language of the answers at the
//! person's request, and opens the settings window for everything else.

use crate::manner_setting::known_voice;
use osd_engine::local::{Language, VOICES};
use osd_engine::protocol::ToolSpec;
use serde_json::{Value, json};

/// The name of the tool.
pub const TOOL_NAME: &str = "settings";
/// Stands for answering in the language the person speaks.
const AS_SPOKEN: &str = "auto";

/// What the model asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// The settings window.
    Open,
    /// Another voice, another language, or both.
    Change {
        /// The voice's name.
        voice: Option<&'static str>,
        /// The language to answer in; the inner `None` is the one the person speaks.
        language: Option<Option<Language>>,
    },
}

/// What a call with these `arguments` asks for, or what is wrong with them, for the model.
pub fn requested(arguments: &str) -> Result<Request, String> {
    let arguments = if arguments.trim().is_empty() { "{}" } else { arguments };
    let arguments: Value =
        serde_json::from_str(arguments).map_err(|_| "the arguments cannot be read".to_owned())?;
    let word = |name: &str| arguments.get(name).filter(|value| !value.is_null());
    let voice = word("voice")
        .map(|voice| {
            let known = voice.as_str().and_then(known_voice);
            known.ok_or_else(|| format!("`voice` must be one of {}", VOICES.join(", ")))
        })
        .transpose()?;
    let language = word("language")
        .map(|language| match language.as_str() {
            Some(AS_SPOKEN) => Ok(None),
            code => match code.and_then(Language::with_code) {
                Some(language) => Ok(Some(language)),
                None => Err(format!("`language` must be one of {}", language_codes().join(", "))),
            },
        })
        .transpose()?;
    Ok(if voice.is_none() && language.is_none() {
        Request::Open
    } else {
        Request::Change { voice, language }
    })
}

fn language_codes() -> Vec<&'static str> {
    std::iter::once(AS_SPOKEN).chain(Language::ALL.map(Language::code)).collect()
}

/// The tool, offered to the model like an added app's tool.
pub fn tool_spec() -> ToolSpec {
    ToolSpec {
        name: TOOL_NAME.to_owned(),
        description: "Changes how you, OpenSkyDrive, speak: `language` is the language you answer in (`auto` is \
                      the one the person speaks), `voice` your voice (F1 to F5 are women, M1 to M5 men). Without \
                      arguments it opens your settings window: there are the voice, the language, the model, the \
                      names to know, the memory, the phone and the cost. Use it when the person asks for another \
                      language or voice, or where your settings are."
            .to_owned(),
        parameters: json!({
            "type": "object",
            "properties": {
                "language": { "type": "string", "enum": language_codes() },
                "voice": { "type": "string", "enum": VOICES },
            },
            "additionalProperties": false,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::{Language, Request, requested};

    #[test]
    fn a_call_without_a_wish_opens_the_window() {
        for arguments in ["", "{}", " {} "] {
            assert_eq!(requested(arguments), Ok(Request::Open), "{arguments:?}");
        }
    }

    #[test]
    fn the_voice_and_the_language_are_changed_apart_or_together() {
        let change = |voice, language| Ok(Request::Change { voice, language });
        assert_eq!(requested(r#"{"voice":"M2"}"#), change(Some("M2"), None));
        assert_eq!(requested(r#"{"language":"auto"}"#), change(None, Some(None)));
        assert_eq!(
            requested(r#"{"language":"en","voice":"F3"}"#),
            change(Some("F3"), Some(Some(Language::English)))
        );
    }

    #[test]
    fn what_there_is_not_is_refused_with_what_there_is() {
        let refused = |arguments: &str| requested(arguments).expect_err("not possible");
        assert!(refused(r#"{"voice":"marin"}"#).contains("F1, F2"));
        assert!(refused(r#"{"language":"de"}"#).contains("auto, uk, ru, en"));
        assert!(refused("not json").contains("cannot be read"));
    }
}
