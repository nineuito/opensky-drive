//! The engine: a model that listens, looks at pictures of the screen, speaks, and issues
//! command-language lines.
//!
//! [`local::Engine`] answers with Claude or with a model of the person's ChatGPT plan; hearing and
//! speaking happen on this Mac.
//! [`realtime::run`] connects to the OpenAI Realtime API over a WebSocket instead;
//! [`session::Session`] holds its protocol logic with no I/O, so it is tested directly.

pub mod chatgpt;
pub mod claude;
pub mod cost;
pub mod instructions;
pub mod key_check;
pub mod line_stream;
pub mod local;
pub mod locate;
pub mod manner;
pub mod protocol;
pub mod provider;
pub mod realtime;
pub mod reply_mode;
pub mod session;
pub mod task;
pub mod task_desk;
pub mod task_hud;
pub mod tutor_mode;
pub mod update;
pub mod wake;
pub mod wake_cache;
pub mod wake_gate;

/// Samples per second of all audio exchanged with the engine: mono, signed 16-bit.
pub const SAMPLE_RATE: u32 = 24_000;

pub use osd_command::MAIN_DISPLAY;

/// A picture of a display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayPicture {
    /// The display's number: [`MAIN_DISPLAY`] or, for others, from 2 on.
    pub number: u32,
    /// What the model is told of the display, such as its name and the size of the picture.
    /// Empty when there is only one: that is the one the instructions speak of.
    pub about: String,
    /// The picture as JPEG bytes.
    pub jpeg: Vec<u8>,
}

impl DisplayPicture {
    /// What the model is told before it gets the picture, unless it is of the only display. The
    /// one the person works on `is_in_use`: positions that name no display are in its picture.
    fn label(&self, is_in_use: bool) -> Option<String> {
        let Self { number, about, .. } = self;
        let positions = if is_in_use {
            "Positions are in this picture unless you name another display".to_owned()
        } else {
            format!("Positions in it come after a line `on display {number}`")
        };
        (!about.is_empty()).then(|| format!("Display {number} as it is now, {about}. {positions}:"))
    }
}

/// The picture of the only display, as JPEG bytes.
impl From<Vec<u8>> for DisplayPicture {
    fn from(jpeg: Vec<u8>) -> Self {
        Self { number: MAIN_DISPLAY, about: String::new(), jpeg }
    }
}

/// Something the app sends to the engine.
#[derive(Debug, Clone, PartialEq)]
pub enum EngineInput {
    /// Microphone audio at [`SAMPLE_RATE`].
    Audio(Vec<i16>),
    /// A fresh picture of the display the person works on.
    Picture(DisplayPicture),
    /// A fresh picture of another display. It is sent ahead of [`Self::Picture`], and only when
    /// the display changed.
    OtherDisplay(DisplayPicture),
    /// What there is to know at the person's next request, such as the time. Like a picture it
    /// takes the place of an earlier one the model has not got yet, and asks for nothing.
    Now(String),
    /// The outcome of one batch of commands, with a picture taken afterwards.
    CallResult {
        /// The call this answers.
        call_id: String,
        /// What happened, in plain text for the model.
        report: String,
        /// The screen after the commands ran. With several displays their pictures are sent
        /// ahead of the result instead, as [`Self::OtherDisplay`] and [`Self::Picture`].
        picture: Option<Vec<u8>>,
        /// An enlarged picture of one area, when the batch asked for one.
        zoom: Option<Vec<u8>>,
        /// Whether the model should reply now. False when the person interrupted and is
        /// already speaking, so their words decide what happens next.
        should_reply: bool,
    },
    /// Typed text from the person, used instead of speech.
    Text(String),
    /// Background for the model, such as what was said before a reconnect. No reply is
    /// requested.
    Context(String),
    /// Stop whatever the model is currently saying or doing.
    Cancel,
    /// As [`EngineInput::Cancel`], for words said over the assistant. A reply to them that is on
    /// its way already stays, and waits for [`EngineInput::Reply`].
    Yield,
    /// The person said something: ask the model to reply, also right after a
    /// [`EngineInput::Cancel`].
    Reply,
    /// Remove a piece of microphone audio from the conversation, because it was only noise.
    Discard(String),
    /// A reminder from the app about the running task, sent as a system message, with a
    /// reply asked for. Unlike [`EngineInput::Reply`] it does not answer any sound heard.
    Remind(String),
    /// News for the person about their task (stopped, paused), sent as a system message,
    /// with a reply asked for that survives the cancel of the reply it stopped: the
    /// person's own command is what it answers.
    Announce(String),
    /// Say this to the person, word for word, in place of whatever is going on. The model is not
    /// asked.
    Say(String),
    /// Words the person said, given as text because they were heard before the microphone
    /// went to the model. No reply is requested: that comes when they stop speaking.
    Words(String),
    /// Forget microphone audio sent but not yet taken into the conversation, because the
    /// assistant went to sleep in the middle of it.
    ClearAudio,
    /// Begin a new conversation, which knows nothing of this one.
    StartOver,
}

