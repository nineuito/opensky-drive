//! Cuts a text into pieces short enough to be said one at a time, also while it is still being
//! written.

/// The most letters of a piece.
const LONGEST: usize = 100;
/// The first piece of a reply may end at a comma after this many letters: the voice starts
/// sooner, and there is enough to say while the next piece is made.
const FIRST_CLAUSE: usize = 28;

/// Cuts a finished text at the ends of its sentences, and a long sentence at its commas or
/// between words.
pub fn pieces(text: &str) -> Vec<String> {
    let mut stream = PieceStream { is_started: true, ..PieceStream::default() };
    let mut pieces = stream.feed(text);
    pieces.extend(stream.finish());
    pieces
}

/// Takes a text as it is written and hands over each piece as soon as it is complete.
#[derive(Debug, Default)]
pub struct PieceStream {
    text: String,
    /// The first piece has been handed over.
    is_started: bool,
}

impl PieceStream {
    /// Adds the next part of the text. Returns the pieces it completed.
    pub fn feed(&mut self, text: &str) -> Vec<String> {
        self.text.push_str(text);
        let mut pieces = Vec::new();
        while let Some(end) = self.end_of_piece() {
            let rest = self.text.split_off(end);
            pieces.extend(take(&mut self.text));
            self.is_started = self.is_started || !pieces.is_empty();
            self.text = rest;
        }
        pieces
    }

    /// Ends the text. Returns what was left of it.
    pub fn finish(&mut self) -> Option<String> {
        self.is_started = false;
        take(&mut self.text)
    }

    /// Where the first piece ends, in bytes, or `None` while more of it may come.
    fn end_of_piece(&self) -> Option<usize> {
        let mut clause = None;
        let mut space = None;
        let mut letters = self.text.char_indices().peekable();
        let mut count = 0;
        while let Some((at, letter)) = letters.next() {
            count += 1;
            if count > LONGEST {
                return clause.or(space).or(Some(at));
            }
            let end = at + letter.len_utf8();
            // A mark at the very end says nothing yet: "2." may go on as "2.1".
            let is_followed_by_space = letters.peek().is_some_and(|(_, next)| next.is_whitespace());
            match letter {
                '\n' => return Some(end),
                '.' | '!' | '?' | '…' if is_followed_by_space => return Some(end),
                ',' | ';' | ':' if is_followed_by_space => {
                    if !self.is_started && count >= FIRST_CLAUSE {
                        return Some(end);
                    }
                    clause = Some(end);
                }
                letter if letter.is_whitespace() => space = Some(end),
                _ => {}
            }
        }
        None
    }
}

/// Empties `text` and returns it, if there was anything in it.
fn take(text: &mut String) -> Option<String> {
    let piece = std::mem::take(text).trim().to_owned();
    (!piece.is_empty()).then_some(piece)
}

#[cfg(test)]
mod tests {
    use super::{LONGEST, PieceStream, pieces};

    #[test]
    fn a_text_is_cut_at_the_ends_of_sentences() {
        assert_eq!(pieces("Готово. Відкрив v2.1!  Що далі?"), ["Готово.", "Відкрив v2.1!", "Що далі?"]);
        assert_eq!(pieces("Перше\n\nдруге"), ["Перше", "друге"]);
        assert_eq!(pieces("  "), Vec::<String>::new());
    }

    #[test]
    fn a_long_sentence_is_cut_at_a_comma_or_between_words() {
        let start = "слово ".repeat(10);
        let text = format!("{start}кома, {}", "далі ".repeat(20));
        let cut = pieces(&text);
        assert_eq!(cut[0], format!("{start}кома,"));
        assert!(cut.iter().all(|piece| piece.chars().count() <= LONGEST));
        assert_eq!(cut.join(" "), text.trim());
        let endless = "а".repeat(LONGEST * 2 + 5);
        assert_eq!(pieces(&endless).concat(), endless);
    }

    #[test]
    fn a_sentence_is_handed_over_as_soon_as_it_is_written() {
        let mut stream = PieceStream::default();
        assert_eq!(stream.feed("Відкрив версію 2."), Vec::<String>::new());
        assert_eq!(stream.feed("1. Що"), ["Відкрив версію 2.1."]);
        assert_eq!(stream.feed(" далі?"), Vec::<String>::new());
        assert_eq!(stream.finish(), Some("Що далі?".to_owned()));
        assert_eq!(stream.finish(), None);
    }

    #[test]
    fn only_the_first_piece_ends_at_a_comma() {
        let mut stream = PieceStream::default();
        let first = "Знайшов сторінку з документацією,";
        assert_eq!(stream.feed(&format!("{first} відкриваю її зараз, ")), [first]);
        assert_eq!(stream.finish(), Some("відкриваю її зараз,".to_owned()));
        assert_eq!(stream.feed("Так, бачу, "), Vec::<String>::new(), "too short to start with");
    }
}
