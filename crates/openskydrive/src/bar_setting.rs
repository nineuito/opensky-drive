//! Where the person put the bar, kept between launches in a small file under
//! `~/Library/Application Support/OpenSkyDrive`.

use crate::settings;

const FILE_NAME: &str = "bar-place";

/// How far the middle of the bar is from the middle of the display, in points.
pub fn load() -> f64 {
    settings::read(FILE_NAME).map_or(0.0, |text| parse(&text))
}

/// Saves the place for the next launch.
///
/// # Errors
/// Returns an error when the home folder is unknown or the file cannot be written.
pub fn save(offset: f64) -> std::io::Result<()> {
    settings::write_current(FILE_NAME, || format!("{offset}\n"))
}

/// The place a file's text names; the middle for anything else.
fn parse(text: &str) -> f64 {
    text.trim().parse().ok().filter(|offset: &f64| offset.is_finite()).unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn a_place_reads_back_and_anything_else_is_the_middle() {
        assert_eq!(parse("-242.5\n"), -242.5);
        for text in ["", "left", "NaN", "inf"] {
            assert_eq!(parse(text), 0.0, "{text:?}");
        }
    }
}
