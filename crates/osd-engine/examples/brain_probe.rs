//! Times the replies of a model to a few requests and shows what it writes and does.
//! Nothing is carried out: every call is reported as done.
//!
//! Usage: `ANTHROPIC_API_KEY=... cargo run --release --example brain_probe -- "REQUEST" "REQUEST"`.
//! `OSD_PROBE_MODEL` and `OSD_PROBE_EFFORT` name the model and its effort (a model such as
//! `openai/gpt-6.1-terra` is asked with the key in `OPENAI_API_KEY`), and
//! `OSD_PROBE_PICTURE` a JPEG of a screen, 1280 pixels wide, to show with each request.
//! `OSD_PROBE_CHATGPT`, the file in which the app keeps the sign-in to ChatGPT, asks a model of
//! that plan instead of one that is paid for with the key.
//! With `OSD_PROBE_SPEECH`, the folder of the speech models, the requests are said and heard and
//! the replies spoken, and the times count from the last sound of the request.

use osd_engine::chatgpt::Account;
use osd_engine::cost::{Meter, Usage};
use osd_engine::local::{Access, Engine, NameNotes, STANDARD_VOICE, ServiceConfig, instructions};
use osd_engine::manner::SharedManner;
use osd_engine::protocol::SessionSettings;
use osd_engine::provider::BY_KEY;
use osd_engine::realtime::ApiKey;
use osd_engine::reply_mode::{ReplyMode, SharedReplyMode};
use osd_engine::{EngineEvent, EngineInput, Preparation};
use osd_speech::files;
use osd_speech::language::Language;
use osd_speech::resample::Downsampler;
use osd_speech::speaker::PLAYBACK_RATE;
use osd_speech::voice::{SAMPLE_RATE, Voice};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::watch;

/// How much sound a microphone hands over at a time.
const CHUNK_TIME: Duration = Duration::from_millis(20);
/// Samples quieter than this at the end of a request are not speech.
const QUIET: u16 = 600;

/// A request as it is put to the engine.
enum Request {
    Typed(String),
    Said { text: String, sound: Vec<i16> },
}

/// What the probe keeps track of while the replies come.
struct Probe {
    requests: std::vec::IntoIter<Request>,
    picture: Option<Vec<u8>>,
    inputs: UnboundedSender<EngineInput>,
    microphone: UnboundedSender<Vec<i16>>,
    /// When the request was put, or its last sound was heard.
    asked: Arc<Mutex<Instant>>,
    /// The person cannot be heard yet.
    is_preparing: bool,
    has_answered: bool,
    has_sounded: bool,
    model: String,
    meter: Meter,
}

impl Probe {
    /// Returns false when there is nothing left to ask.
    fn follow(&mut self, event: EngineEvent) -> bool {
        let after = self.asked.lock().unwrap_or_else(PoisonError::into_inner).elapsed().as_millis();
        match event {
            EngineEvent::Ready if !self.is_preparing => return self.ask_next(),
            EngineEvent::Preparing(stage) => {
                self.is_preparing = stage != Preparation::Done;
                eprintln!("{stage:?}");
                return self.is_preparing || self.ask_next();
            }
            EngineEvent::SpeechStarted => self.show_screen(),
            EngineEvent::UserText { text, .. } => {
                eprintln!("  {after} ms: heard: {text}");
                self.send(EngineInput::Reply);
            }
            EngineEvent::Audio(_) if !std::mem::replace(&mut self.has_sounded, true) => {
                eprintln!("\n  {after} ms: the first sound");
            }
            EngineEvent::AssistantText(text) => {
                if !std::mem::replace(&mut self.has_answered, true) {
                    eprint!("  {after} ms: ");
                }
                eprint!("{text}");
            }
            EngineEvent::CommandLine { line, .. } => {
                self.has_answered = true;
                eprintln!("\n  {after} ms: {line}");
            }
            EngineEvent::CallFinished { call_id, .. } => self.report(call_id),
            EngineEvent::TaskCall { call_id, name, arguments } => {
                eprintln!("\n  {after} ms: {name} {}", arguments.unwrap_or_default());
                self.report(call_id);
            }
            EngineEvent::ToolCall { call_id, name, arguments } => {
                eprintln!("\n  {after} ms: {name} {arguments}");
                self.report(call_id);
            }
            EngineEvent::Usage(usage) => {
                let details = usage.details;
                eprintln!(
                    "\n  {after} ms: the end; read {} (cached {}, newly kept {} for minutes and {} for an hour), wrote {}",
                    usage.input,
                    details.cached_text_in,
                    details.kept_for_minutes_in,
                    details.kept_for_an_hour_in,
                    usage.output
                );
                self.meter.add(&self.model, &Usage::Reply(usage));
            }
            EngineEvent::Error(message) => eprintln!("\n  {after} ms: failed: {message}"),
            EngineEvent::ResponseDone { is_followup_requested: false, .. } => return self.ask_next(),
            _ => {}
        }
        true
    }

    fn ask_next(&mut self) -> bool {
        let Some(request) = self.requests.next() else { return false };
        self.has_answered = false;
        self.has_sounded = false;
        match request {
            Request::Typed(text) => {
                eprintln!("\n> {text}");
                self.show_screen();
                *self.asked.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
                self.send(EngineInput::Text(text));
            }
            Request::Said { text, sound } => {
                eprintln!("\n> {text}");
                // The microphone listens for as long as the probe runs.
                let _ = self.microphone.send(sound);
            }
        }
        true
    }

