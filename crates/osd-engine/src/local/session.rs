//! The session's logic, with no I/O: what to do about each input from the app, each piece of
//! speech, each event of the model's reply and the voice that says it.

use super::NameNotes;
use super::conversation::{CallReport, Conversation, Request};
use super::phrases;
use super::service::Failure;
use crate::instructions::TOOL_NAME;
use crate::line_stream::LineStream;
use crate::manner::{Manner, SharedManner};
use crate::protocol::{SessionSettings, Usage, UsageDetails};
use crate::reply_mode::{ReplyMode, SharedReplyMode};
use crate::task_desk;
use crate::{EngineEvent, EngineInput};
use anthropic::streaming::BetaMessageAccumulator;
use anthropic::types::beta::messages::{
    BetaContentBlock, BetaContentBlockDelta, BetaContentBlockStartEventContentBlock, BetaMessage,
    BetaMessageStreamEvent, BetaStopReason, BetaUsage,
};
use osd_speech::language::{Impression, Language};
use osd_speech::listener::Heard;
use osd_speech::pieces::PieceStream;
use std::collections::{HashMap, HashSet};

/// The key the arguments of a call are under when they are not valid JSON.
const INVALID_JSON: &str = "INVALID_JSON";
/// How often a request that failed for a passing reason is made again.
const RETRIES: u32 = 2;
/// The longest conversation, in tokens, that is gone on with as it is. Past 100 000 tokens
/// the price is five times as high.
const LONGEST: u64 = 80_000;

/// What the model is told about a reply the person did not let it finish.
const INTERRUPTED: &str = "The person interrupted you: they may not have heard all of your last reply.";
/// What it is told after the connection broke in the middle of its reply.
const BROKEN_OFF: &str = "The connection broke in the middle of your last reply. Go on from there.";
/// The report of a call that was cut off by the interruption.
const CALL_CUT_OFF: &str = "Stopped: the person interrupted. Some of its commands may have run.";
/// The report of a call whose arguments were not written to the end.
const CALL_BROKEN_OFF: &str = "Stopped halfway: the call was not written to its end.";
/// The report of a call to a tool that does not exist, or with arguments that cannot be read.
const CALL_NOT_POSSIBLE: &str = "Not done: there is no such tool, or its arguments are not valid JSON.";
/// The report of a call the person did not wait for.
const STILL_RUNNING: &str = "Still running. Its result will follow.";

/// What to do next.
#[derive(Debug, Clone)]
pub enum Action {
    /// Send this to the model and read its reply.
    Ask(Request),
    /// Stop reading the reply.
    HangUp,
    /// Say this after what is being said.
    Say {
        /// One piece of the reply.
        piece: String,
        /// The language it is written in.
        language: Language,
    },
    /// Nothing more of this reply is to be said.
    FinishSaying,
    /// Drop everything not said yet.
    BeSilent,
    /// Drop the sound heard so far.
    ForgetSound,
    /// Something for the app.
    Tell(EngineEvent),
}

/// A call whose arguments are still being written.
#[derive(Debug)]
struct OpenCall {
    call_id: String,
    name: String,
    /// The command lines of an `act` call.
    lines: LineStream,
}

/// A call handed to the app whose result has not come back.
#[derive(Debug)]
struct AwaitedCall {
    name: String,
    /// The person interrupted since: the answer to them does not wait for it.
    is_abandoned: bool,
}

/// The reply being written.
#[derive(Debug, Default)]
struct Reply {
    so_far: BetaMessageAccumulator,
    is_spoken: bool,
    /// Text without a single letter so far. A reply of only dots means silence.
    wordless: String,
    has_words: bool,
    pieces: PieceStream,
    /// The language a piece is read in when its words do not tell.
    language: Language,
    /// The voice was given something to say.
    has_said: bool,
    /// The app was given something to do.
    has_acted: bool,
    open_calls: HashMap<i64, OpenCall>,
    /// Calls the app was given to carry out.
    handed_over: HashSet<String>,
}

/// A reply asked for at a pause, before it is known whether the person is done. Nothing of it
/// is said or done until they are.
#[derive(Debug)]
struct Ahead {
    /// The id its words are in the conversation under.
    item_id: String,
    words: String,
    /// The person said nothing more. What is missing is the app's word that they get a reply.
    is_final: bool,
    /// What was written so far.
    events: Vec<BetaMessageStreamEvent>,
}

/// The state of one conversation with the model.
#[derive(Debug)]
pub struct Session {
    settings: SessionSettings,
    /// Whether replies are spoken or written; read when each begins.
    reply_mode: SharedReplyMode,
    /// The language and the voice of the replies.
    manner: SharedManner,
    /// The manner the model knows of.
    told: Option<Manner>,
    /// Which language the person speaks.
    impression: Impression,
    /// Explains the names in what they say.
    names: NameNotes,
    conversation: Conversation,
    /// A request was sent and its reply has not begun.
    is_asked: bool,
    ahead: Option<Ahead>,
    /// What the person said up to the pause they are making.
    pause: Option<String>,
    writing: Option<Reply>,
    /// How the last reply ended, while the voice is still at it.
    saying: Option<&'static str>,
    /// The person interrupted: what is still written is read only so that the service's copy
    /// of the conversation stays whole.
    is_unwanted: bool,
    awaited: HashMap<String, AwaitedCall>,
    /// Calls the model was told are still running, and the tools they are for.
    running: HashMap<String, String>,
    /// A reply was asked for while one could not begin.
    is_reply_owed: bool,
    /// A sound was heard and the app has not yet said whether it gets a reply.
    is_sound_unanswered: bool,
    /// How many pieces of speech were heard.
    heard: u64,
    /// How many requests in a row failed.
    failures: u32,
    /// The size of the conversation at the last reply, in tokens.
    size: u64,
}

impl Session {
    /// Starts a conversation whose replies are spoken or written as `reply_mode` says when
    /// each begins, in the language and the voice of `manner`. Text-only settings always give
    /// text. The model is told what `names` finds in the person's words.
    pub fn new(
        settings: SessionSettings,
        reply_mode: SharedReplyMode,
        manner: SharedManner,
        names: NameNotes,
    ) -> Self {
        let impression = Impression::of(manner.get().spoken);
        Self {
            settings,
            reply_mode,
            manner,
            told: None,
            impression,
            names,
            conversation: Conversation::default(),
            is_asked: false,
            ahead: None,
            pause: None,
            writing: None,
            saying: None,
            is_unwanted: false,
            awaited: HashMap::new(),
            running: HashMap::new(),
            is_reply_owed: false,
            is_sound_unanswered: false,
            heard: 0,
            failures: 0,
            size: 0,
        }
    }

    /// True while the model is replying or about to, or its commands are being carried out. A
    /// session should not be ended while this holds.
    pub fn is_busy(&self) -> bool {
        self.is_asked
            || self.writing.is_some()
            || self.saying.is_some()
            || self.is_reply_owed
            || self.is_sound_unanswered
            || !self.awaited.is_empty()
            || !self.running.is_empty()
    }

    /// True when the next event of the reply may be read. The next reply is asked for while
    /// the voice is still at the last one, but begins after it.
    pub fn is_reading(&self) -> bool {
        self.saying.is_none()
    }

    /// True while the person waits for the end of a reply they interrupted.
    pub fn is_held_up(&self) -> bool {
        self.is_unwanted && self.is_reply_owed
    }

    /// The size of the conversation at the last reply, in tokens.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// Takes in what the listener heard.
    pub fn heard(&mut self, heard: Heard) -> Vec<Action> {
        match heard {
            Heard::Started => {
                self.is_sound_unanswered = true;
                vec![Action::Tell(EngineEvent::SpeechStarted)]
            }
            Heard::Paused { words } => {
                let told = Action::Tell(EngineEvent::Hearing(words.clone()));
                self.pause = Some(words);
                std::iter::once(told).chain(self.ask_ahead()).collect()
            }
            Heard::Resumed => {
                self.pause = None;
                self.take_back()
            }
            Heard::Ended { words } => {
                self.pause = None;
                let item_id = self.next_item_id();
                self.heard += 1;
                let mut actions = Vec::new();
                match &mut self.ahead {
                    Some(ahead) if ahead.words == words => ahead.is_final = true,
                    _ => {
                        actions = self.take_back();
                        self.take_in(item_id.clone(), words.clone());
                    }
                }
                actions.push(Action::Tell(EngineEvent::SpeechStopped { item_id: item_id.clone() }));
                actions.push(Action::Tell(EngineEvent::UserText { item_id, text: words }));
                actions
            }
        }
    }

