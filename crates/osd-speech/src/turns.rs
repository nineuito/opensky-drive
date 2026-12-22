//! Decides when the person starts and stops speaking, and how long a silence has to last
//! before it means they are done.

use std::time::Duration;

/// How long one judged step of sound lasts.
pub const STEP_TIME: Duration = Duration::from_millis(32);

/// A step this likely to be speech starts a turn, or carries one on after a pause.
const SPEECH: f32 = 0.6;
/// A step less likely than this is silence. Between the two, whatever was going on goes on.
const SILENCE: f32 = 0.35;
/// Speech steps in a row that start a turn: a click or a cough is shorter.
const STEPS_TO_START: u32 = 3;
/// Speech steps in a row that end a pause.
const STEPS_TO_RESUME: u32 = 2;
/// Silent steps in a row that make a pause: about 160 ms, longer than the gap between words.
const STEPS_TO_PAUSE: u32 = 5;
/// Silent steps in a row that may become a pause. A shorter gap is inside a word.
const STEPS_TO_FALL_SILENT: u32 = 2;

/// The silence that ends a turn without words: it was a noise.
const NO_WORDS: Duration = Duration::from_millis(350);
/// The silence that ends a turn when the words sound finished. The answer is asked for at the
/// pause and takes longer than this to come, so waiting costs the person nothing.
const FINISHED: Duration = Duration::from_millis(550);
/// The silence that ends a turn when it is not clear whether more is coming.
const UNCLEAR: Duration = Duration::from_millis(800);
/// The silence that ends a turn whose last word promises more, such as "and".
const UNFINISHED: Duration = Duration::from_millis(1_600);

/// Words a sentence does not end with, in Ukrainian, Russian and English: after one of them
/// the person is only looking for the next word.
const PROMISE_MORE: &[&str] = &[
    "і",
    "й",
    "та",
    "а",
    "але",
    "або",
    "чи",
    "що",
    "шо",
    "щоб",
    "шоб",
    "як",
    "який",
    "яка",
    "яке",
    "які",
    "де",
    "коли",
    "якщо",
    "бо",
    "тому",
    "в",
    "у",
    "на",
    "до",
    "з",
    "зі",
    "із",
    "від",
    "для",
    "про",
    "за",
    "під",
    "над",
    "по",
    "при",
    "без",
    "через",
    "між",
    "це",
    "цей",
    "цю",
    "ця",
    "ну",
    "типу",
    "тіпа",
    "значить",
    "короче",
    "коротше",
    "и",
    "но",
    "или",
    "что",
    "чтобы",
    "как",
    "когда",
    "если",
    "потому",
    "к",
    "с",
    "от",
    "из",
    "о",
    "об",
    "под",
    "типа",
    "этот",
    "эту",
    "это",
    "and",
    "or",
    "but",
    "so",
    "because",
    "that",
    "to",
    "the",
    "a",
    "an",
    "of",
    "in",
    "on",
    "with",
    "for",
    "from",
    "my",
    "if",
    "um",
    "uh",
];

/// What changed in the sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// Someone began to speak.
    Started,
    /// They paused, perhaps for good.
    Paused,
    /// They went on after a pause.
    Resumed,
    /// The silence lasted long enough: they are done.
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Quiet,
    Speaking,
    Paused,
}

/// Follows the sound step by step.
#[derive(Debug)]
pub struct TurnDetector {
    state: State,
    /// Speech steps in a row.
    voiced: u32,
    /// Silent steps in a row.
    silent: u32,
    patience: Duration,
}

impl Default for TurnDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl TurnDetector {
    /// A detector that has heard nothing.
    pub fn new() -> Self {
        Self { state: State::Quiet, voiced: 0, silent: 0, patience: UNCLEAR }
    }

    /// Takes the likelihood of speech in the next step.
    pub fn feed(&mut self, probability: f32) -> Option<Change> {
        if probability >= SPEECH {
            self.voiced += 1;
            self.silent = 0;
        } else if is_silence(probability) {
            self.voiced = 0;
            self.silent += 1;
        }
        let (state, change) = match self.state {
            State::Quiet if self.voiced >= STEPS_TO_START => (State::Speaking, Change::Started),
            State::Speaking if self.silent >= STEPS_TO_PAUSE => (State::Paused, Change::Paused),
            State::Paused if self.voiced >= STEPS_TO_RESUME => (State::Speaking, Change::Resumed),
            State::Paused if STEP_TIME * self.silent >= self.patience => (State::Quiet, Change::Ended),
            _ => return None,
        };
        self.state = state;
        self.patience = UNCLEAR;
        Some(change)
    }

    /// Sets how much silence in all ends the turn from the pause under way.
    pub fn set_patience(&mut self, patience: Duration) {
        self.patience = patience;
    }

    /// True when the silence so far may become a pause, but could still be a gap between words.
    pub fn is_falling_silent(&self) -> bool {
        self.state == State::Speaking && self.silent >= STEPS_TO_FALL_SILENT
    }

    /// True while a turn is under way, pauses included.
    pub fn is_open(&self) -> bool {
        self.state != State::Quiet
    }
}

/// True when a step this likely to be speech is silence.
pub fn is_silence(probability: f32) -> bool {
    probability < SILENCE
}

