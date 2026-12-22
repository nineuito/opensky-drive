//! Questions to Claude apart from the conversation.

use super::service::{MOST_WRITTEN, new_client};
use crate::EngineError;
use crate::cost::Usage;
use crate::local::{Failure, Question, usage};
use crate::locate::{LocateError, STREAM_TIMEOUT};
use crate::realtime::ApiKey;
use anthropic::streaming::BetaMessageAccumulator;
use anthropic::types::beta::messages::{
    BetaBase64ImageSourceMediaType, BetaContentBlock, BetaContentBlockDelta, BetaContentBlockParam,
    BetaEffortLevel, BetaImageBlockParam, BetaImageBlockParamSource, BetaJsonOutputFormat, BetaMessageParam,
    BetaMessageStreamEvent, BetaOutputConfig, BetaStopReason, BetaTextBlockParam, BetaThinkingConfigParam,
    MessageCreateParams, MessageCreateSystem,
};
use anthropic::{Client, Error};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use std::sync::Arc;
use tokio::runtime::Runtime;

/// Asks one model questions that have nothing to do with each other. Copies share their
/// connections.
#[derive(Debug, Clone)]
pub struct Asides {
    runtime: Arc<Runtime>,
    client: Client,
    model: String,
    effort: String,
}

impl Asides {
    /// Gets ready to ask `model`. Nothing is sent yet.
    ///
    /// # Errors
    /// Returns an error when the key cannot be sent or the system has no threads left.
    pub fn new(api_key: &ApiKey, model: &str, effort: &str) -> Result<Self, EngineError> {
        Self::with_client(new_client(api_key)?, model, effort)
    }

    fn with_client(client: Client, model: &str, effort: &str) -> Result<Self, EngineError> {
        // The connections are looked after between the questions too.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("asides")
            .enable_all()
            .build()
            .map_err(|error| EngineError::Connection(error.to_string()))?;
        Ok(Self { runtime: Arc::new(runtime), client, model: model.to_owned(), effort: effort.to_owned() })
    }

    /// The model that is asked.
    pub fn model(&self) -> &str {
        &self.model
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
        self.runtime
            .block_on(async {
                tokio::time::timeout(STREAM_TIMEOUT, self.answer(question, on_text, on_usage)).await
            })
            .unwrap_or_else(|_| Err(LocateError::Network("it took too long".to_owned())))
    }

    async fn answer(
        &self,
        question: &Question,
        on_text: &mut dyn FnMut(&str),
        on_usage: &dyn Fn(&Usage),
    ) -> Result<String, LocateError> {
        let params = self.params(question);
        let mut stream = self.client.beta().messages().create_stream(params).await.map_err(Error::from)?;
        let mut so_far = BetaMessageAccumulator::default();
        while let Some(event) = stream.try_next().await.map_err(Error::from)? {
            so_far.push(&event);
            if let BetaMessageStreamEvent::ContentBlockDelta(delta) = &event
                && let BetaContentBlockDelta::Text(text) = &delta.delta
            {
                on_text(&text.text);
            }
        }
        let message = so_far.finish().map_err(|_| LocateError::Unreadable)?;
        on_usage(&Usage::Reply(usage(&message.usage)));
        if let Some(reason @ (BetaStopReason::MaxTokens | BetaStopReason::Refusal)) = &message.stop_reason {
            return Err(LocateError::Stopped(reason.as_str().to_owned()));
        }
        let texts = message.content.iter().filter_map(|block| match block {
            BetaContentBlock::Text(text) => Some(text.text.as_str()),
            _ => None,
        });
        Ok(texts.collect())
    }