    /// The id of the speech being heard.
    fn next_item_id(&self) -> String {
        format!("speech_{}", self.heard + 1)
    }

    /// Asks for the reply to what was said up to this pause, so that it is there when the
    /// person turns out to be done. Waits for the picture of the screen they speak about.
    fn ask_ahead(&mut self) -> Vec<Action> {
        let is_free = !self.is_asked
            && !self.is_reply_owed
            && self.writing.is_none()
            && self.saying.is_none()
            && self.awaited.is_empty()
            && self.conversation.has_new_picture();
        let Some(words) = self.pause.take_if(|_| is_free) else { return Vec::new() };
        let item_id = self.next_item_id();
        self.take_in(item_id.clone(), words.clone());
        self.ahead = Some(Ahead { item_id, words, is_final: false, events: Vec::new() });
        self.ask()
    }

    /// Takes in what the person said.
    fn take_in(&mut self, item_id: String, words: String) {
        self.take_in_language(&words);
        let note = self.names.about(&words);
        self.conversation.hear(item_id.clone(), words);
        if let Some(note) = note {
            self.conversation.note_about(item_id, note);
        }
    }

    /// Takes in what the person wrote.
    fn take_in_written(&mut self, text: String) {
        self.take_in_language(&text);
        let note = self.names.about(&text);
        self.conversation.read(text);
        if let Some(note) = note {
            self.conversation.note(note);
        }
    }

    /// Works out which language the person speaks from `words`, before those go to the model, and
    /// has it know how to answer if that is new to it.
    fn take_in_language(&mut self, words: &str) {
        if words.is_empty() {
            return;
        }
        self.manner.hear(self.impression.take_in(words));
        let manner = self.manner.get();
        if let Some(note) = manner.note(self.told.as_ref()) {
            self.conversation.note(note);
            self.told = Some(manner);
        }
    }

    /// The language to answer in.
    fn language(&self) -> Language {
        self.manner.get().language()
    }

    /// Takes back what was asked ahead. The words stay only if they are final.
    fn take_back(&mut self) -> Vec<Action> {
        let Some(ahead) = self.ahead.take() else { return Vec::new() };
        self.is_asked = false;
        let was_complete = matches!(ahead.events.last(), Some(BetaMessageStreamEvent::MessageStop(_)));
        self.conversation.take_back(was_complete);
        if !ahead.is_final {
            self.conversation.forget(&ahead.item_id);
        }
        let mut actions = vec![Action::HangUp];
        actions.extend(self.reply_if_owed());
        actions
    }

    /// Takes in one input from the app.
    pub fn input(&mut self, input: EngineInput) -> Vec<Action> {
        match input {
            // Sound goes to the listener, and the end of a session is not up to it.
            EngineInput::Audio(_) | EngineInput::StartOver => {}
            EngineInput::Picture(picture) => {
                self.conversation.see(picture);
                return self.ask_ahead();
            }
            EngineInput::OtherDisplay(picture) => self.conversation.see_other(picture),
            EngineInput::Now(text) => self.conversation.know(text),
            EngineInput::Context(text) => self.conversation.note(text),
            EngineInput::Words(text) => self.take_in_written(text),
            EngineInput::CallResult { call_id, report, picture, zoom, should_reply } => {
                return self.result(CallReport { call_id, report, picture, zoom }, should_reply);
            }
            EngineInput::Text(text) => {
                let mut actions = self.take_back();
                self.take_in_written(text);
                actions.extend(self.request_reply());
                return actions;
            }
            EngineInput::Reply => {
                self.is_sound_unanswered = false;
                return match self.ahead.take_if(|ahead| ahead.is_final) {
                    Some(ahead) => ahead.events.iter().flat_map(|event| self.written(event)).collect(),
                    None => self.request_reply(),
                };
            }
            EngineInput::Announce(text) => {
                self.is_sound_unanswered = false;
                self.conversation.note(text);
                return self.request_reply();
            }
            EngineInput::Remind(text) => {
                self.conversation.note(text);
                return self.request_reply();
            }
            EngineInput::Say(text) => {
                self.is_sound_unanswered = false;
                let mut actions = self.cancel();
                actions.push(Action::Tell(EngineEvent::ResponseStarted { is_cancelled: false }));
                actions.extend(self.tell_person(&text));
                actions.extend(self.end_reply("completed", self.is_spoken()));
                return actions;
            }
            EngineInput::Discard(item_id) => {
                self.is_sound_unanswered = false;
                let mut actions = Vec::new();
                if self.ahead.as_ref().is_some_and(|ahead| ahead.item_id == item_id) {
                    actions = self.take_back();
                }
                self.conversation.forget(&item_id);
                return actions;
            }
            EngineInput::ClearAudio => {
                // The speech that was cleared can never be answered.
                self.is_sound_unanswered = false;
                self.pause = None;
                let mut actions = match self.ahead {
                    Some(Ahead { is_final: false, .. }) => self.take_back(),
                    _ => Vec::new(),
                };
                actions.push(Action::ForgetSound);
                return actions;
            }
            // What was asked ahead answers those very words, and nothing else was going on then.
            EngineInput::Yield if self.ahead.as_ref().is_some_and(|ahead| ahead.is_final) => {
                self.is_reply_owed = false;
            }
            EngineInput::Cancel | EngineInput::Yield => return self.cancel(),
        }
        Vec::new()
    }

    /// Takes in the next event of the reply.
    pub fn written(&mut self, event: &BetaMessageStreamEvent) -> Vec<Action> {
        if let Some(ahead) = &mut self.ahead {
            ahead.events.push(event.clone());
            return Vec::new();
        }
        let mut actions = Vec::new();
        if matches!(event, BetaMessageStreamEvent::MessageStart(_)) {
            self.is_asked = false;
            self.writing =
                Some(Reply { is_spoken: self.is_spoken(), language: self.language(), ..Reply::default() });
            if !self.is_unwanted {
                actions.push(Action::Tell(EngineEvent::ResponseStarted { is_cancelled: false }));
            }
        }
        let display = self.conversation.display_in_use();
        let Some(reply) = &mut self.writing else { return actions };
        reply.so_far.push(event);
        if !self.is_unwanted {
            actions.extend(reply.follow(event, &self.settings, display, &mut self.awaited));
        }
        if matches!(event, BetaMessageStreamEvent::MessageStop(_)) {
            actions.extend(self.reply_written());
        }
        actions
    }

    /// The voice has handed over the whole reply.
    pub fn said(&mut self) -> Vec<Action> {
        self.saying.take().map_or_else(Vec::new, |status| self.reply_ended(status))
    }

    /// The request, or the reply to it, failed.
    pub fn failed(&mut self, failure: &Failure) -> Vec<Action> {
        let has_begun = self.writing.is_some();
        if !has_begun && matches!(failure, Failure::ThreadLost | Failure::NoThreads) {
            self.conversation.copy_lost(*failure == Failure::NoThreads);
            return vec![Action::Ask(self.conversation.whole())];
        }
        if self.ahead.is_some() {
            // Asked again, and the failure told, once it is certain that a reply is wanted.
            return self.take_back();
        }
        let has_said = self.writing.as_ref().is_some_and(|reply| reply.has_said);
        let is_unwanted = std::mem::take(&mut self.is_unwanted);
        let mut actions = self.put_down();
        if is_unwanted {
            actions.extend(self.reply_if_owed());
            return actions;
        }
        self.failures += 1;
        if !failure.is_passing() || self.failures > RETRIES {
            self.failures = 0;
            actions.push(Action::Tell(EngineEvent::Error(failure.to_string())));
            if failure.shuts_out() {
                actions.push(Action::Tell(EngineEvent::ShutOut(failure.clone())));
            }
            if !has_begun {
                actions.push(Action::Tell(EngineEvent::ResponseStarted { is_cancelled: false }));
            }
            actions.extend(self.tell_person(phrases::failed(failure, self.language())));
            actions.extend(self.end_reply("failed", has_said || self.is_spoken()));
        } else if has_begun {
            self.conversation.note_on_answer(BROKEN_OFF.to_owned());
            self.is_reply_owed = true;
            actions.extend(self.end_reply("failed", has_said));
        } else {
            actions.extend(self.ask());
        }
        actions
    }

