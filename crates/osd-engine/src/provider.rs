//! The companies whose models can run a session, and what differs between them for the app.

/// How the name of a GPT model begins that is paid for by use, with an OpenAI API key. Without it
/// the name means the same model as a part of a ChatGPT plan.
pub const BY_KEY: &str = "openai/";

/// What its service calls `model`.
pub fn name_at_service(model: &str) -> &str {
    model.strip_prefix(BY_KEY).unwrap_or(model)
}

/// The company behind a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    /// Claude. It is given the person's words as text and answers with text: hearing and
    /// speaking happen on this Mac.
    Anthropic,
    /// A GPT model, which gets and gives text as Claude does, or one of the Realtime API, which
    /// hears and speaks by itself.
    OpenAi,
}

impl Provider {
    /// The company behind `model`, by the model's name.
    pub fn of(model: &str) -> Self {
        if model.trim().starts_with("claude") { Self::Anthropic } else { Self::OpenAi }
    }

    /// The company's name, for the person.
    pub fn name(self) -> &'static str {
        match self {
            Self::Anthropic => "Anthropic",
            Self::OpenAi => "OpenAI",
        }
    }

    /// The environment variable its API key is read from.
    pub fn key_variable(self) -> &'static str {
        match self {
            Self::Anthropic => "ANTHROPIC_API_KEY",
            Self::OpenAi => "OPENAI_API_KEY",
        }
    }

    /// How its API keys begin.
    pub fn key_start(self) -> &'static str {
        match self {
            Self::Anthropic => "sk-ant-",
            Self::OpenAi => "sk-",
        }
    }

    /// Where a person makes an API key.
    pub fn keys_page(self) -> &'static str {
        match self {
            Self::Anthropic => "https://platform.claude.com/settings/keys",
            Self::OpenAi => "https://platform.openai.com/api-keys",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Provider, name_at_service};

    #[test]
    fn the_company_is_known_by_the_name_of_the_model() {
        for model in ["claude-haiku-5-5", " claude-sonnet-5-6"] {
            assert_eq!(Provider::of(model), Provider::Anthropic, "{model}");
        }
        for model in ["gpt-realtime-2.1", "gpt-6-luna", "openai/gpt-6.1-terra", ""] {
            assert_eq!(Provider::of(model), Provider::OpenAi, "{model}");
        }
    }

    #[test]
    fn a_service_knows_its_models_without_what_says_how_they_are_paid_for() {
        assert_eq!(name_at_service("openai/gpt-6.1-terra"), "gpt-6.1-terra");
        assert_eq!(name_at_service("gpt-6.1-terra"), "gpt-6.1-terra");
        assert_eq!(name_at_service("claude-haiku-5-5"), "claude-haiku-5-5");
    }
}
