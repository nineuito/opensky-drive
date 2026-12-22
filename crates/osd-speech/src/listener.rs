//! Listens to the microphone and writes down what the person says.
//!
//! The words are written down as soon as the person falls silent, before it is known whether it
//! is a pause, let alone whether they are done. By the time that is certain, they are ready.

use crate::SpeechError;
use crate::files;
use crate::parakeet::{MAX_SAMPLES, Parakeet, SAMPLE_RATE, Transcript};
use crate::priority::raise_thread_priority;
use crate::resample::Downsampler;
use crate::turns::{Change, TurnDetector, is_silence, patience_after};
use crate::voice_detector::{STEP, VoiceDetector};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

/// Samples per second the microphone's sound comes in.
const MICROPHONE_RATE: usize = 24_000;
/// Sound kept from before a turn starts, since its first letters are too soft to start it.
const LEAD: usize = SAMPLE_RATE * 2 / 5;
/// Speech this long is written down for good at the next pause, so that a long dictation is
/// not gone over again at each one.
const LONG_ENOUGH: usize = SAMPLE_RATE * 5;
/// Speech without a single pause is cut when it reaches this length, at its quietest place.
const TOO_LONG: usize = MAX_SAMPLES - SAMPLE_RATE;
/// How far back from the end that quietest place is looked for.
const CUT_WITHIN: usize = SAMPLE_RATE * 5;
/// Words the recogniser is less sure of than this are noise it made sense of.
const LEAST_CONFIDENCE: f32 = 0.35;

/// What the listener reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    /// Someone began to speak.
    Started,
    /// They paused, perhaps for good.
    Paused {
        /// All they said up to here. When this turns out to be the end, these are the words of
        /// [`Heard::Ended`]. Never empty.
        words: String,
    },
    /// They went on after a pause.
    Resumed,
    /// They are done.
    Ended {
        /// All they said. Empty when the sound held no words.
        words: String,
    },
}

/// Where the models are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Models {
    /// The folder of the speech recogniser.
    pub recogniser: PathBuf,
    /// The compiled voice detector.
    pub voice_detector: PathBuf,
}

impl Models {
    /// The models inside the folder they are downloaded to.
    pub fn inside(folder: &Path) -> Self {
        Self {
            recogniser: folder.join(files::RECOGNISER),
            voice_detector: folder.join(files::VOICE_DETECTOR).join("silero-vad-unified-v6.0.0.mlmodelc"),
        }
    }
}

enum Input {
    Sound(Vec<i16>),
    Forget,
}

/// The listener at work on its own thread. Dropping it ends the thread.
#[derive(Debug, Clone)]
pub struct Listener {
    inputs: mpsc::Sender<Input>,
}

impl Listener {
    /// Loads the models and starts listening; `on_heard` is called on the listener's thread.
    /// Returns once it can hear, which takes a second or two, and up to a minute the first
    /// time on a Mac.
    ///
    /// # Errors
    /// Returns an error when a model cannot be loaded.
    pub fn start(
        models: Models,
        mut on_heard: impl FnMut(Heard) + Send + 'static,
    ) -> Result<Self, SpeechError> {
        let (inputs, queue) = mpsc::channel();
        let (loaded, is_loaded) = mpsc::channel();
        let run = move || {
            raise_thread_priority();
            let mut ear = match LocalModels::load(&models) {
                Ok(models) => Ear::new(models),
                Err(error) => {
                    // The other end waits for this message, so it is there to take it.
                    let _ = loaded.send(Err(error));
                    return;
                }
            };
            let _ = loaded.send(Ok(()));
            while let Ok(first) = queue.recv() {
                let inputs = std::iter::once(first).chain(queue.try_iter());
                if let Err(error) = ear.take_in(inputs, &mut on_heard) {
                    tracing::error!(%error, "a piece of sound was not heard");
                }
            }
        };
        let stopped = |reason: String| SpeechError::Model { model: "listener".to_owned(), reason };
        std::thread::Builder::new()
            .name("listener".to_owned())
            .spawn(run)
            .map_err(|error| stopped(error.to_string()))?;
        is_loaded.recv().map_err(|_| stopped("it stopped while loading".to_owned()))??;
        Ok(Self { inputs })
    }

