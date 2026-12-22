//! What the page is told: how the assistant is doing and what was said.

use serde::Serialize;
use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};
use tokio::sync::broadcast;

/// How much of the conversation a page that connects is given.
const MOST_LINES: usize = 60;
/// How much news waits for a page that is slow to take it; one that falls behind further is
/// told everything afresh.
const MOST_NEWS: usize = 256;

/// Who said a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Speaker {
    /// The person, at the Mac or on the phone.
    Person,
    /// The assistant.
    Assistant,
}

/// What the assistant is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// The session is not ready yet, or is being renewed.
    Starting,
    /// It waits for the person.
    Idle,
    /// The person is heard at the Mac.
    Listening,
    /// The model is making up its mind.
    Thinking,
    /// It says or writes something.
    Speaking,
    /// It acts on the Mac.
    Acting,
    /// It waits for its name at the Mac.
    Asleep,
}

/// A display, as the page needs to know it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DisplayInfo {
    /// Its number in commands; the main one is 1.
    pub number: u32,
    /// What the person calls it.
    pub name: String,
    /// The size of its picture, in which positions are given.
    pub width: f64,
    /// The height of its picture.
    pub height: f64,
}

/// A line of the conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Line {
    /// Who said it.
    pub from: Speaker,
    /// What was said.
    pub text: String,
}

/// One thing the page is told, on a line of its own.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum News {
    /// Everything as it stands: the first thing a page is told.
    Hello {
        /// The displays there are, the main one first.
        displays: Vec<DisplayInfo>,
        /// What the assistant is doing.
        state: State,
        /// The conversation so far.
        lines: Vec<Line>,
        /// The reply that is being given.
        reply: String,
    },
    /// The assistant is doing something else now.
    State {
        /// What it does.
        state: State,
    },
    /// A line was said or written.
    Line(Line),
    /// The reply that is being given, as far as it goes. Its line follows when it is over.
    Reply {
        /// All of it so far.
        text: String,
    },
    /// Displays were connected, taken away or changed.
    Displays {
        /// All there are now.
        displays: Vec<DisplayInfo>,
    },
    /// Nothing new: the connection stands.
    Ping,
}

struct Now {
    displays: Vec<DisplayInfo>,
    state: State,
    lines: VecDeque<Line>,
    reply: String,
}

/// Where the app says what is going on and the pages hear of it.
pub struct Hub {
    now: Mutex<Now>,
    news: broadcast::Sender<News>,
}

impl Default for Hub {
    fn default() -> Self {
        let now = Now {
            displays: Vec::new(),
            state: State::Starting,
            lines: VecDeque::new(),
            reply: String::new(),
        };
        Self { now: Mutex::new(now), news: broadcast::channel(MOST_NEWS).0 }
    }
}

impl Hub {
    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Told while `now` is held, so that a page that connects hears of each thing once.
    fn tell(&self, _now: &Now, news: News) {
        // Nobody listens most of the time.
        let _ = self.news.send(news);
    }

    /// What the assistant is doing now. While its reply is being written it no longer thinks.
    pub fn set_state(&self, state: State) {
        let mut now = self.now();
        let is_writing = state == State::Thinking && !now.reply.is_empty();
        let state = if is_writing { State::Speaking } else { state };
        if now.state != state {
            now.state = state;
            self.tell(&now, News::State { state });
        }
    }

    /// The displays there are now, the main one first.
    pub fn set_displays(&self, displays: Vec<DisplayInfo>) {
        let mut now = self.now();
        if now.displays != displays {
            now.displays.clone_from(&displays);
            self.tell(&now, News::Displays { displays });
        }
    }

    /// Adds a line to the conversation. One of the assistant's ends the reply being given.
    pub fn say(&self, from: Speaker, text: &str) {
        let line = Line { from, text: text.trim().to_owned() };
        if line.text.is_empty() {
            return;
        }
        let mut now = self.now();
        if from == Speaker::Assistant {
            now.reply.clear();
        }
        if now.lines.len() == MOST_LINES {
            now.lines.pop_front();
        }
        now.lines.push_back(line.clone());
        self.tell(&now, News::Line(line));
    }