    fn show_screen(&self) {
        if let Some(picture) = self.picture.clone() {
            self.send(EngineInput::Picture(picture.into()));
        }
    }

    fn report(&self, call_id: String) {
        self.send(EngineInput::CallResult {
            call_id,
            report: "Done.".to_owned(),
            picture: self.picture.clone(),
            zoom: None,
            should_reply: true,
        });
    }

    fn send(&self, input: EngineInput) {
        // The engine reads until the probe says there is nothing left.
        let _ = self.inputs.send(input);
    }
}

/// The request as sound from a microphone, said by a voice other than the assistant's.
fn said(folder: &Path, texts: Vec<String>) -> Result<Vec<Request>, Box<dyn std::error::Error>> {
    let voice = Voice::load(&folder.join(files::VOICE), "M1")?;
    let say = |text: String| {
        let sound = voice.speak(&text, Language::of(&text, Language::default()))?;
        let mut sound: Vec<i16> = Downsampler::new(SAMPLE_RATE, PLAYBACK_RATE)
            .process(&sound)
            .iter()
            .map(|sample| (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16)
            .collect();
        let end = sound.iter().rposition(|sample| sample.unsigned_abs() > QUIET).map_or(0, |last| last + 1);
        sound.truncate(end);
        Ok(Request::Said { text, sound })
    };
    texts.into_iter().map(say).collect()
}

/// Stands in for the microphone: hands over what is to be said at the pace of speech, and
/// silence the rest of the time.
async fn listen(
    mut to_say: UnboundedReceiver<Vec<i16>>,
    inputs: UnboundedSender<EngineInput>,
    asked: Arc<Mutex<Instant>>,
) {
    let chunk = PLAYBACK_RATE * CHUNK_TIME.as_millis() as usize / 1000;
    let mut next = tokio::time::interval(CHUNK_TIME);
    let mut saying = Vec::new().into_iter();
    loop {
        next.tick().await;
        if let Ok(sound) = to_say.try_recv() {
            saying = sound.into_iter();
        }
        let mut sound: Vec<i16> = saying.by_ref().take(chunk).collect();
        if !sound.is_empty() {
            *asked.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
        }
        sound.resize(chunk, 0);
        if inputs.send(EngineInput::Audio(sound)).is_err() {
            return;
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let setting = |name: &str, usual: &str| std::env::var(name).unwrap_or_else(|_| usual.to_owned());
    let model = setting("OSD_PROBE_MODEL", "claude-haiku-5-5");
    let config = ServiceConfig {
        access: match std::env::var_os("OSD_PROBE_CHATGPT").map(PathBuf::from) {
            Some(file) => {
                let kept = std::fs::read_to_string(&file)?;
                Access::ChatGptPlan(Account::new(Some(&kept), move |text| std::fs::write(&file, text)))
            }
            None if model.starts_with(BY_KEY) => {
                Access::OpenAiKey(ApiKey::new(&std::env::var("OPENAI_API_KEY")?))
            }
            None => Access::AnthropicKey(ApiKey::new(&std::env::var("ANTHROPIC_API_KEY")?)),
        },
        model,
        effort: setting("OSD_PROBE_EFFORT", "low"),
    };
    let speech = std::env::var_os("OSD_PROBE_SPEECH").map(PathBuf::from);
    let settings = SessionSettings {
        instructions: instructions::build(1280, 831),
        voice: STANDARD_VOICE.to_owned(),
        tools: Vec::new(),
        is_text_only: speech.is_none(),
    };
    let reply_mode = SharedReplyMode::default();
    reply_mode.set(if speech.is_some() { ReplyMode::Voice } else { ReplyMode::Text });
    let picture = std::env::var("OSD_PROBE_PICTURE").ok().map(std::fs::read).transpose()?;
    let texts: Vec<String> = std::env::args().skip(1).collect();
    let requests = match &speech {
        Some(folder) => said(folder, texts)?,
        None => texts.into_iter().map(Request::Typed).collect(),
    };

    let model = config.model.clone();
    let started = Instant::now();
    let (_choice, chosen) = watch::channel(config);
    let (manner, names) = (SharedManner::default(), NameNotes::default());
    let mut engine = Engine::start(chosen, settings, reply_mode, manner, names, speech.as_deref()).await?;
    eprintln!("ready after {} ms", started.elapsed().as_millis());
    let (inputs, mut incoming) = unbounded_channel();
    let (microphone, to_say) = unbounded_channel();
    let asked = Arc::new(Mutex::new(Instant::now()));
    if speech.is_some() {
        tokio::spawn(listen(to_say, inputs.clone(), Arc::clone(&asked)));
    }
    let mut probe = Probe {
        requests: requests.into_iter(),
        picture,
        inputs,
        microphone,
        asked,
        is_preparing: speech.is_some(),
        has_answered: false,
        has_sounded: false,
        model,
        meter: Meter::default(),
    };
    engine.run_session(&mut incoming, &mut |event| probe.follow(event)).await?;
    eprintln!("\n{:?}", probe.meter.summary());
    Ok(())
}