    /// Hands over the next piece of the microphone's sound, 24 kHz mono.
    pub fn hear(&self, sound: Vec<i16>) {
        // The thread ends only when the listener is dropped.
        let _ = self.inputs.send(Input::Sound(sound));
    }

    /// Drops what was heard of a turn that has not ended.
    pub fn forget(&self) {
        let _ = self.inputs.send(Input::Forget);
    }
}

/// What the ear needs from the models, so that it can be tested without them.
trait SpeechModels {
    fn probability(&mut self, step: &[f32; STEP]) -> Result<f32, SpeechError>;
    fn transcribe(&mut self, samples: &[f32]) -> Result<Transcript, SpeechError>;
    fn reset(&mut self) -> Result<(), SpeechError>;
}

struct LocalModels {
    recogniser: Parakeet,
    voice_detector: VoiceDetector,
}

impl LocalModels {
    /// Loads both, and runs the recogniser once so that the first words do not wait for it.
    fn load(models: &Models) -> Result<Self, SpeechError> {
        let recogniser = Parakeet::load(&models.recogniser)?;
        recogniser.transcribe(&[0.0; SAMPLE_RATE])?;
        Ok(Self { recogniser, voice_detector: VoiceDetector::load(&models.voice_detector)? })
    }
}

impl SpeechModels for LocalModels {
    fn probability(&mut self, step: &[f32; STEP]) -> Result<f32, SpeechError> {
        self.voice_detector.probability(step)
    }

    fn transcribe(&mut self, samples: &[f32]) -> Result<Transcript, SpeechError> {
        self.recogniser.transcribe(samples)
    }

    fn reset(&mut self) -> Result<(), SpeechError> {
        self.voice_detector.reset()
    }
}

/// Turns sound into turns and words.
struct Ear<M> {
    models: M,
    downsampler: Downsampler,
    /// Sound that does not fill a step yet.
    waiting: Vec<f32>,
    turns: TurnDetector,
    speech: Speech,
}

impl<M: SpeechModels> Ear<M> {
    fn new(models: M) -> Self {
        Self {
            models,
            downsampler: Downsampler::new(MICROPHONE_RATE, SAMPLE_RATE),
            waiting: Vec::new(),
            turns: TurnDetector::new(),
            speech: Speech::default(),
        }
    }

    /// Hears all the sound that is waiting in one go: when some of it is old already, there is
    /// no use in writing down the words before a gap that is over.
    fn take_in(
        &mut self,
        inputs: impl Iterator<Item = Input>,
        on_heard: &mut impl FnMut(Heard),
    ) -> Result<(), SpeechError> {
        let mut sound = Vec::new();
        for input in inputs {
            match input {
                Input::Sound(more) => sound.extend(more),
                Input::Forget => {
                    sound.clear();
                    self.forget()?;
                }
            }
        }
        self.hear(&sound, on_heard)
    }

    fn hear(&mut self, sound: &[i16], on_heard: &mut impl FnMut(Heard)) -> Result<(), SpeechError> {
        let sound: Vec<f32> = sound.iter().map(|sample| f32::from(*sample) / 32_768.0).collect();
        self.waiting.extend(self.downsampler.process(&sound));
        let waiting = std::mem::take(&mut self.waiting);
        let (steps, rest) = waiting.as_chunks::<STEP>();
        self.waiting = rest.to_vec();
        for (index, step) in steps.iter().enumerate() {
            self.hear_step(step, index + 1 == steps.len(), on_heard)?;
        }
        Ok(())
    }

