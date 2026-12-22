//! Tells speech from other sound with the Silero voice detector.

use crate::SpeechError;
use crate::coreml::{Inputs, Model, Tensor, Units};
use std::path::Path;

/// Samples judged at a time: 32 milliseconds at 16 kHz.
pub const STEP: usize = 512;
/// Samples of the previous step the model hears again before each new one.
const CONTEXT: usize = 64;
const STATE_WIDTH: usize = 128;

/// The loaded detector and what it remembers of the sound so far.
pub struct VoiceDetector {
    model: Model,
    audio: Tensor,
    hidden: Tensor,
    cell: Tensor,
    context: [f32; CONTEXT],
}

impl VoiceDetector {
    /// Loads the detector from its compiled model.
    ///
    /// # Errors
    /// Returns an error when the file is missing or Core ML refuses it.
    pub fn load(path: &Path) -> Result<Self, SpeechError> {
        Ok(Self {
            model: Model::load(path, Units::Cpu)?,
            audio: Tensor::floats(&[1, CONTEXT + STEP])?,
            hidden: Tensor::floats(&[1, STATE_WIDTH])?,
            cell: Tensor::floats(&[1, STATE_WIDTH])?,
            context: [0.0; CONTEXT],
        })
    }

    /// How likely it is, from 0 to 1, that someone speaks in the next step of the sound.
    ///
    /// # Errors
    /// Returns an error when the model fails to run.
    pub fn probability(&mut self, step: &[f32; STEP]) -> Result<f32, SpeechError> {
        objc2::rc::autoreleasepool(|_| {
            self.audio.fill(&[self.context.as_slice(), step].concat());
            self.context.copy_from_slice(&step[STEP - CONTEXT..]);
            let output = self.model.run(&Inputs::new(&[
                ("audio_input", &self.audio),
                ("hidden_state", &self.hidden),
                ("cell_state", &self.cell),
            ])?)?;
            self.hidden = output.tensor("new_hidden_state")?;
            self.cell = output.tensor("new_cell_state")?;
            Ok(output.tensor("vad_output")?.first_float())
        })
    }

    /// Forgets the sound so far, before a stream that does not continue it.
    ///
    /// # Errors
    /// Returns an error when the memory cannot be had.
    pub fn reset(&mut self) -> Result<(), SpeechError> {
        self.hidden = Tensor::floats(&[1, STATE_WIDTH])?;
        self.cell = Tensor::floats(&[1, STATE_WIDTH])?;
        self.context = [0.0; CONTEXT];
        Ok(())
    }
}
