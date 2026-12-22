//! Keeps what could let somebody in out of the journal.

use url::Url;

/// Longest address that is kept as it is, in characters.
const LONG_ADDRESS: usize = 300;
/// Parameters of an address whose names hold one of these may be all it takes to get in.
const SECRET_PARAMETERS: [&str; 10] =
    ["token", "secret", "passw", "auth", "session", "sign", "sig", "code", "otp", "key"];
/// Beginnings of the words for a password and the like, in English, Ukrainian and Russian.
const PASSWORD_WORDS: [&str; 9] =
    ["password", "passcode", "passwd", "парол", "пінкод", "пинкод", "пін-код", "пин-код", "cvv"];
/// What stands where something was left out.
const LEFT_OUT: &str = "(not kept)";

/// `text` without what follows the word for a password, and without what looks like one.
pub fn without_password(text: &str) -> String {
    let mut words = text.split_whitespace();
    if !words.clone().any(is_password_word) {
        return text.to_owned();
    }
    let mut kept: Vec<&str> = Vec::new();
    for word in words.by_ref() {
        kept.push(if looks_like_password(word) { LEFT_OUT } else { word });
        if is_password_word(word) {
            break;
        }
    }
    if words.next().is_some() {
        kept.push(LEFT_OUT);
    }
    kept.join(" ")
}

fn is_password_word(word: &str) -> bool {
    let word = word.trim_start_matches(|letter: char| !letter.is_alphanumeric()).to_lowercase();
    PASSWORD_WORDS.iter().any(|beginning| word.starts_with(beginning))
}

/// True for a word that mixes letters and digits, except an address.
fn looks_like_password(word: &str) -> bool {
    word.chars().any(char::is_alphabetic)
        && word.chars().any(|letter| letter.is_ascii_digit())
        && !word.contains('@')
}

/// `address` as it is kept: a file as its path, and a page without a name and password, without
/// parameters that may let somebody in, and without the last parameters when it is very long.
/// Empty for anything else.
pub(crate) fn kept_address(address: &str) -> String {
    if address.starts_with('/') {
        return address.to_owned();
    }
    let Ok(mut page) = Url::parse(address) else { return String::new() };
    match page.scheme() {
        "file" => return page.to_file_path().map_or(String::new(), |path| path.display().to_string()),
        "http" | "https" => {}
        _ => return String::new(),
    }
    // Refused only for addresses without a host, which a page always has.
    let _ = (page.set_username(""), page.set_password(None));
    if page.fragment().is_some_and(|fragment| fragment.split(['&', '?']).any(is_secret)) {
        page.set_fragment(None);
    }
    let mut parameters: Vec<String> = page
        .query()
        .map(|query| query.split('&').filter(|each| !is_secret(each)).map(str::to_owned).collect())
        .unwrap_or_default();
    loop {
        page.set_query((!parameters.is_empty()).then(|| parameters.join("&")).as_deref());
        if page.as_str().chars().count() <= LONG_ADDRESS || parameters.pop().is_none() {
            return page.to_string();
        }
    }
}

/// True for a parameter such as `access_token=...`.
fn is_secret(parameter: &str) -> bool {
    parameter.split_once('=').is_some_and(|(name, _)| {
        let name = name.to_ascii_lowercase();
        SECRET_PARAMETERS.iter().any(|part| name.contains(part))
    })
}

#[cfg(test)]
mod tests {
    use super::{kept_address, without_password};

    #[test]
    fn a_password_is_left_out_and_the_rest_stays() {
        for (said, kept) in [
            (
                "Залогінься, пошта oleg@example.com, пароль Kavun2026",
                "Залогінься, пошта oleg@example.com, пароль (not kept)",
            ),
            ("Kavun2026 - це пароль", "(not kept) - це пароль"),
            ("введи пароль: мій кіт і натисни увійти", "введи пароль: (not kept)"),
            ("Password: hunter2", "Password: (not kept)"),
            ("відкрий скидання пароля", "відкрий скидання пароля"),
            ("відкрий  файл v2.pdf", "відкрий  файл v2.pdf"),
        ] {
            assert_eq!(without_password(said), kept);
        }
    }

    #[test]
    fn a_page_is_kept_without_what_lets_somebody_in() {
        for (address, kept) in [
            ("https://example.com/a?id=5&tab=2#part", "https://example.com/a?id=5&tab=2#part"),
            ("https://example.com/reset?token=abc&lang=uk", "https://example.com/reset?lang=uk"),
            (
                "https://example.com/back?code=abc&state=1#access_token=xyz",
                "https://example.com/back?state=1",
            ),
            ("https://me:pass@example.com/", "https://example.com/"),
            ("about:blank", ""),
            ("chrome://newtab/", ""),
            ("not an address", ""),
        ] {
            assert_eq!(kept_address(address), kept);
        }
    }

    #[test]
    fn a_file_is_kept_as_its_path() {
        assert_eq!(
            kept_address("file:///Users/me/%D0%94%D0%BE%D0%B3%D0%BE%D0%B2%D1%96%D1%80%201.pdf"),
            "/Users/me/Договір 1.pdf"
        );
        assert_eq!(kept_address("/Users/me/Договір 1.pdf"), "/Users/me/Договір 1.pdf");
    }

    #[test]
    fn a_very_long_address_loses_its_last_parameters() {
        let address = format!(
            "https://www.google.com/search?q=keychron&{}",
            vec![format!("x={}", "y".repeat(60)); 9].join("&")
        );
        let kept = kept_address(&address);
        assert!(
            kept.starts_with("https://www.google.com/search?q=keychron&x=") && kept.len() <= 300,
            "{kept}"
        );
    }
}