    fn hear_step(
        &mut self,
        step: &[f32; STEP],
        is_newest: bool,
        on_heard: &mut impl FnMut(Heard),
    ) -> Result<(), SpeechError> {
        let probability = self.models.probability(step)?;
        self.speech.add(step, probability);
        match self.turns.feed(probability) {
            Some(Change::Started) => on_heard(Heard::Started),
            Some(Change::Paused) => {
                let words = match self.speech.guess.take() {
                    Some(words) => words,
                    None => self.models.transcribe(&self.speech.samples)?,
                };
                self.speech.pause(words);
                let words = self.speech.words();
                self.turns.set_patience(patience_after(&words));
                if !words.is_empty() {
                    on_heard(Heard::Paused { words });
                }
            }
            Some(Change::Ended) => {
                on_heard(Heard::Ended { words: self.speech.words() });
                self.speech = self.speech.split_after_last_word();
                // Its memory of this voice would hide a much quieter one.
                self.models.reset()?;
            }
            Some(Change::Resumed) => on_heard(Heard::Resumed),
            None if !self.turns.is_open() => self.speech.keep_lead(),
            None if self.speech.samples.len() >= TOO_LONG => {
                let rest = self.speech.split_at_quietest();
                let words = self.models.transcribe(&self.speech.samples)?;
                self.speech.commit(words, rest);
            }
            None if is_newest && self.turns.is_falling_silent() && self.speech.guess.is_none() => {
                self.speech.guess = Some(self.models.transcribe(&self.speech.samples)?);
            }
            None => {}
        }
        Ok(())
    }

    fn forget(&mut self) -> Result<(), SpeechError> {
        self.waiting.clear();
        self.turns = TurnDetector::new();
        self.speech = Speech::default();
        self.models.reset()
    }
}

/// The turn under way: the words written down so far and the sound after them.
#[derive(Debug, Default)]
struct Speech {
    /// Words that are settled.
    settled: Vec<String>,
    /// Words of `samples` up to the last pause.
    draft: String,
    /// The sound after the settled words.
    samples: Vec<f32>,
    /// How likely each step of `samples` was to be speech.
    probabilities: Vec<f32>,
    /// What `samples` say, when nothing but silence came since that was written down.
    guess: Option<Transcript>,
}

impl Speech {
    fn add(&mut self, step: &[f32; STEP], probability: f32) {
        self.samples.extend_from_slice(step);
        self.probabilities.push(probability);
        if !is_silence(probability) {
            self.guess = None;
        }
    }

    /// Between turns, keeps only the sound a turn's first letters could be in.
    fn keep_lead(&mut self) {
        let extra = (self.samples.len().saturating_sub(LEAD)) / STEP;
        self.samples.drain(..extra * STEP);
        self.probabilities.drain(..extra);
    }

    /// Takes the words of the sound up to a pause.
    fn pause(&mut self, transcript: Transcript) {
        if self.samples.len() >= LONG_ENOUGH {
            self.commit(transcript, Speech::default());
        } else {
            self.draft = words_of(transcript);
        }
    }

    /// Settles the words of the sound so far and goes on with `rest`.
    fn commit(&mut self, transcript: Transcript, rest: Speech) {
        let words = words_of(transcript);
        if !words.is_empty() {
            self.settled.push(words);
        }
        self.draft.clear();
        self.guess = None;
        self.samples = rest.samples;
        self.probabilities = rest.probabilities;
    }

    /// Cuts the sound at the step least like speech near its end, and returns what follows.
    fn split_at_quietest(&mut self) -> Speech {
        let steps = self.probabilities.len();
        let from = steps.saturating_sub(CUT_WITHIN / STEP);
        let quietest = (from..steps)
            .min_by(|a, b| self.probabilities[*a].total_cmp(&self.probabilities[*b]))
            .unwrap_or(steps);
        self.split_at(quietest)
    }

    /// Cuts off the silence at the end, where the first letters of the next turn may already be.
    fn split_after_last_word(&mut self) -> Speech {
        let quiet = self.probabilities.iter().rev().take_while(|probability| is_silence(**probability));
        self.split_at(self.probabilities.len() - quiet.count())
    }

