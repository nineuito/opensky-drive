//! What the assistant remembers: writes the journal, tells the model of it, and has a model
//! bring the rest of the memory up to date in quiet moments.

use super::brain::Slot;
use crate::batch;
use crate::session_log;
use osd_engine::cost::{Meter, Usage};
use osd_engine::local::{Asides, Question};
use osd_engine::locate::LocateError;
use osd_engine::protocol::ToolSpec;
use osd_memory::{Event, Journal, MemoryError, Place, Review, Reviewed};
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

/// How often the window in front is looked at.
const LOOK_EVERY: Duration = Duration::from_secs(5);
/// How often the address of a page that keeps its title is looked at. Unlike the title it can
/// take a search through the page.
const ADDRESS_EVERY: Duration = Duration::from_secs(30);
/// How often a window that never rests, because its title counts seconds, is written down.
const RESTLESS_EVERY: Duration = Duration::from_secs(60);
/// The person is away when nothing was touched for this long: what is in front is then nobody's
/// work.
const AWAY_AFTER: Duration = Duration::from_secs(5 * 60);

/// How often it is checked whether there is something to review.
const REVIEW_EVERY: Duration = Duration::from_secs(30);
/// The longest wait after reviews that failed.
const LONGEST_PAUSE: Duration = Duration::from_secs(3600);
/// How often a review may be answered with something that cannot be used before it is left out.
const MOST_BAD_ANSWERS: u32 = 3;

/// Apps that are in front while nobody works.
const NO_PLACES: [&str; 2] = ["com.apple.loginwindow", "com.apple.ScreenSaver.Engine"];
/// How browsers mark the title of a window that is to leave no trace, in English, Ukrainian and
/// Russian.
const PRIVATE_WINDOWS: [&str; 7] = [
    "(incognito)",
    "(анонімний перегляд)",
    "(инкогнито)",
    "private browsing",
    "приватний перегляд",
    "приватный просмотр",
    "частный доступ",
];

/// The way to the journal.
#[derive(Debug, Clone)]
pub struct Memory {
    journal: Arc<Journal>,
    /// Asks for a look at what the assistant left in front.
    looks: mpsc::Sender<()>,
}

/// The model that brings the memory up to date.
#[derive(Debug, Clone)]
pub struct Keeper {
    /// The way to ask the one of the moment.
    pub asides: Slot<Asides>,
    /// Where its cost goes.
    pub meter: Arc<Meter>,
}

/// Why a review came to nothing.
enum ReviewError {
    /// It may work later.
    Unanswered(LocateError),
    /// The same question may well be answered in the same way.
    BadAnswer(String),
}

impl Memory {
    /// Opens the journal at `path`. While it `is_on`, what is in front is written down and
    /// `keeper` reviews what is new, both only while `is_awake`.
    pub fn start(
        path: &Path,
        is_on: bool,
        keeper: Option<Keeper>,
        is_awake: impl Fn() -> bool + Clone + Send + 'static,
    ) -> Result<Self, MemoryError> {
        let journal = Arc::new(Journal::open(path)?);
        let (looks, requests) = mpsc::channel();
        let memory = Self { journal, looks };
        memory.switch(is_on);
        let (watcher, may_look) = (memory.clone(), is_awake.clone());
        std::thread::spawn(move || watcher.watch(&requests, may_look));
        if let Some(keeper) = keeper {
            let memory = memory.clone();
            std::thread::spawn(move || memory.keep(&keeper, is_awake));
        }
        Ok(memory)
    }

    /// Whether what happens is written down.
    pub fn is_on(&self) -> bool {
        self.journal.is_writing()
    }

    /// Turns that on or off. What is remembered already stays.
    pub fn switch(&self, is_on: bool) {
        self.journal.set_writing(is_on);
    }

    /// What is remembered, for the person to read.
    pub fn shown(&self) -> String {
        self.journal.shown().unwrap_or_else(|error| format!("The memory could not be read: {error}"))
    }

    /// Forgets everything.
    ///
    /// # Errors
    /// Returns an error when the file cannot be written.
    pub fn forget(&self) -> Result<(), MemoryError> {
        self.journal.forget_everything()
    }

    /// Writes down what just happened.
    pub fn record(&self, event: Event<'_>) {
        if let Err(error) = self.journal.record(event) {
            tracing::warn!(%error, "something was not written into the journal");
        }
    }

    /// The assistant has done something: what is in front now is written down as its result.
    pub fn look(&self) {
        // The watcher only stops when the process exits.
        let _ = self.looks.send(());
    }

    /// What a session that starts now is told.
    pub fn context(&self) -> Option<String> {
        told(self.journal.context())
    }

    /// What the model is told along with the person's next request.
    pub fn meanwhile(&self) -> Option<String> {
        told(self.journal.meanwhile())
    }

