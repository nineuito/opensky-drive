//! The companies whose models can run a session, and what differs between them for the app.

/// The company behind a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    /// Claude. It is given the person's words as text and answers with text: hearing and
    /// speaking happen on this Mac.
    Anthropic,
    /// A model of the OpenAI Realtime API, which hears and speaks by itself.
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
    use super::Provider;

    #[test]
    fn the_company_is_known_by_the_name_of_the_model() {
        for model in ["claude-haiku-5-5", " claude-sonnet-5-6"] {
            assert_eq!(Provider::of(model), Provider::Anthropic, "{model}");
        }
        for model in ["gpt-realtime-2.1", "gpt-6-luna", ""] {
            assert_eq!(Provider::of(model), Provider::OpenAi, "{model}");
        }
    }
}