    fn split_at(&mut self, step: usize) -> Speech {
        Speech {
            samples: self.samples.split_off(step * STEP),
            probabilities: self.probabilities.split_off(step),
            ..Speech::default()
        }
    }

    fn words(&self) -> String {
        let mut words = self.settled.clone();
        if !self.draft.is_empty() {
            words.push(self.draft.clone());
        }
        words.join(" ")
    }
}

/// The words, unless the recogniser was only guessing at a noise.
fn words_of(transcript: Transcript) -> String {
    if transcript.confidence < LEAST_CONFIDENCE { String::new() } else { transcript.text }
}

#[cfg(test)]
mod tests {
    use super::{Ear, Heard, Input, LEAD, SpeechModels, TOO_LONG};
    use crate::SpeechError;
    use crate::parakeet::Transcript;
    use crate::voice_detector::STEP;

    /// Hears a step as speech when its samples are loud, and writes down how long the sound
    /// it was given is, in whole tenths of a second.
    #[derive(Default)]
    struct FakeModels {
        confidence: Option<f32>,
        lengths: Vec<usize>,
        resets: usize,
    }

    impl SpeechModels for FakeModels {
        fn probability(&mut self, step: &[f32; STEP]) -> Result<f32, SpeechError> {
            Ok(if step[STEP / 2].abs() > 0.1 { 0.9 } else { 0.05 })
        }

        fn transcribe(&mut self, samples: &[f32]) -> Result<Transcript, SpeechError> {
            self.lengths.push(samples.len());
            Ok(Transcript {
                text: format!("piece {}.", self.lengths.len()),
                confidence: self.confidence.unwrap_or(0.9),
            })
        }

        fn reset(&mut self) -> Result<(), SpeechError> {
            self.resets += 1;
            Ok(())
        }
    }

    /// Plays `milliseconds` of a loud or silent sound in the microphone's chunks.
    fn play(ear: &mut Ear<FakeModels>, is_loud: bool, milliseconds: usize) -> Vec<Heard> {
        let mut heard = Vec::new();
        let level = if is_loud { 16_000 } else { 0 };
        for chunk in vec![level; milliseconds * 24].chunks(480) {
            assert!(ear.hear(chunk, &mut |event| heard.push(event)).is_ok());
        }
        heard
    }

    fn paused(words: &str) -> Heard {
        Heard::Paused { words: words.to_owned() }
    }

    fn ended(words: &str) -> Heard {
        Heard::Ended { words: words.to_owned() }
    }

    #[test]
    fn the_words_are_ready_when_the_turn_ends() {
        let mut ear = Ear::new(FakeModels::default());
        assert_eq!(play(&mut ear, false, 500), []);
        assert_eq!(play(&mut ear, true, 1_000), [Heard::Started]);
        assert_eq!(play(&mut ear, false, 250), [paused("piece 1.")], "before the turn ends");
        assert_eq!(play(&mut ear, false, 450), [ended("piece 1.")]);
        assert_eq!(ear.models.lengths.len(), 1);
        assert_eq!(ear.models.resets, 1, "the next voice is heard afresh");
    }

    #[test]
    fn the_words_are_written_down_before_the_silence_is_a_pause() {
        let mut ear = Ear::new(FakeModels::default());
        play(&mut ear, true, 1_000);
        assert_eq!(play(&mut ear, false, 100), []);
        assert_eq!(ear.models.lengths.len(), 1);
        assert_eq!(play(&mut ear, true, 500), [], "it was a gap between words");
        assert_eq!(play(&mut ear, false, 250), [paused("piece 2.")]);
        assert_eq!(ear.models.lengths.len(), 2);
    }