    /// Stops waiting for the end of an interrupted reply.
    pub fn hang_up(&mut self) -> Vec<Action> {
        self.is_unwanted = false;
        let mut actions = vec![Action::HangUp];
        actions.extend(self.put_down());
        actions.extend(self.reply_if_owed());
        actions
    }

    fn is_spoken(&self) -> bool {
        !self.settings.is_text_only && self.reply_mode.get() == ReplyMode::Voice
    }

    /// Keeps what was written of a reply that will not go on.
    fn put_down(&mut self) -> Vec<Action> {
        self.is_asked = false;
        let reply = self.writing.take().unwrap_or_default();
        let content = reply.so_far.message_so_far().map(|message| message.content.clone());
        self.conversation.cut_off(content.unwrap_or_default(), &reply.handed_over);
        aborted(reply.open_calls)
    }

    /// The person interrupted: nothing more of what was asked for before is wanted.
    fn cancel(&mut self) -> Vec<Action> {
        self.is_reply_owed = false;
        for call in self.awaited.values_mut() {
            call.is_abandoned = true;
        }
        let mut actions = vec![Action::BeSilent];
        actions.extend(self.take_back());
        let was_saying = self.saying.take().is_some();
        if was_saying {
            self.conversation.note_on_answer(INTERRUPTED.to_owned());
        }
        let was_writing = self.writing.is_some() && !self.is_unwanted;
        if let Some(reply) = &mut self.writing {
            actions.extend(aborted(std::mem::take(&mut reply.open_calls)));
        }
        if self.writing.as_ref().is_some_and(|reply| reply.has_acted) {
            // The rest is only read, so that what the app was given to do stays in the
            // conversation.
            self.is_unwanted = true;
        } else if self.is_asked || self.writing.is_some() {
            actions.push(Action::HangUp);
            self.unask();
        }
        if was_saying || was_writing {
            actions.push(Action::Tell(EngineEvent::ResponseDone {
                status: "cancelled".to_owned(),
                is_followup_requested: false,
            }));
        }
        actions
    }

    /// Goes back to before a reply that did nothing yet was asked for, and has the model know
    /// how it had begun.
    fn unask(&mut self) {
        self.is_asked = false;
        let begun = self.writing.take().map(|reply| reply.text_so_far()).unwrap_or_default();
        if !begun.is_empty() {
            self.conversation.note_on_answer(format!(
                "You began to answer: \"{begun}\". The person interrupted you there and may not have heard all of it."
            ));
        }
        self.conversation.take_back(false);
    }

    /// Takes in how a call went.
    fn result(&mut self, result: CallReport, should_reply: bool) -> Vec<Action> {
        if self.awaited.remove(&result.call_id).is_some() {
            self.conversation.report(result);
        } else if let Some(name) = self.running.remove(&result.call_id) {
            let report = result.report;
            self.conversation.note(format!("The `{name}` call that was still running ended: {report}"));
            if let Some(jpeg) = result.picture {
                self.conversation.see(jpeg.into());
            }
        } else {
            // A call this conversation never made belongs to an earlier one.
            return Vec::new();
        }
        self.is_reply_owed |= should_reply;
        self.reply_if_owed()
    }

    /// Asks for a reply now, or as soon as one can begin.
    fn request_reply(&mut self) -> Vec<Action> {
        self.is_reply_owed = true;
        self.reply_if_owed()
    }

    /// Asks for the reply that is owed, unless another is on its way or a call it depends on
    /// has not reported.
    fn reply_if_owed(&mut self) -> Vec<Action> {
        let is_waiting =
            self.is_asked || self.writing.is_some() || self.awaited.values().any(|call| !call.is_abandoned);
        if !self.is_reply_owed || is_waiting {
            return Vec::new();
        }
        if self.conversation.has_news() {
            return self.ask();
        }
        if self.saying.is_some() {
            return Vec::new();
        }
        // Nothing was said that could be answered, so the answer is silence.
        self.is_reply_owed = false;
        vec![
            Action::Tell(EngineEvent::ResponseStarted { is_cancelled: false }),
            Action::Tell(EngineEvent::ResponseDone {
                status: "completed".to_owned(),
                is_followup_requested: false,
            }),
        ]
    }

    fn ask(&mut self) -> Vec<Action> {
        self.is_reply_owed = false;
        self.is_asked = true;
        for (call_id, call) in self.awaited.drain() {
            self.conversation.report(CallReport::in_words(call_id.clone(), STILL_RUNNING));
            self.running.insert(call_id, call.name);
        }
        if self.size > LONGEST {
            self.conversation.leave_out_older();
            self.size = 0;
        }
        vec![Action::Ask(self.conversation.request())]
    }

    /// The model finished writing.
    fn reply_written(&mut self) -> Vec<Action> {
        let Some(reply) = self.writing.take() else { return Vec::new() };
        let Ok(message) = reply.so_far.clone().finish() else {
            self.writing = Some(reply);
            return self.failed(&Failure::Passing("the reply came in parts that do not fit".to_owned()));
        };
        let is_unwanted = std::mem::take(&mut self.is_unwanted);
        self.failures = 0;
        self.size = size(&message.usage);
        let is_refused = message.stop_reason == Some(BetaStopReason::Refusal);
        let status = match &message.stop_reason {
            Some(BetaStopReason::Refusal) => "failed",
            Some(BetaStopReason::MaxTokens | BetaStopReason::ModelContextWindowExceeded) => "incomplete",
            _ => "completed",
        };
        let mut actions = vec![Action::Tell(EngineEvent::Usage(usage(&message.usage)))];
        if is_refused {
            self.conversation.refused();
            self.awaited.retain(|call_id, _| !reply.handed_over.contains(call_id));
        } else {
            self.keep(message, &reply.handed_over, &reply.open_calls, is_unwanted);
        }
        actions.extend(aborted(reply.open_calls));
        if is_unwanted {
            self.conversation.note_on_answer(INTERRUPTED.to_owned());
            actions.extend(self.reply_if_owed());
            return actions;
        }
        let mut has_said = reply.has_said;
        if is_refused {
            actions.extend(self.tell_person(phrases::declined(self.language())));
            has_said |= reply.is_spoken;
        }
        actions.extend(self.end_reply(status, has_said));
        actions
    }

    /// Adds a complete answer to the conversation, and a report for each of its calls that the
    /// app was not given.
    fn keep(
        &mut self,
        message: BetaMessage,
        handed_over: &HashSet<String>,
        open_calls: &HashMap<i64, OpenCall>,
        is_unwanted: bool,
    ) {
        let not_given: Vec<String> = message
            .content
            .iter()
            .filter_map(|block| match block {
                BetaContentBlock::ToolUse(call) if !handed_over.contains(&call.id) => Some(call.id.clone()),
                _ => None,
            })
            .collect();
        self.conversation.answered(message);
        for call_id in not_given {
            let report = if is_unwanted {
                CALL_CUT_OFF
            } else if open_calls.values().any(|call| call.call_id == call_id) {
                CALL_BROKEN_OFF
            } else {
                CALL_NOT_POSSIBLE
            };
            self.conversation.report(CallReport::in_words(call_id, report));
            self.is_reply_owed |= !is_unwanted;
        }
    }

    /// Says something to the person that is not the model's.
    fn tell_person(&self, text: &str) -> Vec<Action> {
        let mut actions = vec![Action::Tell(EngineEvent::AssistantText(text.to_owned()))];
        if self.is_spoken() {
            actions.push(Action::Say { piece: text.to_owned(), language: self.language() });
        }
        actions
    }

    /// Nothing more of the reply will be written. It is over once the voice has said it, but
    /// the next one may be asked for already.
    fn end_reply(&mut self, status: &'static str, has_said: bool) -> Vec<Action> {
        if !has_said {
            return self.reply_ended(status);
        }
        self.saying = Some(status);
        let mut actions = vec![Action::FinishSaying];
        actions.extend(self.reply_if_owed());
        actions
    }

