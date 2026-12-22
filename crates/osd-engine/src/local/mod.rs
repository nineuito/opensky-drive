//! The engine for a model that reads and writes: speech is heard and spoken on this Mac, and only
//! text and pictures of the screen go to the model.

mod aside;
mod conversation;
pub mod instructions;
pub mod phrases;
mod service;
mod session;

pub use aside::{Asides, Question};
pub(crate) use conversation::Request;
pub use osd_speech::files::missing_bytes as missing_speech_bytes;
pub use osd_speech::language::Language;
pub use osd_speech::names;
pub use osd_speech::voice::{STANDARD_STYLE as STANDARD_VOICE, STYLES as VOICES};
pub use service::{Access, Failure, ServiceConfig};
pub(crate) use service::{Event, Kept, Reading};
pub(crate) use session::usage;

use crate::manner::SharedManner;
use crate::protocol::SessionSettings;
use crate::realtime::SessionEnd;
use crate::reply_mode::SharedReplyMode;
use crate::{EngineError, EngineEvent, EngineInput, Preparation};
use anthropic::types::beta::messages::BetaMessageStreamEvent;
use osd_speech::listener::{Heard, Listener, Models};
use osd_speech::speaker::{Line, Speaker, Spoken, VoiceChoice};
use osd_speech::{SpeechError, files};
use service::Service;
use session::{Action, Session};
use std::collections::VecDeque;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::Instant;

/// A conversation of this size, in tokens, starts afresh at the first quiet moment.
const LONG: u64 = 50_000;
/// How long the person's words wait for the end of a reply they interrupted. Going on from it
/// saves sending the whole conversation again.
const PATIENCE: Duration = Duration::from_millis(400);

/// What the model is told about the names in a phrase, if there are any.
type NoteAbout = dyn Fn(&str) -> Option<String> + Send + Sync;

/// Explains the names in what the person says, for the model: names in another language are written
/// down by ear.
#[derive(Clone)]
pub struct NameNotes(Arc<NoteAbout>);

impl NameNotes {
    /// `note` gives what the model is told.
    pub fn new(note: impl Fn(&str) -> Option<String> + Send + Sync + 'static) -> Self {
        Self(Arc::new(note))
    }

    fn about(&self, said: &str) -> Option<String> {
        (self.0)(said)
    }
}

impl Default for NameNotes {
    fn default() -> Self {
        Self::new(|_| None)
    }
}

impl fmt::Debug for NameNotes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("NameNotes")
    }
}

/// What hears the person and speaks to them.
#[derive(Debug)]
struct Sound {
    listener: Listener,
    heard: UnboundedReceiver<Heard>,
    speaker: Speaker,
    spoken: UnboundedReceiver<Spoken>,
}

impl Sound {
    /// Loads the models from `folder`, both at once.
    fn start(folder: &Path, style: &str) -> Result<Self, SpeechError> {
        let (on_heard, heard) = unbounded_channel();
        let (on_spoken, spoken) = unbounded_channel();
        let voice = VoiceChoice { folder: folder.join(files::VOICE), style: style.to_owned() };
        // The engine reads both to its end, and nothing is heard or said without it.
        let speaker =
            std::thread::spawn(move || Speaker::start(voice, move |spoken| drop(on_spoken.send(spoken))));
        let listener = Listener::start(Models::inside(folder), move |heard| drop(on_heard.send(heard)))?;
        let speaker = speaker.join().map_err(|_| SpeechError::Model {
            model: "speaker".to_owned(),
            reason: "it stopped while loading".to_owned(),
        })??;
        Ok(Self { listener, heard, speaker, spoken })
    }
}

/// What is told while the sound of a session is made ready.
#[derive(Debug)]
enum News {
    Stage(Preparation),
    Prepared(Result<Sound, SpeechError>),
}

/// Fetches what is missing of the models in `folder` and loads them, on a thread of its own.
fn prepare(folder: PathBuf, style: String) -> UnboundedReceiver<News> {
    let (sender, news) = unbounded_channel();
    std::thread::spawn(move || {
        // Nobody is there to be told once the app ends.
        let tell = |news| drop(sender.send(news));
        let mut on_progress = |progress| tell(News::Stage(Preparation::Fetching(progress)));
        let sound = files::fetch(&folder, &mut on_progress).and_then(|()| {
            tell(News::Stage(Preparation::Loading));
            Sound::start(&folder, &style)
        });
        tell(News::Prepared(sound));
    });
    news
}