    #[test]
    fn a_listener_that_fell_behind_does_not_write_down_what_is_old() {
        let mut ear = Ear::new(FakeModels::default());
        let (loud, silent) = (vec![16_000; 24_000], vec![0; 2_400]);
        let sounds = [&loud, &silent, &loud, &silent, &loud].map(|sound| Input::Sound(sound.clone()));
        let mut heard = Vec::new();
        assert!(ear.take_in(sounds.into_iter(), &mut |event| heard.push(event)).is_ok());
        assert_eq!(heard, [Heard::Started]);
        assert!(ear.models.lengths.is_empty());
        let forgotten = [Input::Sound(silent), Input::Forget, Input::Sound(vec![0; 24_000])];
        assert!(ear.take_in(forgotten.into_iter(), &mut |event| heard.push(event)).is_ok());
        assert_eq!(heard.len(), 1, "a forgotten turn never ends");
    }

    #[test]
    fn a_turn_right_after_another_keeps_its_soft_first_letters() {
        let mut ear = Ear::new(FakeModels::default());
        play(&mut ear, true, 1_000);
        assert_eq!(play(&mut ear, false, 590), [paused("piece 1."), ended("piece 1.")]);
        play(&mut ear, true, 1_000);
        play(&mut ear, false, 250);
        let length = ear.models.lengths[1];
        assert!(length > 16_000 + 16_000 * 3 / 10, "the silence before it is heard too: {length}");
        assert!(length < 16_000 * 2, "the turn before it is not: {length}");
    }

    #[test]
    fn going_on_after_a_pause_writes_the_whole_again() {
        let mut ear = Ear::new(FakeModels::default());
        play(&mut ear, true, 1_000);
        play(&mut ear, false, 250);
        assert_eq!(play(&mut ear, true, 1_000), [Heard::Resumed]);
        assert_eq!(play(&mut ear, false, 800), [paused("piece 2."), ended("piece 2.")]);
        assert!(ear.models.lengths[1] > ear.models.lengths[0] * 2 - STEP * 4);
    }

    #[test]
    fn a_long_dictation_settles_at_its_pauses() {
        let mut ear = Ear::new(FakeModels::default());
        play(&mut ear, true, 6_000);
        play(&mut ear, false, 250);
        play(&mut ear, true, 1_000);
        assert_eq!(play(&mut ear, false, 800), [paused("piece 1. piece 2."), ended("piece 1. piece 2.")]);
        assert!(ear.models.lengths[1] < 16_000 * 2, "the settled part is not gone over again");
    }

    #[test]
    fn speech_without_a_pause_is_cut_before_the_model_loses_its_start() {
        let mut ear = Ear::new(FakeModels::default());
        play(&mut ear, true, 11_000);
        play(&mut ear, false, 40);
        play(&mut ear, true, 20_000);
        assert_eq!(play(&mut ear, false, 800).last(), Some(&ended("piece 1. piece 2. piece 3.")));
        assert!(ear.models.lengths.iter().all(|length| *length <= TOO_LONG));
        assert!((16_000 * 11..16_000 * 12).contains(&ear.models.lengths[0]), "cut at the quiet place");
    }

    #[test]
    fn the_start_of_the_first_word_is_kept_and_older_sound_is_not() {
        let mut ear = Ear::new(FakeModels::default());
        play(&mut ear, false, 5_000);
        play(&mut ear, true, 1_000);
        play(&mut ear, false, 250);
        let length = ear.models.lengths[0];
        assert!(length > 16_000 + LEAD && length < 16_000 + LEAD + 16_000 / 3, "{length}");
    }

    #[test]
    fn a_noise_the_recogniser_only_guesses_at_has_no_words() {
        let mut ear = Ear::new(FakeModels { confidence: Some(0.2), ..FakeModels::default() });
        play(&mut ear, true, 300);
        assert_eq!(play(&mut ear, false, 600), [ended("")]);
    }

    #[test]
    fn a_forgotten_turn_never_ends() {
        let mut ear = Ear::new(FakeModels::default());
        assert_eq!(play(&mut ear, true, 500), [Heard::Started]);
        assert!(ear.forget().is_ok());
        assert_eq!(play(&mut ear, false, 2_000), []);
    }
}