    /// The reply is over for the app as well.
    fn reply_ended(&mut self, status: &str) -> Vec<Action> {
        let next = self.reply_if_owed();
        let mut actions = vec![Action::Tell(EngineEvent::ResponseDone {
            status: status.to_owned(),
            is_followup_requested: self.is_asked || self.is_reply_owed || !next.is_empty(),
        })];
        actions.extend(next);
        actions
    }
}

impl Reply {
    /// What an event of a reply the person is waiting for means. Its positions are in the
    /// picture of `display`.
    fn follow(
        &mut self,
        event: &BetaMessageStreamEvent,
        settings: &SessionSettings,
        display: u32,
        awaited: &mut HashMap<String, AwaitedCall>,
    ) -> Vec<Action> {
        match event {
            BetaMessageStreamEvent::ContentBlockStart(start) => match &start.content_block {
                BetaContentBlockStartEventContentBlock::ToolUse(call) => {
                    let (call_id, name) = (call.id.clone(), call.name.clone());
                    let lines = LineStream::on_display(display);
                    self.open_calls.insert(start.index, OpenCall { call_id, name, lines });
                    Vec::new()
                }
                // Keeps the words of two texts apart.
                BetaContentBlockStartEventContentBlock::Text(_) if self.has_words => self.text(" "),
                _ => Vec::new(),
            },
            BetaMessageStreamEvent::ContentBlockDelta(delta) => match &delta.delta {
                BetaContentBlockDelta::Text(text) => self.text(&text.text),
                BetaContentBlockDelta::InputJson(part) => match self.open_calls.get_mut(&delta.index) {
                    Some(call) if call.name == TOOL_NAME => {
                        let lines = call.lines.feed(&part.partial_json);
                        self.has_acted |= !lines.is_empty();
                        lines
                            .into_iter()
                            .map(|line| {
                                Action::Tell(EngineEvent::CommandLine { call_id: call.call_id.clone(), line })
                            })
                            .collect()
                    }
                    _ => Vec::new(),
                },
                _ => Vec::new(),
            },
            BetaMessageStreamEvent::ContentBlockStop(stop) => match self.open_calls.remove(&stop.index) {
                Some(call) => self.hand_over(call, settings, awaited).into_iter().collect(),
                // The end of a text: what is left of it is said while the commands run.
                None => self.pieces.finish().map(|piece| self.say(piece)).into_iter().collect(),
            },
            _ => Vec::new(),
        }
    }

    fn text(&mut self, text: &str) -> Vec<Action> {
        self.wordless.push_str(text);
        self.has_words |= text.contains(char::is_alphanumeric);
        if !self.has_words {
            return Vec::new();
        }
        let text = std::mem::take(&mut self.wordless);
        let pieces = if self.is_spoken { self.pieces.feed(&text) } else { Vec::new() };
        let mut actions = vec![Action::Tell(EngineEvent::AssistantText(text))];
        actions.extend(pieces.into_iter().map(|piece| self.say(piece)));
        actions
    }

    fn say(&mut self, piece: String) -> Action {
        self.has_said = true;
        let language = Language::of(&piece, self.language);
        // An English name or quote does not change what the rest is read as.
        if language != Language::English {
            self.language = language;
        }
        Action::Say { piece, language }
    }

    /// The words written so far.
    fn text_so_far(&self) -> String {
        let blocks = self.so_far.message_so_far().map(|message| message.content.as_slice());
        let texts = blocks.unwrap_or_default().iter().filter_map(|block| match block {
            BetaContentBlock::Text(text) => Some(text.text.trim()),
            _ => None,
        });
        texts.filter(|text| !text.is_empty()).collect::<Vec<_>>().join(" ")
    }

    /// Gives a complete call to the app, unless it cannot be carried out.
    fn hand_over(
        &mut self,
        call: OpenCall,
        settings: &SessionSettings,
        awaited: &mut HashMap<String, AwaitedCall>,
    ) -> Option<Action> {
        let OpenCall { call_id, name, lines } = call;
        let event = if name == TOOL_NAME {
            EngineEvent::CallFinished { call_id: call_id.clone(), is_complete: lines.is_done() }
        } else {
            let arguments = self.arguments(&call_id)?;
            if task_desk::is_task_tool(&name) {
                EngineEvent::TaskCall {
                    call_id: call_id.clone(),
                    name: name.clone(),
                    arguments: Some(arguments),
                }
            } else if settings.tools.iter().any(|tool| tool.name == name) {
                EngineEvent::ToolCall { call_id: call_id.clone(), name: name.clone(), arguments }
            } else {
                return None;
            }
        };
        self.has_acted = true;
        self.handed_over.insert(call_id.clone());
        awaited.insert(call_id, AwaitedCall { name, is_abandoned: false });
        Some(Action::Tell(event))
    }

    /// The complete arguments of a call, or `None` when they are not valid JSON.
    fn arguments(&self, call_id: &str) -> Option<String> {
        self.so_far.message_so_far()?.content.iter().find_map(|block| match block {
            BetaContentBlock::ToolUse(call) if call.id == call_id => {
                call.input.get(INVALID_JSON).is_none().then(|| call.input.to_string())
            }
            _ => None,
        })
    }
}

/// Tells the app about `act` calls that will never be complete, so that it can let go of
/// anything their commands were holding.
fn aborted(calls: HashMap<i64, OpenCall>) -> Vec<Action> {
    calls
        .into_values()
        .filter(|call| call.name == TOOL_NAME)
        .map(|call| Action::Tell(EngineEvent::CallAborted { call_id: call.call_id }))
        .collect()
}

fn count(tokens: Option<i64>) -> u64 {
    tokens.and_then(|tokens| u64::try_from(tokens).ok()).unwrap_or_default()
}

/// How many tokens the conversation has with this reply.
fn size(usage: &BetaUsage) -> u64 {
    count(Some(usage.input_tokens))
        + count(usage.cache_creation_input_tokens)
        + count(usage.cache_read_input_tokens)
        + count(Some(usage.output_tokens))
}