/// Follows the choice of the model that answers.
#[derive(Debug)]
struct Choice {
    chosen: watch::Receiver<ServiceConfig>,
    /// The model chosen last is being got ready to answer.
    coming: JoinSet<Switch>,
}

/// A chosen model that can answer, or why it cannot.
type Switch = (String, Result<Service, Failure>);

impl Choice {
    /// Waits for another model to be chosen and got ready. Nothing is lost when this is given up
    /// and called again.
    async fn next(&mut self, settings: &SessionSettings) -> Switch {
        loop {
            tokio::select! {
                Ok(()) = self.chosen.changed() => {
                    let config = self.chosen.borrow_and_update().clone();
                    let settings = settings.clone();
                    // Only the last choice counts.
                    self.coming = JoinSet::new();
                    self.coming.spawn(async move {
                        let service = ready_service(&config, &settings).await;
                        (config.model, service)
                    });
                }
                Some(Ok(switch)) = self.coming.join_next() => return switch,
                else => std::future::pending().await,
            }
        }
    }
}

/// The way to a model that is known to let requests in.
async fn ready_service(config: &ServiceConfig, settings: &SessionSettings) -> Result<Service, Failure> {
    let service = Service::new(config, settings)?;
    service.warm_up().await?;
    Ok(service)
}

/// Answers the person, one session after another.
#[derive(Debug)]
pub struct Engine {
    service: Service,
    choice: Choice,
    settings: SessionSettings,
    reply_mode: SharedReplyMode,
    manner: SharedManner,
    names: NameNotes,
    sound: Option<Sound>,
    /// Tells of the sound until it is there.
    preparing: Option<UnboundedReceiver<News>>,
    has_run: bool,
}

impl Engine {
    /// Gets ready to answer with the model that is `chosen`: has its service read the instructions.
    /// When another one is chosen later, the session goes over to it as soon as that can answer, or
    /// tells why it cannot, with [`EngineEvent::Switched`] and [`EngineEvent::NotSwitched`].
    ///
    /// Meanwhile and after that the models that hear and speak are loaded from `models`, and first
    /// fetched to there if they are missing; sessions tell how far that is with
    /// [`EngineEvent::Preparing`]. It takes a second or two, and a few minutes the first time on a
    /// Mac. Without `models` it answers in writing only. It speaks in the voice of `manner`, not in
    /// the one the settings name. `names` explains the names in what the person says.
    ///
    /// # Errors
    /// Returns an error when the service cannot be reached or does not let requests in.
    pub async fn start(
        mut chosen: watch::Receiver<ServiceConfig>,
        settings: SessionSettings,
        reply_mode: SharedReplyMode,
        manner: SharedManner,
        names: NameNotes,
        models: Option<&Path>,
    ) -> Result<Self, EngineError> {
        let config = chosen.borrow_and_update().clone();
        let service = Service::new(&config, &settings)?;
        Self::start_with(service, chosen, settings, reply_mode, manner, names, models).await
    }

    async fn start_with(
        service: Service,
        chosen: watch::Receiver<ServiceConfig>,
        settings: SessionSettings,
        reply_mode: SharedReplyMode,
        manner: SharedManner,
        names: NameNotes,
        models: Option<&Path>,
    ) -> Result<Self, EngineError> {
        let preparing = models.map(|folder| prepare(folder.to_owned(), manner.get().voice));
        service.warm_up().await?;
        let choice = Choice { chosen, coming: JoinSet::new() };
        Ok(Self {
            service,
            choice,
            settings,
            reply_mode,
            manner,
            names,
            sound: None,
            preparing,
            has_run: false,
        })
    }

