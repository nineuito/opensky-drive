//! Speaks replies while they are still being written: each piece is turned into sound on a
//! thread of its own and handed over in order.

use crate::SpeechError;
use crate::language::Language;
use crate::priority::raise_thread_priority;
use crate::resample::Downsampler;
use crate::voice::{self, Voice};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;

/// Samples per second of the sound handed over.
pub const PLAYBACK_RATE: usize = 24_000;

/// What the speaker hands over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spoken {
    /// The next sound of a reply, mono at [`PLAYBACK_RATE`]. `None` when everything of the
    /// reply up to its end was handed over.
    pub sound: Option<Vec<i16>>,
    /// The number of stops when it was asked for.
    stops: u64,
}

/// Which voice to use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceChoice {
    /// The folder of the voice's models.
    pub folder: PathBuf,
    /// The voice's style, such as [`voice::STANDARD_STYLE`].
    pub style: String,
}

/// Something to say, and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// One of the [`pieces`](crate::pieces::pieces) of a text.
    pub piece: String,
    /// The language it is written in.
    pub language: Language,
    /// The voice's style.
    pub style: String,
}

struct Task {
    /// The number of stops when it was given: a later stop drops it.
    stops: u64,
    /// What to say, or `None` for the end of the reply.
    line: Option<Line>,
}

/// The speaker at work on its own thread. Dropping it ends the thread.
#[derive(Debug, Clone)]
pub struct Speaker {
    tasks: mpsc::Sender<Task>,
    stops: Arc<AtomicU64>,
}

impl Speaker {
    /// Loads the voice and gets ready to speak; `on_spoken` is called on the speaker's thread.
    /// Returns once it can speak, which takes a second or two, and up to a minute the first
    /// time on a Mac.
    ///
    /// # Errors
    /// Returns an error when the voice cannot be loaded.
    pub fn start(
        choice: VoiceChoice,
        on_spoken: impl FnMut(Spoken) + Send + 'static,
    ) -> Result<Self, SpeechError> {
        let load = move || {
            let mut voice = Voice::load(&choice.folder, &choice.style)?;
            // Run once, so that the first reply does not wait for it.
            voice.speak("Готово.", Language::Ukrainian)?;
            Ok(move |line: &Line| {
                if let Err(error) = voice.change_style(&line.style) {
                    tracing::error!(%error, "the voice stays as it is");
                }
                voice.speak(&line.piece, line.language)
            })
        };
        Self::start_with(load, on_spoken)
    }

    /// As [`Self::start`], with the voice `load` returns, which is made and used on the
    /// speaker's thread.
    fn start_with<S>(
        load: impl FnOnce() -> Result<S, SpeechError> + Send + 'static,
        mut on_spoken: impl FnMut(Spoken) + Send + 'static,
    ) -> Result<Self, SpeechError>
    where
        S: FnMut(&Line) -> Result<Vec<f32>, SpeechError>,
    {
        let (tasks, queue) = mpsc::channel::<Task>();
        let (loaded, is_loaded) = mpsc::channel();
        let stops = Arc::new(AtomicU64::new(0));
        let current = Arc::clone(&stops);
        let run = move || {
            raise_thread_priority();
            let mut speak = match load() {
                Ok(speak) => speak,
                Err(error) => {
                    // The other end waits for this message, so it is there to take it.
                    let _ = loaded.send(Err(error));
                    return;
                }
            };
            let _ = loaded.send(Ok(()));
            for task in queue {
                let is_stopped = || task.stops != current.load(Ordering::SeqCst);
                if is_stopped() {
                    continue;
                }
                let Some(line) = &task.line else {
                    on_spoken(Spoken { sound: None, stops: task.stops });
                    continue;
                };
                match speak(line) {
                    Ok(sound) if !sound.is_empty() && !is_stopped() => {
                        on_spoken(Spoken { sound: Some(for_playback(&sound)), stops: task.stops });
                    }
                    Ok(_) => {}
                    Err(error) => tracing::error!(%error, "a sentence was not spoken"),
                }
            }
        };
        let stopped = |reason: String| SpeechError::Model { model: "speaker".to_owned(), reason };
        std::thread::Builder::new()
            .name("speaker".to_owned())
            .spawn(run)
            .map_err(|error| stopped(error.to_string()))?;
        is_loaded.recv().map_err(|_| stopped("it stopped while loading".to_owned()))??;
        Ok(Self { tasks, stops })
    }

    /// Says one line after those before it.
    pub fn say(&self, line: Line) {
        self.queue(Some(line));
    }

    /// Ends the reply: a [`Spoken`] without sound follows its last one.
    pub fn finish(&self) {
        self.queue(None);
    }