/// How far this Mac is from hearing the person and speaking to them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Preparation {
    /// Its models are being fetched.
    Fetching(osd_speech::files::Progress),
    /// They are being loaded.
    Loading,
    /// It hears and speaks, as far as the session has sound at all.
    #[default]
    Done,
}

/// Something the engine tells the app.
#[derive(Debug, Clone, PartialEq)]
pub enum EngineEvent {
    /// The session is configured and ready for audio.
    Ready,
    /// This Mac got closer to hearing the person and speaking to them. Until it is done the
    /// session goes on without sound.
    Preparing(Preparation),
    /// Speech detection heard a sound. It may be the person speaking or just noise.
    SpeechStarted,
    /// The sound ended. No reply is started for it: the app asks with
    /// [`EngineInput::Reply`] or drops it with [`EngineInput::Discard`].
    SpeechStopped {
        /// The conversation item the sound was stored as.
        item_id: String,
    },
    /// Speech from the model at [`SAMPLE_RATE`].
    Audio(Vec<i16>),
    /// A piece of what the model is saying, as text.
    AssistantText(String),
    /// What the person said up to a pause, while they may still go on.
    Hearing(String),
    /// What the person said, as text.
    UserText {
        /// The conversation item the words belong to.
        item_id: String,
        /// The words; empty when nothing could be made out.
        text: String,
    },
    /// One complete command-language line, to execute now. A call made while the person works on
    /// another display than the main one begins with a line that says so, `on display 2`.
    CommandLine {
        /// The call the line belongs to.
        call_id: String,
        /// The line, without its line ending.
        line: String,
    },
    /// The model called `plan`, `step` or `finish`; answer with
    /// [`EngineInput::CallResult`].
    TaskCall {
        /// The call to answer.
        call_id: String,
        /// Which of the task functions.
        name: String,
        /// The call's JSON arguments, or `None` when they were longer than
        /// [`task_desk::MAX_ARGUMENTS`] bytes.
        arguments: Option<String>,
    },
    /// The model finished sending a batch of commands and is waiting for its result.
    CallFinished {
        /// The call that finished.
        call_id: String,
        /// False when the batch's text was cut off or malformed, so lines after the last
        /// [`EngineEvent::CommandLine`] were lost.
        is_complete: bool,
    },
    /// A batch was cut off before it was complete, because its reply was cancelled. No result
    /// is expected; held input should be released.
    CallAborted {
        /// The call that was cut off.
        call_id: String,
    },
    /// The model started a reply.
    ResponseStarted {
        /// True when the reply was requested before the person interrupted and is being
        /// cancelled straight away; whatever it still sends must be ignored.
        is_cancelled: bool,
    },
    /// The model finished a reply. `status` is `completed`, `cancelled`, `failed` or `incomplete`.
    ResponseDone {
        /// How the reply ended.
        status: String,
        /// True when another reply has already been requested, so the model is not idle.
        is_followup_requested: bool,
    },
    /// The service reported a problem. The session continues.
    Error(String),
    /// The model called a tool an added app offers (see `SessionSettings::tools`). Answer
    /// with [`EngineInput::CallResult`] for `call_id`.
    ToolCall {
        /// The call's id.
        call_id: String,
        /// The tool's name, as offered.
        name: String,
        /// Its arguments, a JSON text as the model wrote it.
        arguments: String,
    },
    /// The tokens a reply used, just before its [`EngineEvent::ResponseDone`].
    Usage(protocol::Usage),
    /// The tokens the transcription of the person's words used, just after their
    /// [`EngineEvent::UserText`].
    TranscriptionUsage(protocol::TranscriptionUsage),
    /// The model with this name, chosen meanwhile, answers from the next session on, which begins
    /// now.
    Switched(String),
    /// The model chosen meanwhile cannot answer. The one before it goes on.
    NotSwitched {
        /// The name of the one that cannot.
        model: String,
        /// Why not.
        failure: local::Failure,
    },
    /// The model lets nobody in any more, so what the person asked stays without an answer. They
    /// were told why.
    ShutOut(local::Failure),
}

/// Why a session ended abnormally.
#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    /// The API key was refused, or contains characters that cannot be sent in a header.
    #[error("The API key was not accepted.")]
    InvalidKey,
    /// The person's ChatGPT plan cannot be used, at least for now.
    #[error(transparent)]
    Plan(local::Failure),
    /// The connection could not be opened or broke.
    #[error("Connection to the service failed: {0}")]
    Connection(String),
    /// A model that hears or speaks on this Mac could not be loaded.
    #[error("Speech could not start: {0}")]
    Speech(String),
}