    /// The reply being given has got this far.
    pub fn set_reply(&self, text: &str) {
        let mut now = self.now();
        if now.reply != text {
            text.clone_into(&mut now.reply);
            self.tell(&now, News::Reply { text: text.to_owned() });
        }
    }

    /// Forgets the conversation, on the pages too.
    pub fn forget(&self) {
        let mut now = self.now();
        now.lines.clear();
        now.reply.clear();
        self.tell(&now, Self::hello(&now));
    }

    fn hello(now: &Now) -> News {
        News::Hello {
            displays: now.displays.clone(),
            state: now.state,
            lines: now.lines.iter().cloned().collect(),
            reply: now.reply.clone(),
        }
    }

    /// Everything as it stands, and what changes from here on.
    pub fn listen(&self) -> (News, broadcast::Receiver<News>) {
        let now = self.now();
        (Self::hello(&now), self.news.subscribe())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mac() -> DisplayInfo {
        DisplayInfo { number: 1, name: "Mac".to_owned(), width: 1280.0, height: 832.0 }
    }

    #[test]
    fn a_page_that_connects_is_told_everything_and_then_only_what_changes() {
        let hub = Hub::default();
        hub.set_displays(vec![mac()]);
        hub.say(Speaker::Person, " Відкрий пошту ");
        hub.set_reply("Відкри");
        let (hello, mut news) = hub.listen();
        let line = Line { from: Speaker::Person, text: "Відкрий пошту".to_owned() };
        assert_eq!(
            hello,
            News::Hello {
                displays: vec![mac()],
                state: State::Starting,
                lines: vec![line],
                reply: "Відкри".to_owned()
            }
        );
        hub.set_state(State::Acting);
        hub.set_state(State::Acting);
        hub.set_displays(vec![mac()]);
        hub.say(Speaker::Assistant, "Відкрив.");
        hub.say(Speaker::Assistant, "  ");
        assert_eq!(news.try_recv(), Ok(News::State { state: State::Acting }));
        let line = Line { from: Speaker::Assistant, text: "Відкрив.".to_owned() };
        assert_eq!(news.try_recv(), Ok(News::Line(line)));
        assert!(news.try_recv().is_err());
        let (News::Hello { reply, .. }, _) = hub.listen() else { panic!("a hello") };
        assert_eq!(reply, "", "its line is there now");
    }

    #[test]
    fn a_reply_that_is_being_written_is_an_answer_and_no_longer_a_thought() {
        let hub = Hub::default();
        let (_, mut news) = hub.listen();
        hub.set_state(State::Thinking);
        hub.set_reply("Від");
        hub.set_state(State::Thinking);
        hub.say(Speaker::Assistant, "Відкрив.");
        hub.set_state(State::Thinking);
        let told: Vec<State> = std::iter::from_fn(|| news.try_recv().ok())
            .filter_map(|item| if let News::State { state } = item { Some(state) } else { None })
            .collect();
        assert_eq!(told, [State::Thinking, State::Speaking, State::Thinking]);
    }

    #[test]
    fn only_the_end_of_a_long_conversation_is_kept() {
        let hub = Hub::default();
        for number in 0..MOST_LINES + 5 {
            hub.say(Speaker::Person, &number.to_string());
        }
        let (News::Hello { lines, .. }, _) = hub.listen() else { panic!("a hello") };
        assert_eq!((lines.len(), lines[0].text.as_str()), (MOST_LINES, "5"));
        hub.forget();
        let (News::Hello { lines, .. }, _) = hub.listen() else { panic!("a hello") };
        assert!(lines.is_empty());
    }

    #[test]
    fn news_is_plain_json() {
        let line = News::Line(Line { from: Speaker::Person, text: "Hi \"you\"\n".to_owned() });
        let json = serde_json::to_value(&line).expect("json");
        assert_eq!(json, serde_json::json!({ "type": "line", "from": "person", "text": "Hi \"you\"\n" }));
        let state = serde_json::to_value(News::State { state: State::Idle }).expect("json");
        assert_eq!(state, serde_json::json!({ "type": "state", "state": "idle" }));
    }
}
