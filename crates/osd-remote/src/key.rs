//! The secret in the link that opens the page.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use subtle::ConstantTimeEq;

const BYTES: usize = 32;

/// The secret in the link that opens the page. Whoever has it controls this Mac.
#[derive(Clone, PartialEq, Eq)]
pub struct AccessKey(String);

impl AccessKey {
    /// Makes a new one that cannot be guessed.
    ///
    /// # Errors
    /// Returns an error when the system gives no random numbers.
    pub fn generate() -> std::io::Result<Self> {
        let mut bytes = [0; BYTES];
        getrandom::fill(&mut bytes)?;
        Ok(Self(URL_SAFE_NO_PAD.encode(bytes)))
    }

    /// Reads one that was kept. `None` when the text is not a whole key.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let bytes = URL_SAFE_NO_PAD.decode(text).ok()?;
        (bytes.len() == BYTES).then(|| Self(text.to_owned()))
    }

    /// The key as it stands in the link.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// True when `given` is this key. How long it takes tells nothing of how much of it is right.
    pub fn is(&self, given: &str) -> bool {
        self.0.as_bytes().ct_eq(given.as_bytes()).into()
    }
}

impl std::fmt::Debug for AccessKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("AccessKey(..)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_opens_only_with_itself() {
        let key = AccessKey::generate().expect("random numbers");
        assert!(key.is(key.as_str()));
        assert!(!key.is("") && !key.is(&key.as_str()[1..]) && !key.is(&format!("{}A", key.as_str())));
        assert!(!key.is(AccessKey::generate().expect("random numbers").as_str()));
    }

    #[test]
    fn a_kept_key_is_read_back_and_anything_else_is_not_a_key() {
        let key = AccessKey::generate().expect("random numbers");
        assert_eq!(AccessKey::parse(&format!("{}\n", key.as_str())), Some(key));
        for text in ["", "abc", "not a key at all, but quite a long text nevertheless"] {
            assert_eq!(AccessKey::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_key_never_shows_in_a_log() {
        let key = AccessKey::generate().expect("random numbers");
        assert!(!format!("{key:?}").contains(key.as_str()));
    }
}