    /// The model has begun to answer, so it knows what [`Self::meanwhile`] told last.
    pub fn was_told(&self) {
        self.journal.was_told();
    }

    /// Answers a call of one of the [`tools`].
    pub fn answer(&self, tool: &str, arguments: &str) -> String {
        self.journal.answer(tool, arguments)
    }

    fn watch(&self, requests: &mpsc::Receiver<()>, may_look: impl Fn() -> bool) {
        let mut attention = Attention::default();
        loop {
            let is_result = match requests.recv_timeout(LOOK_EVERY) {
                Ok(()) => true,
                Err(mpsc::RecvTimeoutError::Timeout) => false,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            };
            let is_there = is_result || osd_inspect::macos::idle_time() < AWAY_AFTER;
            let Some(place) = (is_there && may_look()).then(front_place).flatten() else { continue };
            if !attention.is_due(&place, Instant::now(), is_result) {
                continue;
            }
            let address = osd_inspect::macos::front_window_document().ok().flatten();
            // Finding the address can take a moment, in which the person may go elsewhere.
            if front_place().is_none_or(|now| !now.is_same(&place)) {
                continue;
            }
            let place = Place { address, ..place };
            self.record(if is_result { Event::Left(&place) } else { Event::Front(&place) });
        }
    }

    fn keep(&self, keeper: &Keeper, is_awake: impl Fn() -> bool) {
        let (mut failures, mut bad_answers) = (0, 0);
        loop {
            std::thread::sleep(pause_after(failures));
            if !is_awake() {
                continue;
            }
            let review = match self.journal.review() {
                Ok(Some(review)) => review,
                Ok(None) => continue,
                Err(error) => {
                    tracing::warn!(%error, "the journal could not be reviewed");
                    failures += 1;
                    continue;
                }
            };
            match self.answer_review(keeper, &review) {
                Ok(done) => {
                    session_log::record("memory", &done.to_string());
                    (failures, bad_answers) = (0, 0);
                }
                Err(ReviewError::Unanswered(error)) => {
                    tracing::warn!(%error, "the memory was not brought up to date");
                    failures += 1;
                }
                Err(ReviewError::BadAnswer(reason)) => {
                    tracing::warn!(reason, "the review was answered badly");
                    failures += 1;
                    bad_answers += 1;
                    if bad_answers == MOST_BAD_ANSWERS {
                        session_log::record("memory", "a part of the journal could not be reviewed");
                        if let Err(error) = self.journal.skip(&review) {
                            tracing::warn!(%error, "the review could not be left out");
                        }
                        (failures, bad_answers) = (0, 0);
                    }
                }
            }
        }
    }

    fn answer_review(&self, keeper: &Keeper, review: &Review) -> Result<Reviewed, ReviewError> {
        let question = Question {
            instructions: review.instructions.to_owned(),
            text: review.text.clone(),
            jpeg: None,
            schema: Some(review.schema.clone()),
        };
        let asides = keeper.asides.get();
        let on_usage = |usage: &Usage| {
            if asides.is_paid_by_use() {
                keeper.meter.add(asides.model(), usage);
            }
        };
        let answer = asides.ask(&question, &mut |_| {}, &on_usage).map_err(|error| match error {
            LocateError::Unreadable | LocateError::Stopped(_) => ReviewError::BadAnswer(error.to_string()),
            LocateError::Network(_) | LocateError::Refused(..) => ReviewError::Unanswered(error),
        })?;
        self.journal.finish(review, &answer).map_err(|error| ReviewError::BadAnswer(error.to_string()))
    }
}

/// How long to wait before the next look for something to review, after this many failures in a
/// row.
fn pause_after(failures: u32) -> Duration {
    REVIEW_EVERY.saturating_mul(2_u32.saturating_pow(failures)).min(LONGEST_PAUSE)
}

/// The tools through which the model looks into the journal, as the engine offers them.
pub fn tools() -> impl Iterator<Item = ToolSpec> {
    osd_memory::tools().into_iter().map(|tool| ToolSpec {
        name: tool.name.to_owned(),
        description: tool.description.to_owned(),
        parameters: tool.parameters,
    })
}

fn told(text: Result<String, MemoryError>) -> Option<String> {
    text.inspect_err(|error| {
        tracing::warn!(%error, "the journal could not be read");
        session_log::record("memory", "the journal could not be read");
    })
    .ok()
}

/// Which looks at the window in front are worth writing down. Places here have no address.
#[derive(Debug, Default)]
struct Attention {
    /// What was in front at the last look.
    seen: Option<Place>,
    /// What was written down last, and when.
    written: Option<(Place, Instant)>,
}

