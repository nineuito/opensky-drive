//! Speech to text with Parakeet TDT v3, on the Neural Engine.
//!
//! The model takes no language setting: it writes each word in the language it was said in, so
//! a sentence that mixes Ukrainian, Russian and English comes out as it was spoken.

use crate::SpeechError;
use crate::coreml::{Inputs, Model, Tensor, Units};
use std::path::Path;

/// Samples per second the model hears.
pub const SAMPLE_RATE: usize = 16_000;
/// The most samples one transcription takes: 15 seconds, the model's fixed window.
pub const MAX_SAMPLES: usize = 15 * SAMPLE_RATE;
/// Shortest audio worth transcribing, in samples: less than two encoder frames says nothing.
const MIN_SAMPLES: usize = SAMPLE_RATE / 5;

const ENCODER_WIDTH: usize = 1024;
const PREDICTOR_WIDTH: usize = 640;
const PREDICTOR_LAYERS: usize = 2;
/// The token that means "nothing new here"; it also starts every transcription.
const BLANK: usize = 8192;
/// The most tokens written at one frame before moving on, so a confused model cannot loop.
const MAX_TOKENS_PER_FRAME: usize = 10;

/// A piece of recognised speech.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Transcript {
    /// What was said, with punctuation. Empty when nothing was.
    pub text: String,
    /// How sure the model was of its words, from 0 to 1.
    pub confidence: f32,
}

/// The loaded recogniser.
pub struct Parakeet {
    preprocessor: Model,
    encoder: Model,
    predictor: Model,
    joint: Model,
    vocabulary: Vec<String>,
}

impl Parakeet {
    /// Loads the recogniser from its folder. The first load on a Mac can take a minute.
    ///
    /// # Errors
    /// Returns an error when a file is missing or Core ML refuses a model.
    pub fn load(folder: &Path) -> Result<Self, SpeechError> {
        Ok(Self {
            preprocessor: Model::load(&folder.join("Preprocessor.mlmodelc"), Units::Cpu)?,
            encoder: Model::load(&folder.join("Encoder_v2.mlmodelc"), Units::NeuralEngine)?,
            predictor: Model::load(&folder.join("Decoder.mlmodelc"), Units::NeuralEngine)?,
            joint: Model::load(&folder.join("JointDecisionv3.mlmodelc"), Units::NeuralEngine)?,
            vocabulary: vocabulary(&folder.join("parakeet_vocab.json"))?,
        })
    }

    /// Writes down what is said in `samples`, mono at [`SAMPLE_RATE`]. Only the first
    /// [`MAX_SAMPLES`] are heard.
    ///
    /// # Errors
    /// Returns an error when a model fails to run.
    pub fn transcribe(&self, samples: &[f32]) -> Result<Transcript, SpeechError> {
        if samples.len() < MIN_SAMPLES {
            return Ok(Transcript::default());
        }
        objc2::rc::autoreleasepool(|_| {
            let samples = &samples[..samples.len().min(MAX_SAMPLES)];
            let frames = self.encode(samples)?;
            self.decode(&frames)
        })
    }

    fn encode(&self, samples: &[f32]) -> Result<Frames, SpeechError> {
        let mut audio = Tensor::floats(&[1, MAX_SAMPLES])?;
        audio.fill(samples);
        let length = Tensor::integer(1, i32::try_from(samples.len()).unwrap_or(i32::MAX))?;
        let sound =
            self.preprocessor.run(&Inputs::new(&[("audio_signal", &audio), ("audio_length", &length)])?)?;
        let encoded = self.encoder.run(&Inputs::new(&[
            ("mel", &sound.tensor("mel")?),
            ("mel_length", &sound.tensor("mel_length")?),
        ])?)?;
        let count = usize::try_from(encoded.tensor("encoder_length")?.first_integer()).unwrap_or(0);
        Ok(Frames::new(&encoded.tensor("encoder")?.to_floats(), count))
    }

