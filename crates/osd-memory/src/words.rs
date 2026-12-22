//! Finds words in the journal whatever ending they have: Ukrainian and Russian ones change it
//! with every case.

/// Most words of a search that are looked for.
const MAX_WORDS: usize = 24;

/// The database's query for entries with any of the words in `text`, or `None` when it has no
/// words. More of them in an entry make it fit better.
pub(crate) fn query(text: &str) -> Option<String> {
    let text = text.to_lowercase();
    let mut beginnings: Vec<&str> = Vec::new();
    for word in text.split(|letter: char| !letter.is_alphanumeric()) {
        let beginning = beginning_of(word);
        if !beginning.is_empty() && !beginnings.contains(&beginning) {
            beginnings.push(beginning);
        }
    }
    beginnings.truncate(MAX_WORDS);
    let terms: Vec<String> = beginnings.iter().map(|beginning| format!("\"{beginning}\"*")).collect();
    (!terms.is_empty()).then(|| terms.join(" OR "))
}

/// The part of `word` before its ending. Words of one or two letters are too common to look
/// for, except numbers.
fn beginning_of(word: &str) -> &str {
    let length = word.chars().count();
    let ending = match length {
        _ if word.chars().all(|letter| letter.is_ascii_digit()) => 0,
        0..=2 => return "",
        3..=4 => 0,
        5 => 1,
        6..=7 => 2,
        _ => 3,
    };
    let end = word.char_indices().nth(length - ending).map_or(word.len(), |(at, _)| at);
    &word[..end]
}

#[cfg(test)]
mod tests {
    use super::query;

    #[test]
    fn words_are_looked_for_without_their_endings() {
        assert_eq!(query("Таблицю оцінки").as_deref(), Some("\"табли\"* OR \"оцін\"*"));
        assert_eq!(query("файл файлу").as_deref(), Some("\"файл\"*"));
        assert_eq!(query("Estimate 42").as_deref(), Some("\"estim\"* OR \"42\"*"));
    }

    #[test]
    fn signs_and_short_words_are_left_out() {
        assert_eq!(query("на \"до\" OR* AND(").as_deref(), Some("\"and\"*"));
        assert_eq!(query(" ... "), None);
        assert_eq!(query(""), None);
    }
}
