//! What the bar says at each moment: the person's words, what is being done, the reply. Pure: the
//! session passes the time in.

use osd_command::{AimedAction, Command, ElementAction, WindowAction};
use osd_overlay::bar::Line;
use std::time::Duration;

/// How long the person's words stay when nothing comes of them.
const HEARD_TIME: Duration = Duration::from_secs(3);
/// How long what was done or said stays once it is over.
const AFTER: Duration = Duration::from_millis(1800);
/// The shortest time a written reply stays, what each character adds to it, and the longest.
const READING_TIME: Duration = Duration::from_secs(4);
const TIME_PER_CHARACTER: Duration = Duration::from_millis(60);
const LONGEST_READING: Duration = Duration::from_secs(20);

/// The latest thing to tell of, and since when.
#[derive(Debug, Default)]
pub struct BarWords {
    line: Option<(Line, Duration)>,
    /// When the assistant was last busy.
    busy_at: Duration,
}

impl BarWords {
    /// Tells of `line` from `now` on, in place of what was told before.
    pub fn tell(&mut self, line: Line, now: Duration) {
        self.line = Some((line, now));
    }

    /// Tells of the command that is carried out now.
    pub fn act(&mut self, command: &Command, now: Duration) {
        if let Some(doing) = doing(command) {
            self.tell(Line::Doing(doing), now);
        }
    }

    /// The line to show at `now`, while the assistant is busy or not.
    pub fn shown(&mut self, now: Duration, is_busy: bool) -> Option<Line> {
        if is_busy {
            self.busy_at = now;
        }
        let stays_until = |(line, since): &(Line, Duration)| match line {
            Line::Heard(_) => (*since + HEARD_TIME).max(self.busy_at + AFTER),
            Line::Doing(_) | Line::Said(_) => (*since).max(self.busy_at) + AFTER,
            Line::Written(text) => *since + reading_time(text),
        };
        if self.line.as_ref().is_some_and(|line| now >= stays_until(line)) {
            self.line = None;
        }
        let thinking = || is_busy.then(|| Line::Doing("Thinking".to_owned()));
        self.line.as_ref().map(|(line, _)| line.clone()).or_else(thinking)
    }
}

/// How long it takes to read `text`.
fn reading_time(text: &str) -> Duration {
    let characters = u32::try_from(text.chars().count()).unwrap_or(u32::MAX);
    READING_TIME.saturating_add(TIME_PER_CHARACTER.saturating_mul(characters)).min(LONGEST_READING)
}

/// What the assistant does with `command`, in a word or two; `None` for what is not worth telling.
/// What is typed is never told: it may be a password.
fn doing(command: &Command) -> Option<String> {
    let words = match command {
        Command::Open(app) => return Some(format!("Opening {app}")),
        Command::OpenAddress(address) => return Some(format!("Opening {}", site(address))),
        Command::OpenPath(path) => {
            let name = path.trim_end_matches('/').rsplit('/').next().unwrap_or(path);
            return Some(format!("Opening {name}"));
        }
        Command::Click { .. }
        | Command::Aimed { action: AimedAction::Click { .. }, .. }
        | Command::Element { action: ElementAction::Press, .. } => "Clicking",
        Command::Element { action: ElementAction::Pick(_), .. } => "Choosing",
        Command::Text(_) | Command::Element { action: ElementAction::Fill(_), .. } => "Typing",
        Command::Press(_) | Command::Keys { .. } | Command::Hotkey(_) | Command::Hold(_) => "Pressing keys",
        Command::Drag { .. } | Command::Aimed { action: AimedAction::Drag { .. }, .. } => "Dragging",
        Command::Scroll { .. } => "Scrolling",
        Command::Window(WindowAction::Close) => "Closing the window",
        Command::Window(_) => "Arranging the window",
        Command::Wait { .. } | Command::Sleep { .. } => "Waiting",
        Command::Zoom(_) | Command::Inspect | Command::Read | Command::Find(_) => "Looking closer",
        Command::Draw(_) => "Drawing",
        Command::Move { .. }
        | Command::Aimed { action: AimedAction::Move, .. }
        | Command::Release
        | Command::OnDisplay(_)
        | Command::Grid { .. }
        | Command::Stop
        | Command::Clear { .. } => return None,
    };
    Some(words.to_owned())
}

/// The site of a web address, such as `github.com`.
fn site(address: &str) -> &str {
    let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    host.strip_prefix("www.").unwrap_or(host)
}

#[cfg(test)]
mod tests {
    use super::{BarWords, Line, doing};
    use osd_command::parse_line;
    use std::time::Duration;

    fn at(milliseconds: u64) -> Duration {
        Duration::from_millis(milliseconds)
    }

    fn heard() -> Line {
        Line::Heard("Открой сафари.".to_owned())
    }

    #[test]
    fn words_stay_until_something_comes_of_them_or_nothing_does() {
        let mut words = BarWords::default();
        assert_eq!(words.shown(at(0), false), None);
        words.tell(heard(), at(1000));
        assert_eq!(words.shown(at(3900), false), Some(heard()));
        assert_eq!(words.shown(at(4000), false), None, "nobody answers");
        words.tell(heard(), at(5000));
        assert_eq!(words.shown(at(20_000), true), Some(heard()), "the answer takes long");
        words.act(&parse_line("open Safari").expect("a command"), at(20_100));
        assert_eq!(words.shown(at(20_100), true), Some(Line::Doing("Opening Safari".to_owned())));
    }

    #[test]
    fn a_spoken_reply_goes_soon_after_the_voice_and_a_written_one_can_be_read() {
        let said = Line::Said("Готово.".to_owned());
        let mut words = BarWords::default();
        words.tell(said.clone(), at(0));
        assert_eq!(words.shown(at(9000), true), Some(said.clone()));
        assert_eq!(words.shown(at(10_700), false), Some(said));
        assert_eq!(words.shown(at(10_900), false), None);
        let written = Line::Written("Сторінка вже відкрита.".to_owned());
        words.tell(written.clone(), at(11_000));
        assert_eq!(words.shown(at(16_000), false), Some(written));
        assert_eq!(words.shown(at(17_000), false), None);
    }

    #[test]
    fn a_busy_assistant_never_leaves_the_bar_without_a_word() {
        let mut words = BarWords::default();
        assert_eq!(words.shown(at(0), true), Some(Line::Doing("Thinking".to_owned())));
        assert_eq!(words.shown(at(100), false), None);
    }

    #[test]
    fn what_is_done_is_told_in_a_word_and_what_is_typed_never() {
        let told = |line: &str| doing(&parse_line(line).expect(line));
        for (line, words) in [
            ("open https://www.github.com/me?tab=stars", "Opening github.com"),
            ("open ~/work/some-project/", "Opening some-project"),
            ("text my secret", "Typing"),
            ("fill #3 my secret", "Typing"),
            ("press cmd+t", "Pressing keys"),
            ("window left", "Arranging the window"),
            ("click 1,2", "Clicking"),
        ] {
            assert_eq!(told(line).as_deref(), Some(words), "{line}");
        }
        assert_eq!(told("move 1,2"), None);
        assert_eq!(told("clear"), None);
    }
}