/// The tokens of a reply, as the meter counts them.
pub fn usage(usage: &BetaUsage) -> Usage {
    let output = count(Some(usage.output_tokens));
    let input = size(usage) - output;
    let for_an_hour = count(usage.cache_creation.as_ref().map(|kept| kept.ephemeral_1h_input_tokens));
    Usage {
        input,
        output,
        details: UsageDetails {
            text_in: input,
            cached_text_in: count(usage.cache_read_input_tokens),
            kept_for_minutes_in: count(usage.cache_creation_input_tokens).saturating_sub(for_an_hour),
            kept_for_an_hour_in: for_an_hour,
            text_out: output,
            ..UsageDetails::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, CALL_CUT_OFF, INTERRUPTED, LONGEST, NameNotes, Session};
    use crate::local::Failure;
    use crate::manner::SharedManner;
    use crate::protocol::SessionSettings;
    use crate::reply_mode::{ReplyMode, SharedReplyMode};
    use crate::{DisplayPicture, EngineEvent, EngineInput};
    use anthropic::types::beta::messages::BetaMessageStreamEvent;
    use osd_speech::language::Language;
    use osd_speech::listener::Heard;
    use serde_json::{Value, json};

    /// The words and calls of a reply, as the service streams them.
    enum Part {
        Text(&'static str),
        Call { id: &'static str, name: &'static str, arguments: &'static [&'static str] },
    }

    fn event(value: Value) -> BetaMessageStreamEvent {
        serde_json::from_value(value).expect("an event")
    }

    fn begin(id: &str) -> BetaMessageStreamEvent {
        event(json!({ "type": "message_start", "message": {
            "id": id, "type": "message", "role": "assistant", "model": "claude-haiku-5-5", "content": [],
            "stop_reason": null, "stop_sequence": null, "container": null, "context_management": null,
            "stop_details": null, "diagnostics": null,
            "usage": { "input_tokens": 10, "cache_creation_input_tokens": 200,
                "cache_read_input_tokens": 3000, "output_tokens": 1,
                "cache_creation": { "ephemeral_1h_input_tokens": 150, "ephemeral_5m_input_tokens": 50 } },
        }}))
    }

    fn parts(parts: &[Part]) -> Vec<BetaMessageStreamEvent> {
        let mut events = Vec::new();
        for (index, part) in parts.iter().enumerate() {
            let (block, deltas): (Value, Vec<Value>) = match part {
                Part::Text(text) => (
                    json!({ "type": "text", "text": "", "citations": null }),
                    vec![json!({ "type": "text_delta", "text": text })],
                ),
                Part::Call { id, name, arguments } => (
                    json!({ "type": "tool_use", "id": id, "name": name, "input": {}, "caller": { "type": "direct" } }),
                    arguments
                        .iter()
                        .map(|part| json!({ "type": "input_json_delta", "partial_json": part }))
                        .collect(),
                ),
            };
            events.push(event(
                json!({ "type": "content_block_start", "index": index, "content_block": block }),
            ));
            for delta in deltas {
                events.push(event(json!({ "type": "content_block_delta", "index": index, "delta": delta })));
            }
            events.push(event(json!({ "type": "content_block_stop", "index": index })));
        }
        events
    }

    fn end(stop_reason: &str) -> Vec<BetaMessageStreamEvent> {
        vec![
            event(json!({ "type": "message_delta", "context_management": null,
                "delta": { "stop_reason": stop_reason, "stop_sequence": null, "container": null, "stop_details": null },
                "usage": { "output_tokens": 7, "input_tokens": 10, "cache_creation_input_tokens": 200, "cache_read_input_tokens": 3000 } })),
            event(json!({ "type": "message_stop" })),
        ]
    }

    fn reply(id: &str, content: &[Part], stop_reason: &str) -> Vec<BetaMessageStreamEvent> {
        let mut events = vec![begin(id)];
        events.extend(parts(content));
        events.extend(end(stop_reason));
        events
    }

    fn read(session: &mut Session, events: &[BetaMessageStreamEvent]) -> Vec<Action> {
        events.iter().flat_map(|event| session.written(event)).collect()
    }

    /// A session whose model knows already that it is to speak Ukrainian.
    fn session() -> Session {
        let mut session = untold_session();
        session.told = Some(session.manner.get());
        session
    }

    fn untold_session() -> Session {
        let settings = SessionSettings {
            instructions: "x".to_owned(),
            voice: "F1".to_owned(),
            is_text_only: false,
            tools: vec![crate::protocol::ToolSpec {
                name: "board".to_owned(),
                description: "Draws".to_owned(),
                parameters: json!({ "type": "object" }),
            }],
        };
        let names =
            NameNotes::new(|said| said.contains("аврору").then(|| "\"аврору\" may be ~/aurora".to_owned()));
        Session::new(settings, SharedReplyMode::default(), SharedManner::default(), names)
    }

    /// The session after the person said `words` and the app asked for the reply.
    fn asked(words: &str) -> Session {
        let mut session = session();
        session.heard(Heard::Started);
        session.heard(Heard::Ended { words: words.to_owned() });
        assert_eq!(asks(&session.input(EngineInput::Reply)), 1);
        session
    }

    fn asks(actions: &[Action]) -> usize {
        actions.iter().filter(|action| matches!(action, Action::Ask(_))).count()
    }

    /// The messages of the request among `actions`, and whether it is the whole conversation.
    fn request(actions: &[Action]) -> (Value, bool) {
        let found = actions.iter().find_map(|action| match action {
            Action::Ask(request) => Some(request),
            _ => None,
        });
        let request = found.expect("a request");
        (serde_json::to_value(&request.messages).expect("messages"), request.is_whole)
    }

    fn said(actions: &[Action]) -> Vec<&str> {
        actions
            .iter()
            .filter_map(|action| match action {
                Action::Say { piece, .. } => Some(piece.as_str()),
                _ => None,
            })
            .collect()
    }

    fn told(actions: &[Action]) -> Vec<EngineEvent> {
        actions
            .iter()
            .filter_map(|action| match action {
                Action::Tell(EngineEvent::Usage(_)) => None,
                Action::Tell(event) => Some(event.clone()),
                _ => None,
            })
            .collect()
    }

    fn done(status: &str, is_followup_requested: bool) -> EngineEvent {
        EngineEvent::ResponseDone { status: status.to_owned(), is_followup_requested }
    }

    fn result(call_id: &str, should_reply: bool) -> EngineInput {
        EngineInput::CallResult {
            call_id: call_id.to_owned(),
            report: "ok".to_owned(),
            picture: Some(vec![1]),
            zoom: None,
            should_reply,
        }
    }

    const ACT: Part =
        Part::Call { id: "call_1", name: "act", arguments: &["{\"commands\":\"click\\nte", "xt hi\"}"] };

    #[test]
    fn words_are_reported_with_the_end_of_speech_and_answered_when_the_app_asks() {
        let mut session = session();
        assert_eq!(told(&session.heard(Heard::Started)), vec![EngineEvent::SpeechStarted]);
        assert!(session.is_busy());
        let ended = session.heard(Heard::Ended { words: "Відкрий хром".to_owned() });
        assert_eq!(
            told(&ended),
            vec![
                EngineEvent::SpeechStopped { item_id: "speech_1".to_owned() },
                EngineEvent::UserText {
                    item_id: "speech_1".to_owned(), text: "Відкрий хром".to_owned()
                },
            ]
        );
        let (messages, is_whole) = request(&session.input(EngineInput::Reply));
        assert!(is_whole);
        assert_eq!(messages[0]["content"][0]["text"], "Відкрий хром");
    }

    #[test]
    fn the_model_is_told_which_language_to_answer_in_when_that_is_new_to_it() {
        let mut session = untold_session();
        let mut told_with = |words: &str| {
            session.heard(Heard::Ended { words: words.to_owned() });
            let (messages, _) = request(&session.input(EngineInput::Reply));
            read(&mut session, &reply("msg_1", &[Part::Text("Готово.")], "end_turn"));
            session.said();
            let content = messages[0]["content"].as_array().cloned().unwrap_or_default();
            assert_eq!(content.last().map(|last| last["text"].clone()), Some(json!(words)));
            (content.len() == 2).then(|| content[0]["text"].as_str().unwrap_or_default().to_owned())
        };
        assert!(
            told_with("Открой почту")
                .is_some_and(|note| note.contains("answer in Russian") && note.contains("a woman's"))
        );
        assert_eq!(told_with("Окей"), None);
        assert_eq!(
            told_with("А тепер закрий її").as_deref(),
            Some("<app_note>They speak Ukrainian: answer in Ukrainian.</app_note>")
        );
    }

    #[test]
    fn a_name_in_what_was_said_is_explained_and_the_explanation_goes_with_the_words() {
        let heard = |words: &str| Heard::Ended { words: words.to_owned() };
        let mut session = session();
        session.heard(heard("Відкрий аврору"));
        let (messages, _) = request(&session.input(EngineInput::Reply));
        let sent = messages.to_string();
        assert!(sent.contains("Відкрий аврору") && sent.contains("may be ~/aurora"), "{sent}");

        let mut session = super::tests::session();
        session.heard(heard("Відкрий аврору"));
        session.input(EngineInput::Discard("speech_1".to_owned()));
        let (messages, _) = request(&session.input(EngineInput::Text("Котра година?".to_owned())));
        assert!(!messages.to_string().contains("aurora"), "it was not meant for the assistant");
    }

    #[test]
    fn the_words_are_told_at_a_pause_before_it_is_known_that_the_person_is_done() {
        let mut session = session();
        session.heard(Heard::Started);
        let paused = session.heard(Heard::Paused { words: "Відкрий".to_owned() });
        assert_eq!(told(&paused), vec![EngineEvent::Hearing("Відкрий".to_owned())]);
    }

    #[test]
    fn what_the_app_has_to_say_is_said_in_place_of_the_reply_without_asking_the_model() {
        let mut session = asked("Розкажи");
        read(&mut session, &[begin("msg_1")]);
        let actions = session.input(EngineInput::Say("До зв'язку.".to_owned()));
        assert_eq!(asks(&actions), 0);
        assert_eq!(said(&actions), vec!["До зв'язку."]);
        assert_eq!(
            told(&actions),
            vec![
                done("cancelled", false),
                EngineEvent::ResponseStarted { is_cancelled: false },
                EngineEvent::AssistantText("До зв'язку.".to_owned()),
            ]
        );
        assert_eq!(told(&session.said()), vec![done("completed", false)]);
    }

    #[test]
    fn a_reply_is_read_aloud_in_the_language_it_is_written_in() {
        let mut session = asked("Как сказать привет по-английски?");
        let actions =
            read(&mut session, &reply("msg_1", &[Part::Text("Готово. Hello, my friend. Окей.")], "end_turn"));
        let languages: Vec<Language> = actions
            .iter()
            .filter_map(|action| match action {
                Action::Say { language, .. } => Some(*language),
                _ => None,
            })
            .collect();
        assert_eq!(languages, [Language::Russian, Language::English, Language::Russian]);
    }

    #[test]
    fn a_sound_without_words_costs_no_request() {
        let mut session = untold_session();
        session.heard(Heard::Started);
        session.heard(Heard::Ended { words: String::new() });
        let actions = session.input(EngineInput::Reply);
        assert_eq!(asks(&actions), 0);
        assert_eq!(
            told(&actions),
            vec![EngineEvent::ResponseStarted { is_cancelled: false }, done("completed", false)]
        );
        assert!(!session.is_busy());
    }

    #[test]
    fn a_reply_is_said_piece_by_piece_and_ends_after_its_last_sound() {
        let mut session = asked("Привіт");
        let actions =
            read(&mut session, &reply("msg_1", &[Part::Text("Привіт. Чим допомогти?")], "end_turn"));
        assert_eq!(said(&actions), vec!["Привіт.", "Чим допомогти?"]);
        assert!(matches!(actions.last(), Some(Action::FinishSaying)));
        assert!(!told(&actions).iter().any(|event| matches!(event, EngineEvent::ResponseDone { .. })));
        assert_eq!(told(&session.said()), vec![done("completed", false)]);
        assert!(!session.is_busy());
    }

    #[test]
    fn commands_run_as_they_are_written_and_their_result_is_answered() {
        let mut session = asked("Клікни");
        let actions = read(&mut session, &reply("msg_1", &[ACT], "tool_use"));
        let line =
            |line: &str| EngineEvent::CommandLine { call_id: "call_1".to_owned(), line: line.to_owned() };
        assert_eq!(
            told(&actions),
            vec![
                EngineEvent::ResponseStarted { is_cancelled: false },
                line("click"),
                line("text hi"),
                EngineEvent::CallFinished { call_id: "call_1".to_owned(), is_complete: true },
                done("completed", false),
            ]
        );
        assert!(session.is_busy());
        let (messages, is_whole) = request(&session.input(result("call_1", true)));
        assert!(!is_whole, "the service has the rest");
        assert_eq!(messages[0]["content"][0]["type"], "tool_result");
    }

    #[test]
    fn two_calls_in_one_reply_are_answered_once_both_have_reported() {
        let mut session = asked("Зроби");
        let plan =
            Part::Call { id: "call_0", name: "plan", arguments: &["{\"goal\":\"g\",\"steps\":[\"s\"]}"] };
        let mut events = vec![begin("msg_1")];
        events.extend(parts(&[plan, ACT]));
        let actions = read(&mut session, &events);
        assert!(told(&actions).iter().any(|event| matches!(event,
            EngineEvent::TaskCall { name, arguments: Some(arguments), .. } if name == "plan" && arguments.contains("goal"))));
        // The app answers a plan at once, before the model has finished writing.
        assert_eq!(asks(&session.input(result("call_0", true))), 0);
        assert_eq!(asks(&read(&mut session, &end("tool_use"))), 0);
        let (messages, _) = request(&session.input(result("call_1", true)));
        assert_eq!(messages[0]["content"].as_array().map(Vec::len), Some(2));
    }

    #[test]
    fn the_next_reply_is_asked_for_while_the_last_one_is_still_being_said() {
        let mut session = asked("Клікни");
        read(&mut session, &reply("msg_1", &[Part::Text("Роблю."), ACT], "tool_use"));
        assert_eq!(asks(&session.input(result("call_1", true))), 1);
        assert!(!session.is_reading(), "its events wait for the voice");
        assert_eq!(told(&session.said()), vec![done("completed", true)]);
        assert!(session.is_reading());
    }

    #[test]
    fn interrupting_the_voice_ends_the_reply_and_tells_the_model() {
        let mut session = asked("Розкажи");
        read(&mut session, &reply("msg_1", &[Part::Text("Довга історія.")], "end_turn"));
        session.heard(Heard::Started);
        session.heard(Heard::Ended { words: "Досить".to_owned() });
        let actions = session.input(EngineInput::Cancel);
        assert!(matches!(actions.first(), Some(Action::BeSilent)));
        assert_eq!(told(&actions), vec![done("cancelled", false)]);
        assert!(told(&session.said()).is_empty(), "the voice was stopped");
        let (messages, is_whole) = request(&session.input(EngineInput::Reply));
        assert!(!is_whole, "the answer was complete, so the service has it");
        assert!(messages[0]["content"][0]["text"].as_str().is_some_and(|note| note.contains(INTERRUPTED)));
        assert_eq!(messages[0]["content"][1]["text"], "Досить");
    }

    #[test]
    fn a_reply_interrupted_while_it_is_written_is_hung_up_on_and_asked_for_anew() {
        let mut session = asked("Розкажи про");
        read(&mut session, &[begin("msg_1")]);
        read(&mut session, &parts(&[Part::Text("Про що саме?")])[..2]);
        session.heard(Heard::Started);
        session.heard(Heard::Ended { words: "мою пошту".to_owned() });
        let actions = session.input(EngineInput::Cancel);
        assert!(actions.iter().any(|action| matches!(action, Action::HangUp)));
        assert_eq!(told(&actions), vec![done("cancelled", false)]);

        let (messages, _) = request(&session.input(EngineInput::Reply));
        assert_eq!(messages.as_array().map(Vec::len), Some(1), "as if it had not been asked for");
        let content = &messages[0]["content"];
        assert_eq!(content[0]["text"], "Розкажи про");
        assert!(content[1]["text"].as_str().is_some_and(|note| note.contains("\"Про що саме?\"")));
        assert_eq!(content[2]["text"], "мою пошту");
    }

    /// The session interrupted in the middle of a reply that had one command batch carried out
    /// and goes on with more.
    fn interrupted_after_a_call() -> (Session, Vec<BetaMessageStreamEvent>) {
        let mut session = asked("Відкрий");
        let another = Part::Call { id: "call_2", name: "act", arguments: &["{\"commands\":\"click\"}"] };
        let mut events = reply("msg_1", &[ACT, another], "tool_use");
        let rest = events.split_off(5);
        read(&mut session, &events);
        session.heard(Heard::Started);
        session.heard(Heard::Ended { words: "мою пошту".to_owned() });
        assert_eq!(told(&session.input(EngineInput::Cancel)), vec![done("cancelled", false)]);
        assert_eq!(asks(&session.input(EngineInput::Reply)), 0);
        assert!(session.is_held_up());
        (session, rest)
    }

    #[test]
    fn a_reply_that_did_something_is_read_to_its_end_in_silence() {
        let (mut session, rest) = interrupted_after_a_call();
        session.input(result("call_1", false));
        let actions = read(&mut session, &rest);
        assert!(told(&actions).is_empty(), "nothing more of it is done");
        let (messages, is_whole) = request(&actions);
        assert!(!is_whole);
        let content = &messages[0]["content"];
        assert_eq!(content[0]["tool_use_id"], "call_1");
        assert_eq!(content[1]["content"][0]["text"], CALL_CUT_OFF);
        assert!(content[2]["text"].as_str().is_some_and(|note| note.contains(INTERRUPTED)));
        assert_eq!(content[3]["text"], "мою пошту");
        assert!(!session.is_held_up());
    }

    #[test]
    fn a_person_who_waited_long_enough_gets_a_reply_without_the_end_of_the_last_one() {
        let (mut session, _) = interrupted_after_a_call();
        let actions = session.hang_up();
        assert!(matches!(actions.first(), Some(Action::HangUp)));
        let (messages, is_whole) = request(&actions);
        assert!(is_whole);
        assert_eq!(messages.as_array().map(Vec::len), Some(3));
        assert!(!messages.to_string().contains("call_2"));
    }

    #[test]
    fn interrupting_before_a_reply_has_begun_leaves_the_app_nothing_to_wait_for() {
        let mut session = asked("Відкрий");
        let actions = session.input(EngineInput::Cancel);
        assert!(told(&actions).is_empty());
        assert!(actions.iter().any(|action| matches!(action, Action::HangUp)));
        assert!(!session.is_busy());
        session.heard(Heard::Ended { words: "пошту".to_owned() });
        let (messages, _) = request(&session.input(EngineInput::Reply));
        assert_eq!(messages[0]["content"][0]["text"], "Відкрий", "what was not answered is not lost");
        assert_eq!(messages[0]["content"][1]["text"], "пошту");
    }

    /// The session at a pause after `words`, with the reply to them asked for.
    fn paused_after(words: &str) -> Session {
        let mut session = session();
        session.heard(Heard::Started);
        session.input(EngineInput::Picture(vec![1].into()));
        let (messages, _) = request(&session.heard(Heard::Paused { words: words.to_owned() }));
        assert!(messages.to_string().contains(words));
        session
    }

    #[test]
    fn a_reply_asked_for_at_a_pause_waits_until_the_person_is_done() {
        let mut session = paused_after("Привіт");
        assert!(read(&mut session, &reply("msg_1", &[Part::Text("Привіт!")], "end_turn")).is_empty());
        assert_eq!(asks(&session.heard(Heard::Ended { words: "Привіт".to_owned() })), 0);
        let actions = session.input(EngineInput::Reply);
        assert_eq!(asks(&actions), 0, "it is there already");
        assert_eq!(said(&actions), vec!["Привіт!"]);
        assert_eq!(told(&session.said()), vec![done("completed", false)]);
        session.heard(Heard::Ended { words: "Далі".to_owned() });
        let (messages, is_whole) = request(&session.input(EngineInput::Reply));
        assert!(!is_whole);
        assert_eq!(messages[0]["content"].as_array().map(Vec::len), Some(1), "the first words went once");
    }

    #[test]
    fn the_rest_of_a_reply_asked_for_at_a_pause_is_said_as_it_comes() {
        let mut session = paused_after("Привіт");
        read(&mut session, &[begin("msg_1")]);
        session.heard(Heard::Ended { words: "Привіт".to_owned() });
        assert_eq!(
            told(&session.input(EngineInput::Reply)),
            vec![EngineEvent::ResponseStarted { is_cancelled: false }]
        );
        assert_eq!(said(&read(&mut session, &parts(&[Part::Text("Привіт!")]))), vec!["Привіт!"]);
    }

    #[test]
    fn going_on_after_a_pause_takes_the_question_back() {
        let mut session = paused_after("Відкрий");
        read(&mut session, &[begin("msg_1")]);
        assert!(matches!(session.heard(Heard::Resumed)[..], [Action::HangUp]));
        let (messages, _) = request(
            &session
                .input(EngineInput::Picture(vec![2].into()))
                .into_iter()
                .chain(session.heard(Heard::Paused { words: "Відкрий пошту".to_owned() }))
                .collect::<Vec<_>>(),
        );
        let content = &messages[0]["content"];
        assert_eq!(content[2]["text"], "Відкрий пошту");
        assert_eq!(
            content.as_array().map(Vec::len),
            Some(3),
            "the words of the first pause are not sent twice"
        );
        assert_eq!(content[1]["source"]["data"], "Ag==");
    }

    #[test]
    fn words_not_meant_for_the_assistant_are_taken_back_with_their_reply() {
        let mut session = paused_after("Мам, я зараз");
        session.heard(Heard::Ended { words: "Мам, я зараз".to_owned() });
        let actions = session.input(EngineInput::Discard("speech_1".to_owned()));
        assert!(matches!(actions[..], [Action::HangUp]));
        assert!(!session.is_busy());
        session.heard(Heard::Ended { words: "Привіт".to_owned() });
        let (messages, _) = request(&session.input(EngineInput::Reply));
        assert!(!messages.to_string().contains("Мам"));
    }

    /// The session after the person said `words` while the last sound of a reply still played,
    /// with the reply to them asked for at their pause and written.
    fn spoken_over_with(words: &str) -> Session {
        let mut session = asked("Розкажи");
        read(&mut session, &reply("msg_1", &[Part::Text("Довга історія.")], "end_turn"));
        session.said();
        session.heard(Heard::Started);
        session.input(EngineInput::Picture(vec![1].into()));
        assert_eq!(asks(&session.heard(Heard::Paused { words: words.to_owned() })), 1);
        read(&mut session, &reply("msg_2", &[Part::Text("Гаразд.")], "end_turn"));
        assert_eq!(asks(&session.heard(Heard::Ended { words: words.to_owned() })), 0);
        session
    }

    #[test]
    fn a_reply_to_words_said_over_the_assistant_is_there_as_soon_as_they_are_over() {
        let mut session = spoken_over_with("А коротше?");
        assert!(session.input(EngineInput::Yield).is_empty(), "nothing else is going on");
        let actions = session.input(EngineInput::Reply);
        assert_eq!(asks(&actions), 0, "it was asked for at the pause");
        assert_eq!(said(&actions), vec!["Гаразд."]);
    }

    #[test]
    fn a_stop_drops_a_reply_that_was_asked_for_at_a_pause() {
        let mut session = spoken_over_with("А коротше?");
        assert!(session.input(EngineInput::Cancel).iter().any(|action| matches!(action, Action::HangUp)));
        assert_eq!(asks(&session.input(EngineInput::Reply)), 1);
    }

    #[test]
    fn a_question_that_failed_at_a_pause_is_asked_again_when_the_person_is_done() {
        let mut session = paused_after("Привіт");
        let actions = session.failed(&Failure::Passing("overloaded".to_owned()));
        assert!(told(&actions).is_empty() && asks(&actions) == 0);
        session.heard(Heard::Ended { words: "Привіт".to_owned() });
        let (messages, _) = request(&session.input(EngineInput::Reply));
        assert_eq!(messages[0]["content"][2]["text"], "Привіт");
    }

    #[test]
    fn a_pause_without_a_picture_of_the_screen_waits_for_it() {
        let mut session = session();
        session.heard(Heard::Started);
        assert_eq!(asks(&session.heard(Heard::Paused { words: "Що це?".to_owned() })), 0);
        assert_eq!(asks(&session.input(EngineInput::Picture(vec![1].into()))), 1);
    }

    #[test]
    fn nothing_is_asked_at_a_pause_while_the_assistant_is_busy() {
        let mut session = asked("Клікни");
        read(&mut session, &reply("msg_1", &[ACT], "tool_use"));
        session.heard(Heard::Started);
        session.input(EngineInput::Picture(vec![1].into()));
        assert_eq!(asks(&session.heard(Heard::Paused { words: "Стоп".to_owned() })), 0);
    }

    #[test]
    fn a_batch_cut_off_by_the_person_lets_go_of_what_it_held() {
        let mut session = asked("Клікни");
        let mut events = vec![begin("msg_1")];
        events.extend(parts(&[ACT]).into_iter().take(2));
        read(&mut session, &events);
        let actions = session.input(EngineInput::Cancel);
        let aborted = EngineEvent::CallAborted { call_id: "call_1".to_owned() };
        assert_eq!(told(&actions), vec![aborted, done("cancelled", false)]);
        assert!(!actions.iter().any(|action| matches!(action, Action::HangUp)), "its first command has run");
    }

    #[test]
    fn an_answer_to_the_person_does_not_wait_for_a_call_from_before_the_interruption() {
        let mut session = asked("Знайди");
        let call = Part::Call { id: "call_1", name: "board", arguments: &["{\"a\":1}"] };
        read(&mut session, &reply("msg_1", &[call], "tool_use"));
        session.input(EngineInput::Cancel);
        session.heard(Heard::Ended { words: "Котра година?".to_owned() });
        let (messages, _) = request(&session.input(EngineInput::Reply));
        assert!(
            messages[0]["content"][0]["content"][0]["text"]
                .as_str()
                .is_some_and(|text| text.contains("running"))
        );
        read(&mut session, &reply("msg_2", &[Part::Text("Десята.")], "end_turn"));
        session.said();
        let (messages, _) = request(&session.input(result("call_1", true)));
        let text = messages.to_string();
        assert!(text.contains("`board`") && !text.contains("tool_result"));
    }

    #[test]
    fn a_result_of_another_conversation_is_ignored() {
        assert!(session().input(result("call_9", true)).is_empty());
    }

    #[test]
    fn a_lost_copy_is_made_up_for_by_sending_everything() {
        let mut session = asked("Привіт");
        read(&mut session, &reply("msg_1", &[Part::Text("Привіт!")], "end_turn"));
        session.said();
        session.heard(Heard::Ended { words: "Як справи?".to_owned() });
        assert!(!request(&session.input(EngineInput::Reply)).1);
        let actions = session.failed(&Failure::ThreadLost);
        let (messages, is_whole) = request(&actions);
        assert!(is_whole && told(&actions).is_empty());
        assert_eq!(messages.as_array().map(Vec::len), Some(3));
    }

    #[test]
    fn a_passing_failure_is_tried_again_and_a_lasting_one_is_said() {
        let mut session = asked("Привіт");
        let overloaded = Failure::Passing("overloaded".to_owned());
        for _ in 0..2 {
            let actions = session.failed(&overloaded);
            let (messages, _) = request(&actions);
            assert_eq!(messages[0]["content"][0]["text"], "Привіт", "the words are not lost");
            assert!(told(&actions).is_empty());
        }
        let actions = session.failed(&overloaded);
        assert_eq!(asks(&actions), 0);
        assert!(!told(&actions).iter().any(|event| matches!(event, EngineEvent::ShutOut(_))));
        assert_eq!(said(&actions), vec!["Не вийшло відповісти. Спробуй ще раз."]);
        assert_eq!(told(&actions).first(), Some(&EngineEvent::Error("overloaded".to_owned())));
        assert_eq!(told(&session.said()), vec![done("failed", false)]);
        assert!(!session.is_busy());
    }

    #[test]
    fn a_plan_that_is_used_up_is_said_and_told_to_the_app() {
        let mut session = asked("Привіт");
        let actions = session.failed(&Failure::PlanUsedUp);
        assert_eq!(asks(&actions), 0);
        assert_eq!(said(&actions), vec!["Ліміт підписки ЧатДжіПіТі поки вичерпано."]);
        assert!(told(&actions).contains(&EngineEvent::ShutOut(Failure::PlanUsedUp)));
    }

    #[test]
    fn a_reply_that_broke_off_goes_on_from_there() {
        let mut session = asked("Розкажи");
        let mut events = vec![begin("msg_1")];
        events.extend(parts(&[Part::Text("Спершу відкрий меню.")]));
        read(&mut session, &events);
        let actions = session.failed(&Failure::NoConnection("reset".to_owned()));
        let (messages, is_whole) = request(&actions);
        assert!(is_whole);
        assert_eq!(messages[1]["content"][0]["text"], "Спершу відкрий меню.");
        assert!(
            messages[2]["content"][0]["text"].as_str().is_some_and(|note| note.contains("Go on from there"))
        );
        assert_eq!(told(&session.said()), vec![done("failed", true)]);
    }

    #[test]
    fn a_call_stays_with_its_result_when_the_parts_of_the_reply_do_not_fit() {
        let mut session = asked("Клікни");
        let mut events = vec![begin("msg_1")];
        events.extend(parts(&[ACT]));
        events.push(event(json!({ "type": "content_block_stop", "index": 7 })));
        events.extend(end("tool_use"));
        assert_eq!(asks(&read(&mut session, &events)), 0, "the click is still to be reported");
        let (messages, _) = request(&session.input(result("call_1", true)));
        assert_eq!(messages[1]["content"][0]["type"], "tool_use");
        assert_eq!(messages[2]["content"][0]["type"], "tool_result");
    }

    #[test]
    fn a_reply_of_only_dots_is_silence() {
        let mut session = asked("бла бла");
        let actions = read(&mut session, &reply("msg_1", &[Part::Text("...")], "end_turn"));
        assert!(said(&actions).is_empty());
        assert_eq!(
            told(&actions),
            vec![EngineEvent::ResponseStarted { is_cancelled: false }, done("completed", false)]
        );
    }

    #[test]
    fn written_replies_are_not_said() {
        let mut session = asked("Привіт");
        session.reply_mode.set(ReplyMode::Text);
        let actions = read(&mut session, &reply("msg_1", &[Part::Text("Привіт!")], "end_turn"));
        assert!(said(&actions).is_empty());
        assert_eq!(told(&actions).last(), Some(&done("completed", false)));
    }

    #[test]
    fn the_lines_of_a_call_begin_with_the_display_the_person_works_on() {
        let lines = |actions: &[Action]| -> Vec<String> {
            let line = |event| match event {
                EngineEvent::CommandLine { line, .. } => Some(line),
                _ => None,
            };
            told(actions).into_iter().filter_map(line).collect()
        };
        let mut session = session();
        let ipad = DisplayPicture { number: 2, about: "the iPad".to_owned(), jpeg: vec![2] };
        session.input(EngineInput::Picture(ipad));
        session.input(EngineInput::Text("Клікни".to_owned()));
        let first = read(&mut session, &reply("msg_1", &[ACT], "tool_use"));
        assert_eq!(lines(&first), ["on display 2", "click", "text hi"]);
        session.input(result("call_1", true));
        let second = read(&mut session, &reply("msg_2", &[ACT], "tool_use"));
        assert_eq!(lines(&second), ["click", "text hi"], "the report had a picture of the main display");
    }

    #[test]
    fn a_call_that_cannot_be_carried_out_is_answered_so_the_model_goes_on() {
        let mut session = asked("Зроби");
        let unknown = Part::Call { id: "call_1", name: "nothing", arguments: &["{}"] };
        let broken = Part::Call { id: "call_2", name: "board", arguments: &["{\"a\":"] };
        let actions = read(&mut session, &reply("msg_1", &[unknown, broken], "tool_use"));
        assert!(!told(&actions).iter().any(|event| matches!(event, EngineEvent::ToolCall { .. })));
        let (messages, _) = request(&actions);
        assert_eq!(messages[0]["content"].as_array().map(Vec::len), Some(2));
    }

    #[test]
    fn a_refusal_is_said_and_forgotten() {
        let mut session = asked("Щось погане");
        let actions = read(&mut session, &reply("msg_1", &[], "refusal"));
        assert_eq!(said(&actions), vec!["Вибач, з цим я не допоможу."]);
        assert_eq!(told(&session.said()), vec![done("failed", false)]);
        session.heard(Heard::Ended { words: "Інше".to_owned() });
        let (messages, _) = request(&session.input(EngineInput::Reply));
        assert!(!messages.to_string().contains("погане"));
    }

    #[test]
    fn the_tokens_of_a_reply_are_counted_by_their_price() {
        let mut session = asked("Привіт");
        let actions = read(&mut session, &reply("msg_1", &[Part::Text("Так.")], "end_turn"));
        let usage = actions.iter().find_map(|action| match action {
            Action::Tell(EngineEvent::Usage(usage)) => Some(*usage),
            _ => None,
        });
        let usage = usage.expect("the usage");
        assert_eq!((usage.input, usage.output), (3_210, 7));
        assert_eq!(usage.details.cached_text_in, 3_000);
        assert_eq!((usage.details.kept_for_an_hour_in, usage.details.kept_for_minutes_in), (150, 50));
        assert_eq!(session.size(), 3_217);
    }

    #[test]
    fn a_conversation_that_got_too_long_goes_on_without_its_older_half() {
        let mut session = asked("Перше");
        for number in 1..=4 {
            read(&mut session, &reply(&format!("msg_{number}"), &[ACT], "tool_use"));
            session.input(result("call_1", true));
        }
        read(&mut session, &reply("msg_5", &[Part::Text("Готово.")], "end_turn"));
        session.said();
        session.size = LONGEST + 1;
        session.heard(Heard::Ended { words: "Далі".to_owned() });
        let (messages, is_whole) = request(&session.input(EngineInput::Reply));
        assert!(is_whole);
        let text = messages.to_string();
        assert!(!text.contains("Перше") && text.contains("Далі"));
    }
}