    /// Runs one session until `inputs` closes or the conversation should start afresh, which
    /// is reported as [`SessionEnd::Renewal`]. `on_event` returns false to end it.
    ///
    /// # Errors
    /// Returns an error when the models that hear and speak cannot be had.
    pub async fn run_session(
        &mut self,
        inputs: &mut UnboundedReceiver<EngineInput>,
        on_event: &mut (dyn FnMut(EngineEvent) -> bool + Send),
    ) -> Result<SessionEnd, EngineError> {
        if std::mem::replace(&mut self.has_run, true) {
            let service = self.service.clone();
            tokio::spawn(async move { warm_up(&service).await });
        }
        let session = Session::new(
            self.settings.clone(),
            self.reply_mode.clone(),
            self.manner.clone(),
            self.names.clone(),
        );
        let mut run = Run {
            service: &self.service,
            manner: &self.manner,
            session,
            reading: None,
            last_event: Instant::now(),
            last_request: Instant::now(),
            held_up_since: None,
        };
        if !on_event(EngineEvent::Ready) {
            return Ok(SessionEnd::InputsClosed);
        }
        loop {
            let step = tokio::select! {
                biased;
                switch = self.choice.next(&self.settings) => Step::Switch(switch),
                step = run.next_step(inputs, self.sound.as_mut(), self.preparing.as_mut()) => step,
            };
            let actions = match step {
                Step::Do(actions) => actions,
                Step::End(end) => return Ok(end),
                Step::Switch((model, Ok(service))) => {
                    drop(run);
                    self.service = service;
                    self.has_run = false;
                    let is_there = on_event(EngineEvent::Switched(model));
                    return Ok(if is_there { SessionEnd::Renewal } else { SessionEnd::InputsClosed });
                }
                Step::Switch((model, Err(failure))) => {
                    vec![Action::Tell(EngineEvent::NotSwitched { model, failure })]
                }
                Step::Hear(News::Stage(stage)) => vec![Action::Tell(EngineEvent::Preparing(stage))],
                Step::Hear(News::Prepared(sound)) => {
                    self.preparing = None;
                    self.sound = Some(sound.map_err(|error| EngineError::Speech(error.to_string()))?);
                    vec![Action::Tell(EngineEvent::Preparing(Preparation::Done))]
                }
            };
            if !run.carry_out(actions, self.sound.as_ref(), on_event) {
                return Ok(SessionEnd::InputsClosed);
            }
        }
    }
}

/// What came of waiting for something to happen.
enum Step {
    Do(Vec<Action>),
    Hear(News),
    Switch(Switch),
    End(SessionEnd),
}

/// One session at work.
struct Run<'a> {
    service: &'a Service,
    manner: &'a SharedManner,
    session: Session,
    reading: Option<Reading>,
    /// When something last happened in the conversation.
    last_event: Instant,
    last_request: Instant,
    /// Since when the person has waited for the end of a reply they interrupted.
    held_up_since: Option<Instant>,
}

