//! The model that answers, whichever company runs it.

use super::conversation::Request;
use crate::chatgpt::{self, Account, Entry, Site};
use crate::claude;
use crate::protocol::SessionSettings;
use crate::provider::name_at_service;
use crate::realtime::ApiKey;
use anthropic::types::beta::messages::BetaMessageStreamEvent;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::task::AbortHandle;

/// Why there is no reply.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Failure {
    /// The service has no copy of the conversation to go on from.
    #[error("the service lost its copy of the conversation")]
    ThreadLost,
    /// The service does not keep copies for this account.
    #[error("the service keeps no copies of conversations")]
    NoThreads,
    /// The key was refused.
    #[error("the API key was refused")]
    InvalidKey,
    /// The account has no money left.
    #[error("the account has no credit left")]
    OutOfCredit,
    /// The person is not signed in to ChatGPT, or no longer.
    #[error("OpenSkyDrive is not signed in to ChatGPT")]
    SignedOut,
    /// The person's ChatGPT plan, or the part of it this app may use, is used up for now.
    #[error("the ChatGPT plan is used up for now, or the part of it this app may use")]
    PlanUsedUp,
    /// The person's ChatGPT plan cannot be used by apps.
    #[error("this ChatGPT plan cannot be used here: {0}")]
    PlanRefused(String),
    /// The service could not be reached.
    #[error("the service cannot be reached: {0}")]
    NoConnection(String),
    /// Something that may work the next time.
    #[error("{0}")]
    Passing(String),
    /// Something else.
    #[error("{0}")]
    Other(String),
}

impl Failure {
    /// True when the same request may work the next time.
    pub fn is_passing(&self) -> bool {
        matches!(self, Self::NoConnection(_) | Self::Passing(_))
    }

    /// True when no request works until the person sees to their key or plan.
    pub fn shuts_out(&self) -> bool {
        matches!(
            self,
            Self::InvalidKey | Self::OutOfCredit | Self::SignedOut | Self::PlanUsedUp | Self::PlanRefused(_)
        )
    }
}

/// What lets requests in, and with it whose models are asked.
#[derive(Debug, Clone)]
pub enum Access {
    /// Claude models, paid for by use through the person's Anthropic API key.
    AnthropicKey(ApiKey),
    /// GPT models, as a part of the person's ChatGPT plan.
    ChatGptPlan(Account),
    /// GPT models, paid for by use through the person's OpenAI API key.
    OpenAiKey(ApiKey),
}

/// What is asked, and how.
#[derive(Debug, Clone)]
pub struct ServiceConfig {
    /// What lets requests in.
    pub access: Access,
    /// The model to use, such as `claude-haiku-5-5` or, with an OpenAI API key,
    /// `openai/gpt-6.1-terra`.
    pub model: String,
    /// How much the model thinks before it writes, such as `low`.
    pub effort: String,
}

/// How long a service keeps what makes it answer sooner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kept {
    /// A conversation nothing is added to. It starts afresh before the service has to read it
    /// anew.
    pub conversation: Duration,
    /// The instructions, where it is worth reminding the service of them.
    pub instructions: Option<Duration>,
    /// A connection nothing is sent on.
    pub connection: Duration,
}

/// The way to one model, with the instructions and tools it always gets.
#[derive(Debug, Clone)]
pub enum Service {
    Claude(claude::Service),
    ChatGpt(chatgpt::Service),
}

impl Service {
    /// Gets ready to ask `config.model`. Nothing is sent yet.
    pub fn new(config: &ServiceConfig, settings: &SessionSettings) -> Result<Self, Failure> {
        let ServiceConfig { access, model, effort } = config;
        Ok(match access {
            Access::AnthropicKey(key) => Self::Claude(claude::Service::new(key, model, effort, settings)?),
            Access::ChatGptPlan(account) => {
                Self::ChatGpt(chatgpt::Service::new(Entry::Plan(account.clone()), model, effort, settings))
            }
            Access::OpenAiKey(key) => {
                let entry = Entry::Key(key.clone(), Site::default());
                Self::ChatGpt(chatgpt::Service::new(entry, name_at_service(model), effort, settings))
            }
        })
    }

    /// How long it keeps what makes it answer sooner.
    pub fn kept(&self) -> Kept {
        match self {
            Self::Claude(_) => claude::Service::KEPT,
            Self::ChatGpt(_) => chatgpt::Service::KEPT,
        }
    }

    /// Has the service read the instructions and the tools, so that the first reply does not
    /// wait for that, and finds out on the way whether requests are let in.
    pub async fn warm_up(&self) -> Result<(), Failure> {
        match self {
            Self::Claude(service) => service.warm_up().await,
            Self::ChatGpt(service) => service.warm_up().await,
        }
    }

    /// Opens a connection if there is none, so that the next request does not wait for it.
    pub fn connect(&self) {
        match self {
            Self::Claude(service) => service.connect(),
            Self::ChatGpt(service) => service.connect(),
        }
    }

    /// Sends a request. The reply is read in the background from now on.
    pub fn ask(&self, request: Request) -> Reading {
        match self {
            Self::Claude(service) => service.ask(request),
            Self::ChatGpt(service) => service.ask(&request),
        }
    }
}

/// An event of a reply, or why there are no more.
pub type Event = Result<BetaMessageStreamEvent, Failure>;

/// A reply being read. Dropping it hangs up.
#[derive(Debug)]
pub struct Reading {
    events: UnboundedReceiver<Event>,
    task: Option<AbortHandle>,
}

impl Reading {
    /// A reply whose `events` arrive as they are written. A `task` that does nothing but read it
    /// is ended with it.
    pub fn new(events: UnboundedReceiver<Event>, task: Option<AbortHandle>) -> Self {
        Self { events, task }
    }

    /// The next event, or `None` after the last one.
    pub async fn next(&mut self) -> Option<Event> {
        self.events.recv().await
    }

    /// Lets a reply that is complete end by itself, which leaves the connection in order.
    pub fn leave(mut self) {
        self.task = None;
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}
