//! Speaks Ukrainian, Russian and English with Supertonic 3, on the Neural Engine.

use crate::SpeechError;
use crate::coreml::{Inputs, Model, Tensor, Units};
use crate::language::Language;
use objc2_foundation::NSString;
use rand::rngs::SmallRng;
use rand::{RngExt, SeedableRng};
use serde::Deserialize;
use std::f32::consts::TAU;
use std::path::{Path, PathBuf};

/// Samples per second of the speech.
pub const SAMPLE_RATE: usize = 44_100;
/// The voice used unless another is chosen.
pub const STANDARD_STYLE: &str = "F1";
/// Every voice there is: women's voices begin with an F, men's with an M.
pub const STYLES: [&str; 10] = ["F1", "F2", "F3", "F4", "F5", "M1", "M2", "M3", "M4", "M5"];

/// Letters the model reads at once, language marks included.
const LETTERS: usize = 128;
/// Ticks of speech the model draws at once, each [`TICK`] samples long: almost nine seconds.
const TICKS: usize = 128;
const TICK: usize = 512 * 6;
/// Numbers that describe one tick.
const TICK_WIDTH: usize = 144;
const STYLE_SHAPE: [usize; 3] = [1, 50, 256];
const PACE_SHAPE: [usize; 3] = [1, 8, 16];
/// Times the model goes over the noise until it is speech. More sounds no better.
const PASSES: u8 = 8;
/// How much faster than the model's own pace it speaks.
const SPEED: f32 = 1.12;

/// Quieter than this, a sample is silence.
const LOUD_ENOUGH: f32 = 0.004;
/// Sound kept before the first sample that is loud enough, so a soft consonant is not cut.
const SOFT_START: usize = SAMPLE_RATE / 50;
/// Silence left after the last word.
const BREATH: usize = SAMPLE_RATE * 3 / 20;

/// The loaded voice.
pub struct Voice {
    pace: Model,
    reader: Model,
    painter: Model,
    vocoder: Model,
    /// The model's number for each letter, by its place in Unicode; negative for a letter it
    /// does not know.
    letters: Vec<i32>,
    folder: PathBuf,
    style: Style,
}

/// How the voice sounds.
struct Style {
    name: String,
    sound: Tensor,
    pace: Tensor,
}

impl Style {
    fn read(folder: &Path, name: &str) -> Result<Self, SpeechError> {
        let file: StyleFile = read_json(&folder.join("voice_styles").join(format!("{name}.json")))?;
        Ok(Self {
            name: name.to_owned(),
            sound: file.style_ttl.tensor(&STYLE_SHAPE)?,
            pace: file.style_dp.tensor(&PACE_SHAPE)?,
        })
    }
}

impl Voice {
    /// Loads the voice from its folder, speaking in one of its [`STYLES`].
    ///
    /// # Errors
    /// Returns an error when a file is missing or Core ML refuses a model.
    pub fn load(folder: &Path, style: &str) -> Result<Self, SpeechError> {
        let painter = folder.join("VectorEstimatorVariants").join("VectorEstimator_v2_L128_int8.mlmodelc");
        Ok(Self {
            pace: Model::load(&folder.join("DurationPredictor_v2.mlmodelc"), Units::Cpu)?,
            reader: Model::load(&folder.join("TextEncoder_v2.mlmodelc"), Units::NeuralEngine)?,
            painter: Model::load(&painter, Units::NeuralEngine)?,
            vocoder: Model::load(&folder.join("Vocoder.mlmodelc"), Units::NeuralEngine)?,
            letters: read_json(&folder.join("unicode_indexer.json"))?,
            folder: folder.to_owned(),
            style: Style::read(folder, style)?,
        })
    }

    /// Goes on in another style, unless it is the one it speaks in.
    ///
    /// # Errors
    /// Returns an error when there is no such style; the voice then stays as it was.
    pub fn change_style(&mut self, name: &str) -> Result<(), SpeechError> {
        if name != self.style.name {
            self.style = Style::read(&self.folder, name)?;
        }
        Ok(())
    }

