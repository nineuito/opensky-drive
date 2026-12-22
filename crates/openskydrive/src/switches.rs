//! Switches of the menu that are kept between launches, each in a small file under
//! `~/Library/Application Support/OpenSkyDrive`.

use crate::settings;

/// Whether a click that pays, buys, sends or deletes waits for the person to allow it.
pub const ASK_FIRST: Switch = Switch { file_name: "ask-first", is_on_at_first: false };
/// Whether the assistant's own cursor flies to where it acts.
pub const CURSOR: Switch = Switch { file_name: "cursor", is_on_at_first: false };
/// Whether what happens is written into the memory.
pub const REMEMBER: Switch = Switch { file_name: "remember", is_on_at_first: true };

/// Whether the Mac can be used from the person's phone.
pub const PHONE_REMOTE: Switch = Switch { file_name: "phone-remote", is_on_at_first: false };

/// A switch, by the file it is kept in.
#[derive(Debug, Clone, Copy)]
pub struct Switch {
    file_name: &'static str,
    /// How it stands until the person changes it.
    is_on_at_first: bool,
}

impl Switch {
    /// How the person left it.
    pub fn load(self) -> bool {
        self.parse(settings::read(self.file_name).as_deref())
    }

    /// Saves how it stands for the next launch. `current` is read while saves are held, so the
    /// file always ends with the latest choice even when two saves meet.
    ///
    /// # Errors
    /// Returns an error when the home folder is unknown or the file cannot be written.
    pub fn save(self, current: impl FnOnce() -> bool) -> std::io::Result<()> {
        settings::write_current(self.file_name, || format(current()).to_owned())
    }

    /// What a file's text says.
    fn parse(self, text: Option<&str>) -> bool {
        match text.map(str::trim) {
            Some("on") => true,
            Some("off") => false,
            _ => self.is_on_at_first,
        }
    }
}

/// The file's text.
fn format(is_on: bool) -> &'static str {
    if is_on { "on\n" } else { "off\n" }
}

#[cfg(test)]
mod tests {
    use super::{ASK_FIRST, CURSOR, PHONE_REMOTE, REMEMBER, format};

    #[test]
    fn each_choice_reads_back_as_itself() {
        for switch in [ASK_FIRST, CURSOR, REMEMBER, PHONE_REMOTE] {
            for is_on in [true, false] {
                assert_eq!(switch.parse(Some(format(is_on))), is_on);
            }
        }
    }

    #[test]
    fn a_missing_empty_or_unknown_file_leaves_a_switch_as_it_was_at_first() {
        for text in [None, Some(""), Some("\n"), Some("yes"), Some("on off")] {
            assert!(!ASK_FIRST.parse(text), "{text:?}");
            assert!(!CURSOR.parse(text), "{text:?}");
            assert!(REMEMBER.parse(text), "{text:?}");
            assert!(!PHONE_REMOTE.parse(text), "{text:?}");
        }
    }
}
