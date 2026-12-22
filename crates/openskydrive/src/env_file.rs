//! Reading a value from a `.env` file, where the API key is kept while working on the app.

use std::path::{Path, PathBuf};

/// The `.env` file of the repository this app was built in, which it reads when it is opened from
/// Finder and told of no file. `None` for an app that was moved out of the `target` folder.
pub fn of_this_build() -> Option<PathBuf> {
    beside_target(&std::env::current_exe().ok()?)
}

fn beside_target(program: &Path) -> Option<PathBuf> {
    // The program is at `target/OpenSkyDrive.app/Contents/MacOS/openskydrive`.
    let target = program.ancestors().nth(4).filter(|folder| folder.ends_with("target"))?;
    Some(target.with_file_name(".env")).filter(|file| file.is_file())
}

/// The value of `name` in the text of a `.env` file, or `None` when it is missing or empty.
/// As in a shell, the last line that sets it counts.
pub fn value(text: &str, name: &str) -> Option<String> {
    text.lines()
        .filter_map(|line| line.trim().trim_start_matches("export ").split_once('='))
        .filter(|(key, _)| key.trim() == name)
        .map(|(_, value)| unquoted(value.trim()).to_owned())
        .next_back()
        .filter(|value| !value.is_empty())
}

fn unquoted(value: &str) -> &str {
    ['"', '\''].into_iter().find_map(|quote| value.strip_prefix(quote)?.strip_suffix(quote)).unwrap_or(value)
}

#[cfg(test)]
mod tests {
    use super::{beside_target, value};

    #[test]
    fn an_app_in_the_target_folder_finds_the_file_of_its_repository() {
        let repository = tempfile::tempdir().expect("temp dir");
        let program = |folder: &str| {
            repository.path().join(folder).join("OpenSkyDrive.app/Contents/MacOS/openskydrive")
        };
        assert_eq!(beside_target(&program("target")), None, "there is no file yet");
        let file = repository.path().join(".env");
        std::fs::write(&file, "KEY=abc").expect("the file is written");
        assert_eq!(beside_target(&program("target")), Some(file));
        assert_eq!(beside_target(&program("Applications")), None);
        assert_eq!(beside_target(&repository.path().join("target/release/openskydrive")), None);
    }

    #[test]
    fn a_value_is_found_by_its_name() {
        let text = "# The key\nOTHER_KEY=no\nKEY=abc=1\n";
        assert_eq!(value(text, "KEY").as_deref(), Some("abc=1"));
        assert_eq!(value(text, "MISSING"), None);
    }

    #[test]
    fn quotes_spaces_and_export_are_not_part_of_it() {
        for text in ["KEY=abc", "KEY=\"abc\"", "KEY='abc'", "  export KEY = abc  \r\n"] {
            assert_eq!(value(text, "KEY").as_deref(), Some("abc"), "{text:?}");
        }
    }

    #[test]
    fn a_later_line_counts_and_a_comment_or_an_empty_value_does_not() {
        assert_eq!(value("KEY=old\nKEY=new", "KEY").as_deref(), Some("new"));
        assert_eq!(value("#KEY=abc", "KEY"), None);
        assert_eq!(value("KEY=\"\"", "KEY"), None);
    }
}