    /// Says one of the [`pieces`](crate::pieces::pieces) of a text. Returns samples from -1 to 1 at [`SAMPLE_RATE`],
    /// none when there is nothing to say.
    ///
    /// # Errors
    /// Returns an error when a model fails to run.
    pub fn speak(&self, piece: &str, language: Language) -> Result<Vec<f32>, SpeechError> {
        let numbers = self.numbers_of(piece, language);
        if numbers.is_empty() {
            return Ok(Vec::new());
        }
        objc2::rc::autoreleasepool(|_| self.speak_numbers(&numbers))
    }

    /// The numbers of the letters, between the marks of their language.
    fn numbers_of(&self, text: &str, language: Language) -> Vec<i32> {
        let text = readable(text);
        if !text.chars().any(char::is_alphanumeric) {
            return Vec::new();
        }
        let code = language.code();
        let ending = if text.ends_with(['.', '!', '?', ',', ';', ':']) { "" } else { "." };
        let marked = NSString::from_str(&format!("<{code}>{text}{ending}</{code}>"));
        // The model knows "й" as "и" and its mark apart.
        marked
            .decomposedStringWithCompatibilityMapping()
            .to_string()
            .chars()
            .filter_map(|letter| self.letters.get(letter as usize).copied())
            .filter(|number| *number >= 0)
            .take(LETTERS)
            .collect()
    }

    fn speak_numbers(&self, numbers: &[i32]) -> Result<Vec<f32>, SpeechError> {
        let mut text = Tensor::integers(&[1, LETTERS])?;
        text.fill_integers(numbers);
        let mut text_mask = Tensor::floats(&[1, 1, LETTERS])?;
        text_mask.fill(&vec![1.0; numbers.len()]);

        let paced = self.pace.run(&Inputs::new(&[
            ("text_ids", &text),
            ("style_dp", &self.style.pace),
            ("text_mask", &text_mask),
        ])?)?;
        let samples = (paced.tensor("duration")?.first_float() / SPEED * SAMPLE_RATE as f32) as usize;
        let samples = samples.min(TICKS * TICK);
        let ticks = samples.div_ceil(TICK);

        let read = self.reader.run(&Inputs::new(&[
            ("text_ids", &text),
            ("style_ttl", &self.style.sound),
            ("text_mask", &text_mask),
        ])?)?;
        let meaning = read.tensor("text_emb")?;

        let mut mask = Tensor::floats(&[1, 1, TICKS])?;
        mask.fill(&vec![1.0; ticks]);
        let mut passes = Tensor::floats(&[1])?;
        passes.fill(&[f32::from(PASSES)]);
        let mut pass = Tensor::floats(&[1])?;
        let mut picture = Tensor::floats(&[1, TICK_WIDTH, TICKS])?;
        picture.fill(&noise(ticks));
        for number in 0..PASSES {
            pass.fill(&[f32::from(number)]);
            let painted = self.painter.run(&Inputs::new(&[
                ("noisy_latent", &picture),
                ("text_emb", &meaning),
                ("style_ttl", &self.style.sound),
                ("latent_mask", &mask),
                ("text_mask", &text_mask),
                ("current_step", &pass),
                ("total_step", &passes),
            ])?)?;
            picture = painted.tensor("denoised_latent")?;
        }

        let mut sound = self.vocoder.run(&Inputs::new(&[("latent", &picture)])?)?.tensor("wav")?.to_floats();
        sound.truncate(samples);
        trim_silence(&mut sound);
        Ok(sound)
    }
}

/// Cuts the silence the model puts around its words, a third of a second on each side, so
/// that they are heard sooner. A breath of it stays at the end, before the next sentence.
fn trim_silence(sound: &mut Vec<f32>) {
    let is_heard = |sample: &f32| sample.abs() > LOUD_ENOUGH;
    let Some(last) = sound.iter().rposition(is_heard) else {
        return sound.clear();
    };
    sound.truncate(last + BREATH);
    let first = sound.iter().position(is_heard).unwrap_or(0);
    sound.drain(..first.saturating_sub(SOFT_START));
}