    fn decode(&self, frames: &Frames) -> Result<Transcript, SpeechError> {
        let mut predictor = Predictor::new(&self.predictor)?;
        let mut encoder_step = Tensor::floats(&[1, ENCODER_WIDTH, 1])?;
        let mut predictor_step = Tensor::floats(&[1, PREDICTOR_WIDTH, 1])?;
        let inputs = Inputs::new(&[("encoder_step", &encoder_step), ("decoder_step", &predictor_step)])?;
        predictor_step.fill(&predictor.advance(BLANK)?);

        let mut writer = Writer::default();
        while let Some(frame) = frames.get(writer.frame) {
            encoder_step.fill(frame);
            let decision = self.joint.run(&inputs)?;
            let token = usize::try_from(decision.tensor("token_id")?.first_integer()).unwrap_or(BLANK);
            let skip = usize::try_from(decision.tensor("duration")?.first_integer()).unwrap_or(0);
            let probability = decision.tensor("token_prob")?.first_float();
            if writer.take(token, skip, probability) {
                predictor_step.fill(&predictor.advance(token)?);
            }
        }
        Ok(writer.finish(&self.vocabulary))
    }
}

/// The encoder's output, one row of [`ENCODER_WIDTH`] numbers for each frame.
struct Frames {
    values: Vec<f32>,
}

impl Frames {
    /// Turns the encoder's channel-by-frame output around and keeps the first `count` frames.
    fn new(output: &[f32], count: usize) -> Self {
        let width = output.len() / ENCODER_WIDTH;
        let count = count.min(width);
        let mut values = vec![0.0; count * ENCODER_WIDTH];
        for (frame, row) in values.as_chunks_mut::<ENCODER_WIDTH>().0.iter_mut().enumerate() {
            for (channel, value) in row.iter_mut().enumerate() {
                *value = output[channel * width + frame];
            }
        }
        Self { values }
    }

    fn get(&self, frame: usize) -> Option<&[f32; ENCODER_WIDTH]> {
        self.values.as_chunks().0.get(frame)
    }
}

/// The part of the model that knows which words came before.
struct Predictor<'model> {
    model: &'model Model,
    token: Tensor,
    length: Tensor,
    hidden: Tensor,
    cell: Tensor,
}

impl<'model> Predictor<'model> {
    fn new(model: &'model Model) -> Result<Self, SpeechError> {
        let state = [PREDICTOR_LAYERS, 1, PREDICTOR_WIDTH];
        Ok(Self {
            model,
            token: Tensor::integer(2, 0)?,
            length: Tensor::integer(1, 1)?,
            hidden: Tensor::floats(&state)?,
            cell: Tensor::floats(&state)?,
        })
    }

    /// Tells it that `token` was written; returns what it expects next.
    fn advance(&mut self, token: usize) -> Result<Vec<f32>, SpeechError> {
        self.token.set_integer(i32::try_from(token).unwrap_or(0));
        let output = self.model.run(&Inputs::new(&[
            ("targets", &self.token),
            ("target_length", &self.length),
            ("h_in", &self.hidden),
            ("c_in", &self.cell),
        ])?)?;
        self.hidden = output.tensor("h_out")?;
        self.cell = output.tensor("c_out")?;
        Ok(output.tensor("decoder")?.to_floats())
    }
}

/// Follows the model's decisions through the frames and collects the tokens.
#[derive(Debug, Default)]
struct Writer {
    /// The frame to look at next.
    frame: usize,
    written_here: usize,
    tokens: Vec<usize>,
    probability: f32,
}

impl Writer {
    /// Takes one decision: write `token` and move on by `skip` frames. True when a token was
    /// written, so the predictor must hear of it.
    fn take(&mut self, token: usize, skip: usize, probability: f32) -> bool {
        let is_word = token != BLANK;
        if is_word {
            self.tokens.push(token);
            self.probability += probability.clamp(0.0, 1.0);
            self.written_here += 1;
        }
        // Staying on a frame is only for writing more there, and not for ever.
        let must_move = !is_word || self.written_here >= MAX_TOKENS_PER_FRAME;
        let step = if must_move { skip.max(1) } else { skip };
        if step > 0 {
            self.frame += step;
            self.written_here = 0;
        }
        is_word
    }