impl Run<'_> {
    /// Waits for the next thing that happens and has the session decide what to do about it.
    async fn next_step(
        &mut self,
        inputs: &mut UnboundedReceiver<EngineInput>,
        sound: Option<&mut Sound>,
        preparing: Option<&mut UnboundedReceiver<News>>,
    ) -> Step {
        let timer = self.timer();
        let is_reading = self.session.is_reading();
        let (heard, spoken, listener, speaker) = match sound {
            Some(Sound { listener, heard, speaker, spoken }) => {
                (Some(heard), Some(spoken), Some(listener), Some(speaker))
            }
            None => (None, None, None, None),
        };
        let actions = tokio::select! {
            biased;
            input = inputs.recv() => match input {
                None => return Step::End(SessionEnd::InputsClosed),
                Some(EngineInput::StartOver) => return Step::End(SessionEnd::Renewal),
                Some(EngineInput::Audio(samples)) => {
                    if let Some(listener) = listener {
                        listener.hear(samples);
                    }
                    return Step::Do(Vec::new());
                }
                Some(EngineInput::Picture(picture)) => {
                    return Step::Do(self.session.input(EngineInput::Picture(picture)));
                }
                Some(input) => self.session.input(input),
            },
            Some(heard) = next(heard) => {
                if heard == Heard::Started && self.last_request.elapsed() > self.service.kept().connection {
                    self.last_request = Instant::now();
                    self.service.connect();
                }
                self.session.heard(heard)
            }
            Some(spoken) = next(spoken) => {
                if speaker.is_some_and(|speaker| speaker.is_stale(&spoken)) {
                    return Step::Do(Vec::new());
                }
                match spoken.sound {
                    Some(sound) => vec![Action::Tell(EngineEvent::Audio(sound))],
                    None => self.session.said(),
                }
            }
            event = next_event(self.reading.as_mut()), if is_reading => self.read(event),
            Some(news) = next(preparing) => return Step::Hear(news),
            due = due(timer) => match due {
                Due::Renewal => return Step::End(SessionEnd::Renewal),
                Due::WarmUp => {
                    self.last_request = Instant::now();
                    let service = self.service.clone();
                    tokio::spawn(async move { warm_up(&service).await });
                    return Step::Do(Vec::new());
                }
                Due::HangUp => self.session.hang_up(),
            },
        };
        self.last_event = Instant::now();
        Step::Do(actions)
    }

    /// Takes in what came of the reply being read.
    fn read(&mut self, event: Option<Event>) -> Vec<Action> {
        match event {
            Some(Ok(event)) => {
                if matches!(event, BetaMessageStreamEvent::MessageStop(_))
                    && let Some(reading) = self.reading.take()
                {
                    reading.leave();
                }
                self.session.written(&event)
            }
            Some(Err(failure)) => {
                tracing::warn!(%failure, "a request failed");
                self.reading = None;
                self.session.failed(&failure)
            }
            None => {
                self.reading = None;
                self.session.failed(&Failure::Passing("the reply ended too early".to_owned()))
            }
        }
    }

    /// Carries out what the session decided. Returns false when the app is gone.
    fn carry_out(
        &mut self,
        actions: Vec<Action>,
        sound: Option<&Sound>,
        on_event: &mut (dyn FnMut(EngineEvent) -> bool + Send),
    ) -> bool {
        let mut actions = VecDeque::from(actions);
        while let Some(action) = actions.pop_front() {
            match (action, sound) {
                (Action::Ask(request), _) => {
                    self.last_request = Instant::now();
                    self.reading = Some(self.service.ask(request));
                }
                (Action::HangUp, _) => self.reading = None,
                (Action::Say { piece, language }, Some(sound)) => {
                    sound.speaker.say(Line { piece, language, style: self.manner.get().voice });
                }
                (Action::FinishSaying, Some(sound)) => sound.speaker.finish(),
                (Action::FinishSaying, None) => actions.extend(self.session.said()),
                (Action::BeSilent, Some(sound)) => sound.speaker.stop(),
                (Action::ForgetSound, Some(sound)) => sound.listener.forget(),
                (Action::Say { .. } | Action::BeSilent | Action::ForgetSound, None) => {}
                (Action::Tell(event), _) => {
                    if !on_event(event) {
                        return false;
                    }
                }
            }
        }
        self.held_up_since = match self.held_up_since {
            Some(since) if self.session.is_held_up() => Some(since),
            _ => self.session.is_held_up().then(Instant::now),
        };
        true
    }

    /// What is due next if nothing happens.
    fn timer(&self) -> Option<Timer> {
        if let Some(since) = self.held_up_since {
            return Some(Timer { at: since + PATIENCE, what: Due::HangUp });
        }
        let kept = self.service.kept();
        let size = self.session.size();
        if size == 0 || self.session.is_busy() {
            return kept.instructions.map(|kept| Timer { at: self.last_request + kept, what: Due::WarmUp });
        }
        let quiet = if size < LONG { kept.conversation } else { Duration::ZERO };
        Some(Timer { at: self.last_event + quiet, what: Due::Renewal })
    }
}

struct Timer {
    at: Instant,
    what: Due,
}

enum Due {
    /// The conversation starts afresh.
    Renewal,
    /// The service is about to forget the instructions.
    WarmUp,
    /// The person has waited long enough for the reply they interrupted.
    HangUp,
}

/// Waits until the timer goes off, or for ever without one.
async fn due(timer: Option<Timer>) -> Due {
    match timer {
        Some(Timer { at, what }) => {
            tokio::time::sleep_until(at).await;
            what
        }
        None => std::future::pending().await,
    }
}