/// The noise speech is drawn from, silent after the first `ticks`. It is the same each time,
/// so the voice does not change from one sentence to the next.
fn noise(ticks: usize) -> Vec<f32> {
    let mut random = SmallRng::seed_from_u64(7);
    let mut normal = || {
        let (radius, angle): (f32, f32) = (random.random(), random.random());
        (-2.0 * (1.0 - radius).ln()).sqrt() * (angle * TAU).cos()
    };
    let mut noise = vec![0.0; TICK_WIDTH * TICKS];
    for row in noise.as_chunks_mut::<TICKS>().0 {
        row[..ticks].fill_with(&mut normal);
    }
    noise
}

/// The text without what is not read aloud: marks of formatting, pictures and brackets.
fn readable(text: &str) -> String {
    let text: String = text
        .chars()
        .filter_map(|letter| match letter {
            '\u{2010}'..='\u{2015}' => Some('-'),
            '«' | '»' | '“' | '”' | '„' => Some('"'),
            '‘' | '’' | 'ʼ' | '`' | '´' => Some('\''),
            '_' | '[' | ']' | '{' | '}' | '|' | '/' | '\\' | '#' | '~' | '<' | '>' | '=' | '^' => Some(' '),
            '*' | '\u{200d}' | '\u{fe0f}' | '\u{2190}'..='\u{2bff}' | '\u{1f000}'..='\u{1faff}' => None,
            letter => Some(letter),
        })
        .collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Deserialize)]
struct StyleFile {
    style_ttl: StyleNumbers,
    style_dp: StyleNumbers,
}

#[derive(Deserialize)]
struct StyleNumbers {
    data: Vec<Vec<Vec<f32>>>,
}

impl StyleNumbers {
    fn tensor(self, shape: &[usize; 3]) -> Result<Tensor, SpeechError> {
        let mut tensor = Tensor::floats(shape)?;
        tensor.fill(&self.data.concat().concat());
        Ok(tensor)
    }
}

fn read_json<T: for<'json> Deserialize<'json>>(path: &Path) -> Result<T, SpeechError> {
    let bytes = std::fs::read(path).map_err(|_| SpeechError::ModelMissing(path.to_owned()))?;
    serde_json::from_slice(&bytes).map_err(|error| SpeechError::Model {
        model: path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
        reason: error.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::{BREATH, SOFT_START, TICK_WIDTH, TICKS, noise, readable, trim_silence};

    #[test]
    fn what_is_not_read_aloud_is_left_out() {
        assert_eq!(readable("**Готово** ✅ – `main.rs` у «src/app»"), "Готово - 'main.rs' у \"src app\"");
    }

    #[test]
    fn words_are_heard_at_once_and_followed_by_a_breath() {
        let quiet = [0.001; 20_000];
        let mut sound = [quiet.as_slice(), &[0.5; 1_000], &quiet].concat();
        trim_silence(&mut sound);
        assert_eq!(sound.len(), SOFT_START + 1_000 + BREATH - 1);
        assert_eq!(sound[SOFT_START], 0.5);
        let mut nothing = quiet.to_vec();
        trim_silence(&mut nothing);
        assert!(nothing.is_empty());
    }

    #[test]
    fn the_noise_is_normal_and_ends_with_the_speech() {
        let noise = noise(50);
        let spoken: Vec<f32> = noise.chunks(TICKS).flat_map(|row| row[..50].to_vec()).collect();
        let mean = spoken.iter().sum::<f32>() / spoken.len() as f32;
        let spread = spoken.iter().map(|value| value * value).sum::<f32>() / spoken.len() as f32;
        assert!(mean.abs() < 0.03 && (spread - 1.0).abs() < 0.05, "{mean} {spread}");
        assert_eq!(noise.len(), TICK_WIDTH * TICKS);
        assert!(noise.chunks(TICKS).all(|row| row[50..].iter().all(|value| *value == 0.0)));
    }
}
