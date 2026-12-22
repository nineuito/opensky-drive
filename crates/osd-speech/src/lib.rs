//! Speech recognition and speech synthesis that run on this Mac: nothing said near the
//! microphone leaves it.

#[cfg(target_os = "macos")]
mod coreml;
#[cfg(target_os = "macos")]
pub mod files;
pub mod language;
#[cfg(target_os = "macos")]
pub mod listener;
pub mod names;
#[cfg(target_os = "macos")]
pub mod parakeet;
pub mod pieces;
#[cfg(target_os = "macos")]
mod priority;
pub mod resample;
#[cfg(target_os = "macos")]
pub mod speaker;
mod turns;
#[cfg(target_os = "macos")]
pub mod voice;
#[cfg(target_os = "macos")]
mod voice_detector;

use std::path::PathBuf;

/// Why local speech could not be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SpeechError {
    /// A model file has not been downloaded.
    #[error("The speech model is missing: {}", .0.display())]
    ModelMissing(PathBuf),
    /// The models could not be fetched.
    #[error("The speech models could not be fetched: {0}")]
    Fetching(String),
    /// The disk is too full for the models.
    #[error("The speech models need {needed} MB of free space on this Mac, and there are only {free} MB.")]
    NoRoom {
        /// What is needed, in megabytes.
        needed: u64,
        /// What is free, in megabytes.
        free: u64,
    },
    /// Core ML could not load or run a model.
    #[error("The speech model {model} failed: {reason}")]
    Model {
        /// The model's name.
        model: String,
        /// The system's explanation.
        reason: String,
    },
}
