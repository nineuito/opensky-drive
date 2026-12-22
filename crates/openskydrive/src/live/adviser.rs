//! The model asked for the plan of a lesson, apart from the conversation.

use osd_board::lesson::{self, ExplainArgs, ScreenContext};
use osd_engine::cost::{TextUsage, Usage};
use osd_engine::local::{Asides, Question};
use osd_engine::locate::{LocateClient, LocateError, output_text};
use osd_engine::realtime::ApiKey;

/// One model with the way to ask it. Copies share their connections.
#[derive(Debug, Clone)]
pub enum Adviser {
    /// A Claude model, or one of the person's ChatGPT plan.
    Asides(Asides),
    /// A model behind OpenAI's Responses API, paid for by use with an API key.
    OpenAi {
        /// Keeps the connection.
        client: LocateClient,
        /// The API key.
        api_key: ApiKey,
        /// The model's name.
        model: String,
        /// How much it reasons about a lesson; `None` leaves that to the model.
        effort: Option<String>,
    },
}

impl Adviser {
    /// Gets ready to ask an OpenAI `model` with an API key. `effort` is how much it thinks, where
    /// that can be chosen.
    pub fn with_key(api_key: ApiKey, model: &str, effort: Option<&str>) -> Self {
        Self::OpenAi {
            client: LocateClient::new(),
            api_key,
            model: model.to_owned(),
            effort: effort.map(str::to_owned),
        }
    }

    /// The model's name, by which its use is priced.
    pub fn model(&self) -> &str {
        match self {
            Self::Asides(asides) => asides.model(),
            Self::OpenAi { model, .. } => model,
        }
    }

    /// True when each plan costs money, and not a part of the person's ChatGPT plan.
    pub fn is_paid_by_use(&self) -> bool {
        match self {
            Self::Asides(asides) => asides.is_paid_by_use(),
            Self::OpenAi { .. } => true,
        }
    }

    /// Asks for the plan of a lesson and returns its text. Each piece goes to `on_text` as it
    /// comes.
    ///
    /// # Errors
    /// Returns an error when the service cannot be reached, refuses, or stops before the plan is
    /// complete.
    pub fn plan_lesson(
        &self,
        args: &ExplainArgs,
        context: &ScreenContext,
        jpeg: Option<&[u8]>,
        on_text: &mut dyn FnMut(&str),
        on_usage: &dyn Fn(&Usage),
    ) -> Result<String, LocateError> {
        match self {
            Self::Asides(asides) => {
                let question = Question {
                    instructions: lesson::planner_instructions(args.depth),
                    text: lesson::planner_input(args, context),
                    jpeg: jpeg.filter(|_| args.use_screen).map(<[u8]>::to_vec),
                    schema: Some(lesson::lesson_schema()),
                };
                asides.ask(&question, on_text, on_usage)
            }
            Self::OpenAi { client, api_key, model, effort } => {
                let request = lesson::planner_request(model, effort.as_deref(), args, context, jpeg);
                let on_usage = |usage: &TextUsage| on_usage(&Usage::Text(*usage));
                let answer = client.respond_streaming(api_key, request, on_text, &on_usage)?;
                Ok(output_text(&answer))
            }
        }
    }
}