/// The silence that should end a turn after these words: short after a finished sentence, so
/// that the answer comes at once, and long when the last word promises more. A sound that held
/// no words was noise, and is over as soon as it stops.
pub fn patience_after(words: &str) -> Duration {
    let words = words.trim();
    let last: String = words
        .split_whitespace()
        .next_back()
        .unwrap_or_default()
        .chars()
        .filter(|letter| letter.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    if last.is_empty() {
        return NO_WORDS;
    }
    // A question can end with any word: "Що це?"
    if words.ends_with(['!', '?']) {
        return FINISHED;
    }
    let is_cut_short = words.ends_with([',', '-', ':']) || words.ends_with("...");
    if is_cut_short || PROMISE_MORE.contains(&last.as_str()) {
        return UNFINISHED;
    }
    if words.ends_with('.') { FINISHED } else { UNCLEAR }
}

#[cfg(test)]
mod tests {
    use super::{Change, FINISHED, NO_WORDS, STEP_TIME, TurnDetector, UNCLEAR, UNFINISHED, patience_after};

    /// Feeds `count` equal steps and returns what changed.
    fn feed(turns: &mut TurnDetector, probability: f32, count: u32) -> Vec<Change> {
        (0..count).filter_map(|_| turns.feed(probability)).collect()
    }

    #[test]
    fn a_turn_starts_pauses_and_ends() {
        let mut turns = TurnDetector::new();
        assert_eq!(feed(&mut turns, 0.9, 20), [Change::Started]);
        assert!(turns.is_open());
        assert_eq!(feed(&mut turns, 0.1, 5), [Change::Paused]);
        assert_eq!(feed(&mut turns, 0.1, 30), [Change::Ended]);
        assert!(!turns.is_open());
    }

    #[test]
    fn silence_is_noticed_before_it_is_a_pause() {
        let mut turns = TurnDetector::new();
        feed(&mut turns, 0.9, 20);
        assert_eq!(feed(&mut turns, 0.1, 1), []);
        assert!(!turns.is_falling_silent());
        assert_eq!(feed(&mut turns, 0.1, 1), []);
        assert!(turns.is_falling_silent());
        feed(&mut turns, 0.9, 1);
        assert!(!turns.is_falling_silent());
    }

    #[test]
    fn a_click_does_not_start_a_turn() {
        let mut turns = TurnDetector::new();
        assert_eq!(feed(&mut turns, 0.95, 2), []);
        assert_eq!(feed(&mut turns, 0.1, 10), []);
        assert_eq!(feed(&mut turns, 0.95, 2), []);
    }

    #[test]
    fn going_on_after_a_pause_keeps_the_turn() {
        let mut turns = TurnDetector::new();
        feed(&mut turns, 0.9, 10);
        assert_eq!(feed(&mut turns, 0.1, 8), [Change::Paused]);
        assert_eq!(feed(&mut turns, 0.9, 10), [Change::Resumed]);
        assert_eq!(feed(&mut turns, 0.1, 40), [Change::Paused, Change::Ended]);
    }

    #[test]
    fn a_gap_between_words_is_not_a_pause() {
        let mut turns = TurnDetector::new();
        feed(&mut turns, 0.9, 10);
        assert_eq!(feed(&mut turns, 0.1, 4), []);
        assert_eq!(feed(&mut turns, 0.9, 10), []);
    }

    #[test]
    fn a_doubtful_step_changes_nothing() {
        let mut turns = TurnDetector::new();
        feed(&mut turns, 0.9, 10);
        feed(&mut turns, 0.1, 4);
        assert_eq!(feed(&mut turns, 0.45, 10), []);
        assert_eq!(turns.feed(0.1), Some(Change::Paused));
    }

    #[test]
    fn the_patience_set_during_a_pause_decides_when_the_turn_ends() {
        for patience in [FINISHED, UNFINISHED] {
            let mut turns = TurnDetector::new();
            feed(&mut turns, 0.9, 10);
            feed(&mut turns, 0.1, 5);
            turns.set_patience(patience);
            let steps = (0..).take_while(|_| turns.feed(0.1).is_none()).count() + 6;
            let silence = STEP_TIME * u32::try_from(steps).unwrap_or(0);
            assert!(silence >= patience && silence < patience + STEP_TIME, "{silence:?} for {patience:?}");
        }
    }

    #[test]
    fn a_finished_sentence_gets_a_quick_answer() {
        for words in ["Відкрий мені хром.", "Что там упало?", "Stop!", "Запуш все на GitHub.", "Що це?"]
        {
            assert_eq!(patience_after(words), FINISHED, "{words}");
        }
    }

    #[test]
    fn a_last_word_that_promises_more_is_waited_for() {
        for words in
            ["Відкрий мені хром і", "Скинь ссылку на", "Коротше.", "Open the", "Ну, це...", "Відкрий,"]
        {
            assert_eq!(patience_after(words), UNFINISHED, "{words}");
        }
    }

    #[test]
    fn words_without_an_ending_get_some_time() {
        assert_eq!(patience_after("Відкрий таблицю"), UNCLEAR);
    }

    #[test]
    fn noise_is_not_waited_for() {
        assert_eq!(patience_after(""), NO_WORDS);
        assert_eq!(patience_after(" ... "), NO_WORDS);
    }
}