impl Attention {
    /// True when `place`, in front at `now`, should be written down: once the person stays with
    /// it, or at once when it `is_result` of what the assistant did.
    fn is_due(&mut self, place: &Place, now: Instant, is_result: bool) -> bool {
        let is_settled = self.seen.replace(place.clone()).is_some_and(|seen| seen.is_same(place));
        let is_due = is_result
            || match &self.written {
                Some((written, at)) if written.is_same(place) => now - *at >= ADDRESS_EVERY,
                Some((_, at)) => is_settled || now - *at >= RESTLESS_EVERY,
                None => is_settled,
            };
        if is_due {
            self.written = Some((place.clone(), now));
        }
        is_due
    }
}

/// What is in front, without its address, unless it is to stay private.
fn front_place() -> Option<Place> {
    let app = osd_inspect::macos::frontmost_app()?;
    // Without the Accessibility permission there are no titles, which `doctor` and the menu say.
    let title = osd_inspect::macos::front_window_title().ok().flatten();
    let is_own = u32::try_from(app.process_id).is_ok_and(|id| id == std::process::id());
    let place = Place { app: app.name, title, address: None };
    (!is_own && may_be_kept(app.bundle_id.as_deref(), &place)).then_some(place)
}

/// False for apps that hold secrets, for windows that are to leave no trace, and while nobody
/// is at work.
fn may_be_kept(bundle_id: Option<&str>, place: &Place) -> bool {
    let title = place.title.as_deref().unwrap_or_default().to_lowercase();
    !batch::is_protected_app(bundle_id)
        && !bundle_id.is_some_and(|id| NO_PLACES.contains(&id))
        && !PRIVATE_WINDOWS.iter().any(|mark| title.contains(mark))
}

#[cfg(test)]
mod tests {
    use super::{ADDRESS_EVERY, Attention, LONGEST_PAUSE, LOOK_EVERY, Place, RESTLESS_EVERY, REVIEW_EVERY};
    use super::{may_be_kept, pause_after};
    use std::time::Instant;

    fn window(app: &str, title: &str) -> Place {
        Place { app: app.to_owned(), title: Some(title.to_owned()), address: None }
    }

    #[test]
    fn a_window_is_written_down_once_the_person_stays_with_it() {
        let mut attention = Attention::default();
        let start = Instant::now();
        let (mail, chat) = (window("Mail", "Вхідні"), window("Telegram", "Саша"));
        let looks =
            [(&mail, false), (&chat, false), (&chat, true), (&chat, false), (&mail, false), (&mail, true)];
        for (number, (place, is_due)) in looks.into_iter().enumerate() {
            let now = start + LOOK_EVERY * number as u32;
            assert_eq!(attention.is_due(place, now, false), is_due, "look {number}");
        }
    }

    #[test]
    fn what_the_assistant_did_is_written_down_at_once() {
        let mut attention = Attention::default();
        assert!(attention.is_due(&window("Safari", "Пошук"), Instant::now(), true));
    }

    #[test]
    fn a_page_that_keeps_its_title_is_looked_at_now_and_then() {
        let mut attention = Attention::default();
        let (page, start) = (window("Safari", "Застосунок"), Instant::now());
        attention.is_due(&page, start, true);
        assert!(!attention.is_due(&page, start + LOOK_EVERY, false));
        assert!(attention.is_due(&page, start + ADDRESS_EVERY, false));
    }

    #[test]
    fn a_title_that_never_rests_is_written_down_once_a_minute() {
        let mut attention = Attention::default();
        let start = Instant::now();
        attention.is_due(&window("Таймер", "0 с"), start, true);
        let due = (1..=24_u32)
            .filter(|&look| {
                attention.is_due(
                    &window("Таймер", &format!("{} с", look * 5)),
                    start + LOOK_EVERY * look,
                    false,
                )
            })
            .count();
        assert_eq!(due as u64, 120 / RESTLESS_EVERY.as_secs());
    }

    #[test]
    fn a_service_that_does_not_answer_is_asked_less_and_less() {
        assert_eq!(pause_after(0), REVIEW_EVERY);
        assert_eq!(pause_after(2), REVIEW_EVERY * 4);
        assert_eq!(pause_after(u32::MAX), LONGEST_PAUSE);
    }

    #[test]
    fn private_windows_and_apps_with_secrets_are_not_kept() {
        let kept = |id: &str, title: &str| may_be_kept(Some(id), &window("App", title));
        assert!(kept("com.google.Chrome", "Оцінка - Google Chrome"));
        assert!(may_be_kept(None, &window("App", "Вікно")));
        assert!(!kept("com.google.Chrome", "Нова вкладка - Google Chrome (Анонімний перегляд)"));
        assert!(!kept("org.mozilla.firefox", "Пошта — Private Browsing"));
        assert!(!kept("com.apple.Passwords", "Паролі"));
        assert!(!kept("com.apple.loginwindow", ""));
    }
}
