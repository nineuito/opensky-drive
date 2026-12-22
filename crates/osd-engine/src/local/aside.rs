//! Questions to the model apart from the conversation, such as for the plan of a lesson. They
//! come from threads that wait for the answer.

use super::service::{Access, ServiceConfig};
use crate::cost::Usage;
use crate::locate::LocateError;
use crate::{EngineError, chatgpt, claude};
use serde_json::Value;

/// One question.
#[derive(Debug, Clone, Default)]
pub struct Question {
    /// Standing instructions; may be empty.
    pub instructions: String,
    /// The question itself.
    pub text: String,
    /// A picture it is about, as JPEG bytes.
    pub jpeg: Option<Vec<u8>>,
    /// The JSON schema the answer has to follow.
    pub schema: Option<Value>,
}

/// Asks one model questions that have nothing to do with each other. Copies share their
/// connections.
#[derive(Debug, Clone)]
pub enum Asides {
    /// A Claude model.
    Claude(claude::Asides),
    /// A model of the person's ChatGPT plan.
    ChatGpt(chatgpt::Asides),
}

impl Asides {
    /// Gets ready to ask `config.model`. Nothing is sent yet.
    ///
    /// # Errors
    /// Returns an error when the key cannot be sent or the system has no threads left.
    pub fn new(config: &ServiceConfig) -> Result<Self, EngineError> {
        let ServiceConfig { access, model, effort } = config;
        Ok(match access {
            Access::AnthropicKey(key) => Self::Claude(claude::Asides::new(key, model, effort)?),
            Access::ChatGptPlan(account) => {
                Self::ChatGpt(chatgpt::Asides::new(account.clone(), model, effort))
            }
        })
    }

    /// The model that is asked.
    pub fn model(&self) -> &str {
        match self {
            Self::Claude(asides) => asides.model(),
            Self::ChatGpt(asides) => asides.model(),
        }
    }

    /// True when each question costs money, and not a part of the person's ChatGPT plan.
    pub fn is_paid_by_use(&self) -> bool {
        matches!(self, Self::Claude(_))
    }

    /// Asks `question` and waits for the answer. Each piece of it goes to `on_text` as it
    /// comes, and the tokens it took to `on_usage`. Must not be called from asynchronous code.
    ///
    /// # Errors
    /// Returns an error when the service cannot be reached, refuses, or stops before the answer
    /// is complete.
    pub fn ask(
        &self,
        question: &Question,
        on_text: &mut dyn FnMut(&str),
        on_usage: &dyn Fn(&Usage),
    ) -> Result<String, LocateError> {
        match self {
            Self::Claude(asides) => asides.ask(question, on_text, on_usage),
            Self::ChatGpt(asides) => asides.ask(question, on_text, on_usage),
        }
    }
}
