//! The requests to Claude, and what their failures mean.

use crate::local::{Event, Failure, Kept, Reading, Request};
use crate::protocol::{SessionSettings, ToolSpec, own_tools};
use crate::realtime::ApiKey;
use anthropic::error::{ApiErrorKind, ErrorCode};
use anthropic::types::beta::AnthropicBeta;
use anthropic::types::beta::messages::{
    BetaCacheControl, BetaCacheControlEphemeral, BetaCacheControlEphemeralTtl, BetaEffortLevel,
    BetaMessageParam, BetaOutputConfig, BetaTextBlockParam, BetaThinkingConfigParam, BetaTool,
    BetaToolInputSchema, MessageCreateParams, MessageCreateSystem,
};
use anthropic::{Client, Error, ErrorType};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

/// Most tokens one reply may write, its thoughts and calls included. It only stops a reply
/// that rambles on.
pub const MOST_WRITTEN: i64 = 8_192;
/// How long to wait for a connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the service may be silent in the middle of a reply. It sends a sign of life more
/// often than that.
const SILENCE_TIMEOUT: Duration = Duration::from_secs(20);

impl From<&Error> for Failure {
    fn from(error: &Error) -> Self {
        let text = error.to_string();
        let (kind, error_type, code) = match error {
            Error::Api(error) => (error.kind(), error.error_type(), error.error_code()),
            Error::Event(error) => (error.kind(), error.error_type(), error.error_code()),
            Error::Timeout(_) | Error::Connection(_) => return Self::NoConnection(text),
            _ => return Self::Other(text),
        };
        match code {
            Some(
                ErrorCode::ThreadNotFound
                | ErrorCode::ThreadAlreadyContinued
                | ErrorCode::ThreadContinueInFlight
                | ErrorCode::ThreadFingerprintMismatch,
            ) => return Self::ThreadLost,
            Some(ErrorCode::ThreadUnsupportedRequest) => return Self::NoThreads,
            _ => {}
        }
        if error_type == Some(&ErrorType::Billing) || text.contains("credit balance is too low") {
            return Self::OutOfCredit;
        }
        match kind {
            ApiErrorKind::Authentication => Self::InvalidKey,
            // An account without the beta is refused without a code of its own.
            ApiErrorKind::BadRequest if text.contains("thread") => Self::NoThreads,
            ApiErrorKind::BadRequest | ApiErrorKind::NotFound | ApiErrorKind::PermissionDenied => {
                Self::Other(text)
            }
            _ => Self::Passing(text),
        }
    }
}

/// The way to one model, with the instructions and tools it always gets.
#[derive(Debug, Clone)]
pub struct Service {
    client: Client,
    /// The instructions and tools go only with a whole conversation.
    base: Arc<MessageCreateParams>,
    instructions: Arc<MessageCreateSystem>,
    tools: Arc<Vec<BetaTool>>,
    model: String,
}

impl Service {
    /// The copy of a conversation is forgotten after about five minutes without a request, the
    /// instructions after an hour and a connection after a minute. All with a little to spare.
    pub const KEPT: Kept = Kept {
        conversation: Duration::from_secs(270),
        instructions: Some(Duration::from_mins(55)),
        connection: Duration::from_secs(50),
    };

    /// Gets ready to ask `model`. Nothing is sent yet.
    pub fn new(
        api_key: &ApiKey,
        model: &str,
        effort: &str,
        settings: &SessionSettings,
    ) -> Result<Self, Failure> {
        Ok(Self::with_client(new_client(api_key)?, model, effort, settings))
    }

    /// As [`Self::new`], through `client`.
    pub fn with_client(client: Client, model: &str, effort: &str, settings: &SessionSettings) -> Self {
        let base = MessageCreateParams::builder()
            .model(model)
            .max_tokens(MOST_WRITTEN)
            .messages([])
            .thinking(BetaThinkingConfigParam::adaptive())
            .output_config(BetaOutputConfig::new().effort(BetaEffortLevel::from_raw(effort)))
            .cache_control(BetaCacheControl::ephemeral())
            .build();
        let instructions = BetaTextBlockParam::new(&settings.instructions).cache_control(kept_for_an_hour());
        let tools = own_tools().iter().chain(&settings.tools).map(tool).collect();
        Self {
            client,
            base: Arc::new(base),
            instructions: Arc::new(MessageCreateSystem::Blocks(vec![instructions])),
            tools: Arc::new(tools),
            model: model.to_owned(),
        }
    }

    /// Has the service read the instructions and the tools, so that the first reply does not
    /// wait for that, and checks the key on the way.
    pub async fn warm_up(&self) -> Result<(), Failure> {
        let params = self
            .with_instructions(MessageCreateParams::clone(&self.base))
            .messages([BetaMessageParam::user("Get ready.")])
            .max_tokens(0);
        let answer = self.client.beta().messages().create(params).await;
        answer.map(drop).map_err(|error| Failure::from(&error.into()))
    }

    /// Opens a connection if there is none, so that the next request does not wait for it.
    pub fn connect(&self) {
        let (client, model) = (self.client.clone(), self.model.clone());
        tokio::spawn(async move {
            if let Err(error) = client.models().retrieve(model.as_str()).await {
                tracing::debug!(%error, "could not open a connection ahead of time");
            }
        });
    }

    /// Sends a request. The reply is read in the background from now on.
    pub fn ask(&self, request: Request) -> Reading {
        let mut params = MessageCreateParams::clone(&self.base).messages(request.messages);
        if let Some(thread) = request.thread {
            params = params.thread(thread).add_beta(AnthropicBeta::MessageThreads2026_08_12);
        }
        if request.is_whole {
            params = self.with_instructions(params);
        }
        let (events, incoming) = unbounded_channel();
        let client = self.client.clone();
        let task = tokio::spawn(async move {
            if let Err(error) = read(&client, params, &events).await {
                // Nobody waits for a reply that was hung up on.
                let _ = events.send(Err(Failure::from(&error)));
            }
        });
        Reading::new(incoming, Some(task.abort_handle()))
    }

    fn with_instructions(&self, params: MessageCreateParams) -> MessageCreateParams {
        let params = params.system(MessageCreateSystem::clone(&self.instructions));
        self.tools.iter().cloned().fold(params, MessageCreateParams::add_tool)
    }
}

/// The way to the service with the person's key.
pub fn new_client(api_key: &ApiKey) -> Result<Client, Failure> {
    Client::builder()
        .api_key(api_key.expose())
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(SILENCE_TIMEOUT)
        .build()
        .map_err(|error| Failure::Other(error.to_string()))
}

/// Reads a reply to its end, handing over each event as it comes.
async fn read(
    client: &Client,
    params: MessageCreateParams,
    events: &UnboundedSender<Event>,
) -> Result<(), Error> {
    let mut stream = client.beta().messages().create_stream(params).await?;
    while let Some(event) = stream.try_next().await? {
        if events.send(Ok(event)).is_err() {
            break;
        }
    }
    Ok(())
}

fn kept_for_an_hour() -> BetaCacheControl {
    BetaCacheControlEphemeral::new().ttl(BetaCacheControlEphemeralTtl::OneHour).into()
}

/// A tool as the service takes it. Its arguments are sent as they are written, so that the
/// first command runs before the last one is there.
fn tool(spec: &ToolSpec) -> BetaTool {
    BetaTool::new(&spec.name, BetaToolInputSchema::from_raw(spec.parameters.clone()))
        .description(spec.description.as_str())
        .eager_input_streaming(true)
}
