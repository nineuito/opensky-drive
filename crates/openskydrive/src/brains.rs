//! The models that can answer: what each of them needs, how much it thinks, and which one the
//! person chose. The choice is kept between launches in a small file under
//! `~/Library/Application Support/OpenSkyDrive`.

use crate::settings;
use osd_engine::chatgpt::PlanModel;
use osd_engine::provider::{BY_KEY, Provider};

/// The Claude model that is offered. It answers until another one is chosen.
pub const CLAUDE: &str = "claude-haiku-5-5";
/// What the person knows it as.
pub const CLAUDE_TITLE: &str = "Claude Haiku 5.5";
/// The model of a ChatGPT plan that answers until another one of it is chosen.
pub const OF_PLAN: &str = "gpt-6-luna";
/// The model of a ChatGPT plan that is asked apart from the conversation, where nobody would
/// notice a better one.
pub const BESIDE_PLAN: &str = "gpt-6-luna";
/// The GPT models that are offered for an OpenAI API key, and what the person knows them as. The
/// first one answers until another one is chosen.
pub const OF_KEY: [(&str, &str); 2] =
    [("openai/gpt-6.1-terra", "GPT-6.1 Terra (API key)"), ("openai/gpt-6.2-sol", "GPT-6.2 Sol (API key)")];
/// As [`BESIDE_PLAN`], for an OpenAI API key.
pub const BESIDE_KEY: &str = "openai/gpt-6-luna";

/// How much a model thinks before it answers, unless the person says otherwise.
pub const USUAL_EFFORT: &str = "low";

/// The file's name inside the app's folder.
const FILE_NAME: &str = "brain";

/// What lets a model answer, and what it does by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A Claude model, paid for by use with the person's Anthropic API key.
    Claude,
    /// A GPT model, as a part of the person's ChatGPT plan.
    ChatGpt,
    /// A GPT model, paid for by use with the person's OpenAI API key.
    OpenAi,
    /// A model of the OpenAI Realtime API, paid for by use with an OpenAI API key. It hears and
    /// speaks by itself.
    Realtime,
}

impl Kind {
    /// The kind of `model`, by its name.
    pub fn of(model: &str) -> Self {
        let model = model.trim();
        if model.starts_with("claude") {
            Self::Claude
        } else if model.starts_with(BY_KEY) {
            Self::OpenAi
        } else if model.contains("realtime") {
            Self::Realtime
        } else {
            Self::ChatGpt
        }
    }

    /// Whose API key pays for it, if one does.
    pub fn key_provider(self) -> Option<Provider> {
        match self {
            Self::Claude => Some(Provider::Anthropic),
            Self::ChatGpt => None,
            Self::OpenAi | Self::Realtime => Some(Provider::OpenAi),
        }
    }

    /// The voice, unless the person asks for another one.
    pub fn voice(self) -> &'static str {
        match self {
            Self::Claude | Self::ChatGpt | Self::OpenAi => osd_engine::local::STANDARD_VOICE,
            Self::Realtime => "marin",
        }
    }

    /// The model that finds things on the screen by their description. Empty for models that aim
    /// by themselves.
    pub fn locator_model(self) -> &'static str {
        match self {
            Self::Claude | Self::ChatGpt | Self::OpenAi => "",
            Self::Realtime => "gpt-6-luna",
        }
    }

    /// The model that plans lessons.
    pub fn lesson_model(self) -> &'static str {
        match self {
            Self::Claude => CLAUDE,
            Self::ChatGpt => BESIDE_PLAN,
            Self::OpenAi => BESIDE_KEY,
            Self::Realtime => osd_board::lesson::DEFAULT_PLANNER_MODEL,
        }
    }

    /// How much that one thinks.
    pub fn lesson_effort(self) -> &'static str {
        match self {
            Self::Claude | Self::ChatGpt | Self::OpenAi => "low",
            Self::Realtime => osd_board::lesson::DEFAULT_PLANNER_EFFORT,
        }
    }
}

/// The model of a plan with these `models` that answers until another one is chosen.
pub fn first_of_plan(models: &[PlanModel]) -> String {
    let usual = models.iter().find(|model| model.slug == OF_PLAN);
    usual.or(models.first()).map_or_else(|| OF_PLAN.to_owned(), |model| model.slug.clone())
}

/// The model the person chose in an earlier session, if they ever did.
pub fn load() -> Option<String> {
    settings::read(FILE_NAME).and_then(|text| parse(&text))
}

/// The model a file's text names. Anything that cannot be the name of one is none.
fn parse(text: &str) -> Option<String> {
    let name = text.trim();
    let is_name = !name.is_empty() && name.chars().all(|character| character.is_ascii_graphic());
    is_name.then(|| name.to_owned())
}

/// Keeps `model` as the one that answers from the next launch on, too.
///
/// # Errors
/// Returns an error when the home folder is unknown or the file cannot be written.
pub fn save(model: &str) -> std::io::Result<()> {
    settings::write_current(FILE_NAME, || format!("{model}\n"))
}

#[cfg(test)]
mod tests {
    use super::{Kind, OF_PLAN, PlanModel, first_of_plan, parse};

    #[test]
    fn the_name_of_a_model_says_what_it_needs() {
        for (model, kind) in [
            ("claude-haiku-5-5", Kind::Claude),
            (" claude-sonnet-5-6", Kind::Claude),
            ("gpt-6-luna", Kind::ChatGpt),
            ("gpt-6.1-terra", Kind::ChatGpt),
            ("openai/gpt-6.1-terra", Kind::OpenAi),
            ("gpt-realtime-2.1", Kind::Realtime),
        ] {
            assert_eq!(Kind::of(model), kind, "{model}");
        }
    }

    #[test]
    fn a_plan_begins_with_its_usual_model_or_with_what_it_has() {
        let model = |slug: &str| PlanModel { slug: slug.to_owned(), name: slug.to_uppercase() };
        assert_eq!(first_of_plan(&[model("gpt-7"), model(OF_PLAN)]), OF_PLAN);
        assert_eq!(first_of_plan(&[model("gpt-7"), model("gpt-8")]), "gpt-7");
        assert_eq!(first_of_plan(&[]), OF_PLAN);
    }

    #[test]
    fn only_a_name_is_taken_for_the_chosen_model() {
        assert_eq!(parse("gpt-6-luna\n").as_deref(), Some("gpt-6-luna"));
        for text in ["", " \n", "two words", "gpt-6\u{0}", "модель"] {
            assert_eq!(parse(text), None, "{text:?}");
        }
    }
}