    fn params(&self, question: &Question) -> MessageCreateParams {
        let mut output = BetaOutputConfig::new().effort(BetaEffortLevel::from_raw(&self.effort));
        if let Some(schema) = &question.schema {
            output = output.format(BetaJsonOutputFormat::new(schema.clone()));
        }
        // A picture is understood better when it comes before the question about it.
        let mut content: Vec<BetaContentBlockParam> = Vec::new();
        if let Some(jpeg) = &question.jpeg {
            let source = BetaImageBlockParamSource::base64(
                STANDARD.encode(jpeg),
                BetaBase64ImageSourceMediaType::Jpeg,
            );
            content.push(BetaContentBlockParam::Image(BetaImageBlockParam::new(source)));
        }
        content.push(BetaContentBlockParam::Text(BetaTextBlockParam::new(&question.text)));
        let params = MessageCreateParams::builder()
            .model(self.model.as_str())
            .max_tokens(MOST_WRITTEN)
            .messages([BetaMessageParam::user(content)])
            .thinking(BetaThinkingConfigParam::adaptive())
            .output_config(output)
            .build();
        if question.instructions.is_empty() {
            return params;
        }
        params.system(MessageCreateSystem::Blocks(vec![BetaTextBlockParam::new(&question.instructions)]))
    }
}

impl From<Error> for LocateError {
    fn from(error: Error) -> Self {
        if let Error::Api(answer) = &error {
            let status = answer.status().as_u16();
            let reason = match Failure::from(&error) {
                // The answer to a refused key quotes a part of it.
                Failure::InvalidKey => "the key was not accepted".to_owned(),
                _ => answer.message().unwrap_or("no reason given").chars().take(300).collect(),
            };
            return Self::Refused(status, reason);
        }
        match Failure::from(&error) {
            Failure::NoConnection(_) => Self::Network("no connection".to_owned()),
            _ => Self::Network("the request failed".to_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Asides;
    use crate::cost::Usage;
    use crate::local::Question;
    use crate::local::tests::stream;
    use crate::locate::LocateError;
    use anthropic::Client;
    use anthropic::transport::mock::{InstantSleep, MockHttpClient};
    use serde_json::json;
    use std::cell::Cell;

    fn asides(mock: &MockHttpClient) -> Asides {
        let client = Client::builder()
            .api_key("test")
            .http_client(mock.clone())
            .async_sleep(InstantSleep::new())
            .build()
            .expect("a client");
        Asides::with_client(client, "claude-haiku-5-5", "low").expect("a thread")
    }

    #[test]
    fn a_question_is_answered_piece_by_piece_and_its_tokens_are_counted() {
        let mock = MockHttpClient::new();
        mock.push_events(stream("msg_1", "{\"a\":1}"));
        let question = Question {
            instructions: "Plan a lesson.".to_owned(),
            text: "TCP".to_owned(),
            jpeg: Some(vec![0xff, 0xd8]),
            schema: Some(json!({ "type": "object" })),
        };
        let (mut heard, tokens) = (String::new(), Cell::new(0));
        let on_usage = |usage: &Usage| {
            if let Usage::Reply(usage) = usage {
                tokens.set(usage.input + usage.output);
            }
        };
        let answer = asides(&mock).ask(&question, &mut |text| heard.push_str(text), &on_usage);
        assert_eq!(answer.ok().as_deref(), Some("{\"a\":1}"));
        assert_eq!((heard.as_str(), tokens.get()), ("{\"a\":1}", 12));

        let body = mock.last_request().json();
        assert_eq!(body["system"][0]["text"], "Plan a lesson.");
        assert_eq!(body["messages"][0]["content"][0]["source"]["data"], "/9g=");
        assert_eq!(body["messages"][0]["content"][1]["text"], "TCP");
        assert_eq!(body["output_config"]["format"]["type"], "json_schema");
        assert!(body.get("thread").is_none());
    }

    #[test]
    fn a_refused_key_is_a_lasting_failure_that_quotes_nothing() {
        let mock = MockHttpClient::new();
        let refused = json!({ "type": "error",
            "error": { "type": "authentication_error", "message": "invalid x-api-key sk-ant-1234" } });
        mock.push_json(401, refused.to_string());
        let answer = asides(&mock).ask(&Question::default(), &mut |_| {}, &|_| {});
        let Err(error) = answer else { panic!("an error expected") };
        assert!(error.is_permanent());
        assert!(
            matches!(&error, LocateError::Refused(401, reason) if !reason.contains("sk-ant")),
            "{error:?}"
        );
    }
}