async fn warm_up(service: &Service) {
    if let Err(failure) = service.warm_up().await {
        tracing::warn!(%failure, "could not have the instructions read ahead of time");
    }
}

/// The next message, or never when there is nobody to send one.
async fn next<T>(receiver: Option<&mut UnboundedReceiver<T>>) -> Option<T> {
    match receiver {
        Some(receiver) => receiver.recv().await,
        None => std::future::pending().await,
    }
}

/// The next event of the reply, or never when none is being read.
async fn next_event(reading: Option<&mut Reading>) -> Option<Event> {
    match reading {
        Some(reading) => reading.next().await,
        None => std::future::pending().await,
    }
}

impl From<Failure> for EngineError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::InvalidKey => Self::InvalidKey,
            Failure::SignedOut | Failure::PlanUsedUp | Failure::PlanRefused(_) => Self::Plan(failure),
            failure => Self::Connection(failure.to_string()),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{Access, Engine, Failure, NameNotes, News, Service, ServiceConfig};
    use crate::chatgpt::{Answer, pretend, signed_in};
    use crate::claude;
    use crate::manner::SharedManner;
    use crate::protocol::SessionSettings;
    use crate::realtime::ApiKey;
    use crate::realtime::SessionEnd;
    use crate::reply_mode::{ReplyMode, SharedReplyMode};
    use crate::{EngineError, EngineEvent, EngineInput, Preparation};
    use anthropic::Client;
    use anthropic::transport::mock::{InstantSleep, MockHttpClient};
    use osd_speech::SpeechError;
    use osd_speech::files::Progress;
    use serde_json::{Value, json};
    use tokio::sync::mpsc::unbounded_channel;
    use tokio::sync::watch;

    const BETA: &str = "message-threads-2026-08-12";

    fn message(id: &str, text: &str) -> Value {
        json!({
            "id": id, "type": "message", "role": "assistant", "model": "claude-haiku-5-5",
            "content": [{ "type": "text", "text": text, "citations": null }],
            "stop_reason": "end_turn", "stop_sequence": null, "stop_details": null, "container": null,
            "context_management": null, "diagnostics": null,
            "usage": { "input_tokens": 9, "output_tokens": 3 },
        })
    }

    /// The events a service sends for a reply of one text.
    pub fn stream(id: &str, text: &str) -> Vec<(String, Value)> {
        let mut begun = message(id, text);
        begun["content"] = json!([]);
        begun["stop_reason"] = Value::Null;
        let events = [
            json!({ "type": "message_start", "message": begun }),
            json!({ "type": "content_block_start", "index": 0,
                "content_block": { "type": "text", "text": "", "citations": null } }),
            json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": text } }),
            json!({ "type": "content_block_stop", "index": 0 }),
            json!({ "type": "message_delta", "context_management": null, "usage": { "output_tokens": 3 },
                "delta": { "stop_reason": "end_turn", "stop_sequence": null, "container": null, "stop_details": null } }),
            json!({ "type": "message_stop" }),
        ];
        events
            .into_iter()
            .map(|event| (event["type"].as_str().unwrap_or_default().to_owned(), event))
            .collect()
    }

    async fn engine(mock: &MockHttpClient) -> Result<Engine, EngineError> {
        Ok(engine_with_choice(mock).await?.0)
    }

    /// An engine, and what chooses another model for it.
    async fn engine_with_choice(
        mock: &MockHttpClient,
    ) -> Result<(Engine, watch::Sender<ServiceConfig>), EngineError> {
        let settings = SessionSettings {
            instructions: "Help the person.".to_owned(),
            voice: "F1".to_owned(),
            is_text_only: false,
            tools: Vec::new(),
        };
        let client = Client::builder()
            .api_key("test")
            .http_client(mock.clone())
            .async_sleep(InstantSleep::new())
            .build()
            .expect("a client");
        let reply_mode = SharedReplyMode::default();
        reply_mode.set(ReplyMode::Text);
        let service = claude::Service::with_client(client, "claude-haiku-5-5", "low", &settings);
        let access = Access::AnthropicKey(ApiKey::new("test"));
        let config = ServiceConfig { access, model: "claude-haiku-5-5".to_owned(), effort: "low".to_owned() };
        let (choice, chosen) = watch::channel(config);
        let manner = SharedManner::default();
        let service = Service::Claude(service);
        let names = NameNotes::default();
        let engine = Engine::start_with(service, chosen, settings, reply_mode, manner, names, None);
        Ok((engine.await?, choice))
    }

    /// Types each line once the reply to the one before is over. Returns what the app was told.
    async fn talk(mock: &MockHttpClient, lines: &[&str]) -> Result<Vec<EngineEvent>, EngineError> {
        let (sender, mut inputs) = unbounded_channel();
        let mut lines = lines.iter().map(|line| (*line).to_owned()).collect::<Vec<_>>().into_iter();
        let mut events = Vec::new();
        let mut on_event = |event: EngineEvent| {
            let is_quiet = matches!(event, EngineEvent::Ready | EngineEvent::ResponseDone { .. });
            events.push(event);
            match lines.next_if_quiet(is_quiet) {
                Some(Some(line)) => sender.send(EngineInput::Text(line)).is_ok(),
                Some(None) => false,
                None => true,
            }
        };
        let end = engine(mock).await?.run_session(&mut inputs, &mut on_event).await?;
        assert_eq!(end, SessionEnd::InputsClosed);
        Ok(events)
    }

    /// The next line when it is time for one: `None` when it is not, `Some(None)` after the last.
    trait NextIfQuiet {
        fn next_if_quiet(&mut self, is_quiet: bool) -> Option<Option<String>>;
    }

    impl<T: Iterator<Item = String>> NextIfQuiet for T {
        fn next_if_quiet(&mut self, is_quiet: bool) -> Option<Option<String>> {
            is_quiet.then(|| self.next())
        }
    }

    fn texts(events: &[EngineEvent]) -> Vec<&str> {
        events
            .iter()
            .filter_map(|event| match event {
                EngineEvent::AssistantText(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn the_instructions_go_once_and_then_only_what_is_new() -> Result<(), EngineError> {
        let mock = MockHttpClient::new();
        mock.push_json(200, message("msg_0", "").to_string());
        mock.push_events(stream("msg_1", "Привіт!"));
        mock.push_events(stream("msg_2", "Добре."));
        let events = talk(&mock, &["Привіт", "Як справи?"]).await?;
        assert_eq!(texts(&events), vec!["Привіт!", "Добре."]);

        let requests = mock.requests();
        let bodies: Vec<Value> = requests.iter().map(|request| request.json()).collect();
        assert_eq!(bodies.len(), 3);
        assert_eq!(bodies[0]["max_tokens"], 0, "the instructions are read ahead of time");
        for whole in &bodies[..2] {
            assert_eq!(whole["system"][0]["text"], "Help the person.");
            assert_eq!(whole["system"][0]["cache_control"], json!({ "type": "ephemeral", "ttl": "1h" }));
            assert_eq!(whole["tools"][0]["name"], "act");
            assert_eq!(whole["tools"][0]["eager_input_streaming"], true);
        }
        assert_eq!(bodies[1]["thread"], json!({ "type": "create" }));
        assert_eq!(bodies[2]["thread"], json!({ "type": "continue", "previous_message_id": "msg_1" }));
        assert!(bodies[2].get("system").is_none() && bodies[2].get("tools").is_none());
        assert_eq!(bodies[2]["messages"].as_array().map(Vec::len), Some(1));
        for fixed in ["model", "thinking", "output_config", "cache_control"] {
            assert_eq!(bodies[1][fixed], bodies[2][fixed], "{fixed} must stay the same in a thread");
        }
        assert_eq!(bodies[1]["output_config"]["effort"], "low");
        assert!(requests[2].header("anthropic-beta").is_some_and(|betas| betas.contains(BETA)));
        assert!(requests[0].header("anthropic-beta").is_none());
        Ok(())
    }

    #[tokio::test]
    async fn a_conversation_the_service_forgot_is_sent_again() -> Result<(), EngineError> {
        let mock = MockHttpClient::new();
        mock.push_json(200, message("msg_0", "").to_string());
        mock.push_events(stream("msg_1", "Привіт!"));
        let lost = json!({ "type": "error", "error": { "type": "not_found_error", "message": "gone",
            "details": { "error_code": "thread_not_found" } } });
        mock.push_json(404, lost.to_string());
        mock.push_events(stream("msg_2", "Добре."));
        let events = talk(&mock, &["Привіт", "Як справи?"]).await?;
        assert_eq!(texts(&events), vec!["Привіт!", "Добре."]);
        assert!(!events.iter().any(|event| matches!(event, EngineEvent::Error(_))));
        let last = mock.last_request().json();
        assert_eq!(last["thread"], json!({ "type": "create" }));
        assert_eq!(last["messages"].as_array().map(Vec::len), Some(3));
        assert!(last.get("system").is_some());
        Ok(())
    }

    #[tokio::test]
    async fn typed_words_are_answered_before_the_sound_is_ready_and_without_it_the_session_ends()
    -> Result<(), EngineError> {
        let mock = MockHttpClient::new();
        mock.push_json(200, message("msg_0", "").to_string());
        mock.push_events(stream("msg_1", "Привіт!"));
        let mut engine = engine(&mock).await?;
        let (sender, news) = unbounded_channel();
        engine.preparing = Some(news);
        let halfway = Preparation::Fetching(Progress { done: 1, total: 2 });
        sender.send(News::Stage(halfway)).expect("the engine listens");
        let (inputs, mut incoming) = unbounded_channel();
        let mut events = Vec::new();
        let mut on_event = |event: EngineEvent| {
            events.push(event.clone());
            match event {
                EngineEvent::Ready => inputs.send(EngineInput::Text("Привіт".to_owned())).is_ok(),
                EngineEvent::ResponseDone { .. } => {
                    let failure = SpeechError::Fetching("no network".to_owned());
                    sender.send(News::Prepared(Err(failure))).is_ok()
                }
                _ => true,
            }
        };
        let end = engine.run_session(&mut incoming, &mut on_event).await;
        assert!(matches!(&end, Err(EngineError::Speech(reason)) if reason.contains("no network")), "{end:?}");
        assert!(events.contains(&EngineEvent::Preparing(halfway)));
        assert!(events.contains(&EngineEvent::AssistantText("Привіт!".to_owned())), "{events:?}");
        Ok(())
    }

    #[tokio::test]
    async fn starting_over_leaves_the_conversation_behind() -> Result<(), EngineError> {
        let mock = MockHttpClient::new();
        mock.push_json(200, message("msg_0", "").to_string());
        mock.push_events(stream("msg_1", "Привіт!"));
        // The instructions are read anew while the next conversation begins.
        mock.push_json(200, message("msg_0", "").to_string());
        mock.push_events(stream("msg_2", "Добре."));
        let (sender, mut inputs) = unbounded_channel();
        let mut engine = engine(&mock).await?;
        for (line, end) in [("Привіт", SessionEnd::Renewal), ("Як справи?", SessionEnd::InputsClosed)]
        {
            let mut on_event = |event: EngineEvent| match event {
                EngineEvent::Ready => sender.send(EngineInput::Text(line.to_owned())).is_ok(),
                EngineEvent::ResponseDone { .. } if end == SessionEnd::Renewal => {
                    sender.send(EngineInput::StartOver).is_ok()
                }
                EngineEvent::ResponseDone { .. } => false,
                _ => true,
            };
            assert_eq!(engine.run_session(&mut inputs, &mut on_event).await?, end);
        }
        let last = mock.requests().iter().map(|request| request.json()).rfind(|body| body["max_tokens"] != 0);
        let last = last.expect("a request");
        assert_eq!(last["thread"], json!({ "type": "create" }));
        assert!(!last["messages"].to_string().contains("Привіт"), "{}", last["messages"]);
        Ok(())
    }

    /// A model of a ChatGPT plan whose service treats each request as `answer` says.
    async fn plan_model(answer: impl Fn(usize) -> Answer + Send + Sync + 'static) -> ServiceConfig {
        let (site, _) = pretend(&["token_1"], move |count, _| answer(count)).await;
        let access = Access::ChatGptPlan(signed_in(site, 3600).0);
        ServiceConfig { access, model: "gpt-6-luna".to_owned(), effort: "low".to_owned() }
    }

    #[tokio::test]
    async fn another_model_answers_once_it_was_chosen() -> Result<(), EngineError> {
        let mock = MockHttpClient::new();
        mock.push_json(200, message("msg_0", "").to_string());
        mock.push_events(stream("msg_1", "Я Claude."));
        let (mut engine, choice) = engine_with_choice(&mock).await?;
        let (sender, mut inputs) = unbounded_channel();
        let other = plan_model(|_| Answer::Text("Я GPT.")).await;
        let mut events = Vec::new();
        for end in [SessionEnd::Renewal, SessionEnd::InputsClosed] {
            let mut on_event = |event: EngineEvent| {
                events.push(event.clone());
                match event {
                    EngineEvent::Ready => sender.send(EngineInput::Text("Хто ти?".to_owned())).is_ok(),
                    EngineEvent::ResponseDone { .. } if end == SessionEnd::Renewal => {
                        choice.send(other.clone()).is_ok()
                    }
                    EngineEvent::ResponseDone { .. } => false,
                    _ => true,
                }
            };
            assert_eq!(engine.run_session(&mut inputs, &mut on_event).await?, end);
        }
        assert_eq!(texts(&events), vec!["Я Claude.", "Я GPT."]);
        assert!(events.contains(&EngineEvent::Switched("gpt-6-luna".to_owned())));
        Ok(())
    }

    #[tokio::test]
    async fn a_chosen_model_that_cannot_answer_leaves_the_one_before() -> Result<(), EngineError> {
        let mock = MockHttpClient::new();
        mock.push_json(200, message("msg_0", "").to_string());
        mock.push_events(stream("msg_1", "Я Claude."));
        let (mut engine, choice) = engine_with_choice(&mock).await?;
        let used_up = plan_model(|_| Answer::Error("subscription_sharing_usage_limit_exceeded")).await;
        let (sender, mut inputs) = unbounded_channel();
        let mut events = Vec::new();
        let mut on_event = |event: EngineEvent| {
            events.push(event.clone());
            match event {
                EngineEvent::Ready => choice.send(used_up.clone()).is_ok(),
                EngineEvent::NotSwitched { .. } => {
                    sender.send(EngineInput::Text("Хто ти?".to_owned())).is_ok()
                }
                event => !matches!(event, EngineEvent::ResponseDone { .. }),
            }
        };
        assert_eq!(engine.run_session(&mut inputs, &mut on_event).await?, SessionEnd::InputsClosed);
        let refused =
            EngineEvent::NotSwitched { model: "gpt-6-luna".to_owned(), failure: Failure::PlanUsedUp };
        assert!(events.contains(&refused), "{events:?}");
        assert_eq!(texts(&events), vec!["Я Claude."]);
        Ok(())
    }

    #[tokio::test]
    async fn an_account_without_threads_is_served_without_them() -> Result<(), EngineError> {
        let mock = MockHttpClient::new();
        mock.push_json(200, message("msg_0", "").to_string());
        let refused = json!({ "type": "error", "error": { "type": "invalid_request_error",
            "message": "Unexpected value(s) `message-threads-2026-08-12` for the `anthropic-beta` header" } });
        mock.push_json(400, refused.to_string());
        mock.push_events(stream("msg_1", "Привіт!"));
        mock.push_events(stream("msg_2", "Добре."));
        let events = talk(&mock, &["Привіт", "Як справи?"]).await?;
        assert_eq!(texts(&events), vec!["Привіт!", "Добре."]);
        let last = mock.last_request();
        assert!(last.json().get("thread").is_none() && last.header("anthropic-beta").is_none());
        assert_eq!(last.json()["messages"].as_array().map(Vec::len), Some(3));
        Ok(())
    }

    #[tokio::test]
    async fn a_refused_key_is_reported_before_the_first_session() {
        let mock = MockHttpClient::new();
        let refused = json!({ "type": "error", "error": { "type": "authentication_error", "message": "invalid x-api-key" } });
        mock.push_json(401, refused.to_string());
        let result = talk(&mock, &[]).await;
        assert!(matches!(result, Err(EngineError::InvalidKey)));
    }
}