    /// Drops everything not handed over yet, the end of the reply included.
    pub fn stop(&self) {
        self.stops.fetch_add(1, Ordering::SeqCst);
    }

    /// True for what was handed over just as the speaker was stopped: it is not wanted any more.
    pub fn is_stale(&self, spoken: &Spoken) -> bool {
        spoken.stops != self.stops.load(Ordering::SeqCst)
    }

    fn queue(&self, line: Option<Line>) {
        // The thread ends only when the speaker is dropped.
        let _ = self.tasks.send(Task { stops: self.stops.load(Ordering::SeqCst), line });
    }
}

/// The voice's sound at the rate and in the numbers it is played in.
fn for_playback(sound: &[f32]) -> Vec<i16> {
    Downsampler::new(voice::SAMPLE_RATE, PLAYBACK_RATE)
        .process(sound)
        .iter()
        .map(|sample| (sample.clamp(-1.0, 1.0) * 32_767.0) as i16)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Line, PLAYBACK_RATE, Speaker, Spoken};
    use crate::SpeechError;
    use crate::language::Language;
    use std::sync::mpsc;
    use std::time::Duration;

    const PATIENCE: Duration = Duration::from_secs(10);

    /// A speaker whose voice hums for a tenth of a second for each letter, and waits for a
    /// word through `is_allowed` before each piece.
    fn hummer(is_allowed: mpsc::Receiver<()>) -> Result<(Speaker, mpsc::Receiver<Spoken>), SpeechError> {
        let (sender, spoken) = mpsc::channel();
        let hum = move |line: &Line| {
            let _ = is_allowed.recv_timeout(PATIENCE);
            Ok(vec![0.5; line.piece.chars().count() * 4_410])
        };
        let speaker = Speaker::start_with(
            move || Ok(hum),
            move |event| {
                let _ = sender.send(event);
            },
        )?;
        Ok((speaker, spoken))
    }

    fn line(piece: &str) -> Line {
        Line { piece: piece.to_owned(), language: Language::Ukrainian, style: "F1".to_owned() }
    }

    /// The seconds of the next sound handed over, or `None` at the end of the reply.
    fn next(spoken: &mpsc::Receiver<Spoken>) -> Result<Option<f32>, mpsc::RecvTimeoutError> {
        let sound = spoken.recv_timeout(PATIENCE)?.sound;
        Ok(sound.map(|sound| sound.len() as f32 / PLAYBACK_RATE as f32))
    }

    #[test]
    fn pieces_are_spoken_in_order_and_then_the_reply_ends() -> Result<(), SpeechError> {
        let (allow, is_allowed) = mpsc::channel();
        let (speaker, spoken) = hummer(is_allowed)?;
        speaker.say(line("один"));
        speaker.say(line("двадцять"));
        speaker.finish();
        let _ = (allow.send(()), allow.send(()));
        assert_eq!(next(&spoken), Ok(Some(0.4)));
        assert_eq!(next(&spoken), Ok(Some(0.8)));
        assert_eq!(next(&spoken), Ok(None));
        Ok(())
    }

    #[test]
    fn a_stop_drops_what_was_not_handed_over() -> Result<(), SpeechError> {
        let (allow, is_allowed) = mpsc::channel();
        let (speaker, spoken) = hummer(is_allowed)?;
        speaker.say(line("один"));
        speaker.say(line("два"));
        speaker.finish();
        std::thread::sleep(Duration::from_millis(50));
        speaker.stop();
        speaker.say(line("п'ять"));
        speaker.finish();
        let _ = (allow.send(()), allow.send(()));
        assert_eq!(next(&spoken), Ok(Some(0.5)));
        assert_eq!(next(&spoken), Ok(None));
        Ok(())
    }

    #[test]
    fn what_was_handed_over_before_a_stop_is_known_to_be_stale() -> Result<(), SpeechError> {
        let (allow, is_allowed) = mpsc::channel();
        let (speaker, spoken) = hummer(is_allowed)?;
        speaker.say(line("один"));
        let _ = allow.send(());
        let early = spoken.recv_timeout(PATIENCE).ok();
        assert_eq!(early.as_ref().map(|early| speaker.is_stale(early)), Some(false));
        speaker.stop();
        assert_eq!(early.as_ref().map(|early| speaker.is_stale(early)), Some(true));
        Ok(())
    }

    #[test]
    fn a_voice_that_cannot_be_loaded_is_an_error() {
        let failure = SpeechError::ModelMissing("voice".into());
        let expected = failure.clone();
        let load = move || Err::<fn(&Line) -> Result<Vec<f32>, SpeechError>, _>(failure);
        let speaker = Speaker::start_with(load, |_| {});
        assert_eq!(speaker.err(), Some(expected));
    }
}
