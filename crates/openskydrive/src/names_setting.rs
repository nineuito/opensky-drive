//! The names the person wrote down for the assistant to know, one per line, kept between launches
//! in a small file under `~/Library/Application Support/OpenSkyDrive`.

use crate::settings;

const FILE_NAME: &str = "names";

/// The names as the person wrote them; empty when there are none.
pub fn load() -> String {
    settings::read(FILE_NAME).unwrap_or_default()
}

/// Saves the names for the next launch.
///
/// # Errors
/// Returns an error when the home folder is unknown or the file cannot be written.
pub fn save(text: &str) -> std::io::Result<()> {
    settings::write_current(FILE_NAME, || text.to_owned())
}