    fn finish(self, vocabulary: &[String]) -> Transcript {
        if self.tokens.is_empty() {
            return Transcript::default();
        }
        Transcript {
            text: text_of(&self.tokens, vocabulary),
            confidence: self.probability / self.tokens.len() as f32,
        }
    }
}

/// Joins word pieces; `▁` marks the start of a word. The model's own marks, such as `<unk>`
/// for a sound it could not spell, are not words.
fn text_of(tokens: &[usize], vocabulary: &[String]) -> String {
    let pieces: String = tokens
        .iter()
        .filter_map(|token| vocabulary.get(*token))
        .filter(|piece| !(piece.starts_with('<') && piece.ends_with('>')))
        .map(String::as_str)
        .collect();
    pieces.replace('▁', " ").trim().to_owned()
}

/// Reads the word pieces, which the file keys by token number.
fn vocabulary(path: &Path) -> Result<Vec<String>, SpeechError> {
    let unreadable = |reason: String| SpeechError::Model { model: "vocabulary".to_owned(), reason };
    let bytes = std::fs::read(path).map_err(|_| SpeechError::ModelMissing(path.to_owned()))?;
    let pieces: std::collections::HashMap<String, String> =
        serde_json::from_slice(&bytes).map_err(|error| unreadable(error.to_string()))?;
    let mut vocabulary = vec![String::new(); BLANK];
    for (token, piece) in pieces {
        let token: usize = token.parse().map_err(|_| unreadable(format!("bad token number {token}")))?;
        if let Some(slot) = vocabulary.get_mut(token) {
            *slot = piece;
        }
    }
    Ok(vocabulary)
}

#[cfg(test)]
mod tests {
    use super::{BLANK, ENCODER_WIDTH, Frames, MAX_TOKENS_PER_FRAME, Writer, text_of};

    fn vocabulary() -> Vec<String> {
        ["▁від", "крий", "▁GitHub", ",", "<unk>"].map(str::to_owned).to_vec()
    }

    #[test]
    fn word_pieces_join_into_words() {
        assert_eq!(text_of(&[0, 1, 3, 2, 4], &vocabulary()), "відкрий, GitHub");
    }

    #[test]
    fn a_blank_always_moves_on() {
        let mut writer = Writer::default();
        assert!(!writer.take(BLANK, 0, 0.9));
        assert_eq!(writer.frame, 1);
        assert!(!writer.take(BLANK, 4, 0.9));
        assert_eq!(writer.frame, 5);
        assert_eq!(writer.finish(&vocabulary()).text, "");
    }

    #[test]
    fn several_pieces_can_be_written_at_one_frame() {
        let mut writer = Writer::default();
        assert!(writer.take(0, 0, 0.8));
        assert_eq!(writer.frame, 0);
        assert!(writer.take(1, 2, 0.6));
        assert_eq!(writer.frame, 2);
        let transcript = writer.finish(&vocabulary());
        assert_eq!(transcript.text, "відкрий");
        assert!((transcript.confidence - 0.7).abs() < 0.001);
    }

    #[test]
    fn a_confused_model_cannot_stay_on_one_frame() {
        let mut writer = Writer::default();
        for _ in 0..MAX_TOKENS_PER_FRAME {
            writer.take(0, 0, 0.1);
        }
        assert_eq!(writer.frame, 1);
    }

    #[test]
    fn frames_are_read_across_the_channels() {
        let width = 3;
        let output: Vec<f32> = (0..ENCODER_WIDTH)
            .flat_map(|channel| (0..width).map(move |frame| (channel * 10 + frame) as f32))
            .collect();
        let frames = Frames::new(&output, 2);
        let second = frames.get(1).map(|row| (row.len(), row[0], row[5]));
        assert_eq!(second, Some((ENCODER_WIDTH, 1.0, 51.0)));
        assert!(frames.get(2).is_none(), "frames past the end of the speech are padding");
    }
}
