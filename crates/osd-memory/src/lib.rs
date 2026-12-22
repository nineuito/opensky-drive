//! The assistant's memory. It has three layers:
//!
//! - the journal: what was said, opened and in front on this Mac, written down when it happened,
//!   so everything in it is true;
//! - the session: what was done in one stretch of work, a line for each thing;
//! - the facts: the little that matters in later sessions too.
//!
//! The app writes the journal. The other two are written by a model that reads the journal in
//! quiet moments ([`Journal::review`]); it also drops the facts that are no longer true. All of
//! it stays on this Mac, except for what a model is told of it.

mod diary;
mod episodes;
mod facts;
mod journal;
mod private;
mod review;
mod tools;
mod words;

pub use journal::{Event, Journal, Place};
pub use private::without_password;
pub use review::{Review, Reviewed};
pub use tools::{INSTRUCTIONS_NOTE, RECALL_TOOL, REMEMBER_TOOL, Tool, tools};

/// Why the journal could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum MemoryError {
    /// The folder of the journal could not be made, or the file not be kept private.
    #[error("the journal's file cannot be used: {0}")]
    File(#[from] std::io::Error),
    /// The database refused.
    #[error("the journal cannot be read or written: {0}")]
    Database(#[from] rusqlite::Error),
    /// The answer to a review was not what was asked for.
    #[error("the review cannot be read: {0}")]
    Review(#[from] serde_json::Error),
}
