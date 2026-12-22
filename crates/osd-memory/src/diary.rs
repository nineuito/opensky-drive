//! What the model is told of its memory without asking, and how the journal is told.
//!
//! That is little: each word a conversation starts with makes its first answer later, and most
//! requests have nothing to do with the past. The rest is a call away.

use crate::MemoryError;
use crate::episodes::{Episode, REST, Session};
use crate::journal::{Entry, Journal, Kind, now};
use std::fmt::Write as _;

/// Most characters of what was done in this session that a conversation starts with.
const SESSION_CHARS: usize = 2_000;
/// Most characters of the last entries a conversation starts with.
const LATEST_CHARS: usize = 1_500;
/// As many when they are about the last few minutes, which the person still has in mind.
const FRESH_CHARS: usize = 5_000;
/// How long that is, in seconds.
const FRESH: i64 = 10 * 60;
/// As many when they were reviewed, so that what was done is told already.
const REVIEWED_CHARS: usize = 600;
/// Most entries that fit into them.
const LATEST: usize = 100;
/// Most places that are told of between two requests.
const PLACES_BETWEEN: usize = 6;
/// Sessions of the last days that are told of in a line each.
const DAYS_TOLD: u32 = 7;
/// Most characters of what was said in one entry.
const ENTRY_CHARS: usize = 400;
/// Most characters of a window's title, of a request in an hour's line, and of a thing that was
/// done when there is no room for more.
const SHORT_CHARS: usize = 80;
/// What an hour or a session is remembered by: how many places, and how many requests.
const PLACES_IN_SHORT: usize = 5;
const REQUESTS_IN_SHORT: usize = 8;
/// Something left in front for longer than this was not being looked at the whole time.
const LONGEST_LOOK: i64 = 30 * 60;

const WEEKDAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

impl Journal {
    /// What a conversation that starts now is told: the time, what is known, what was done in
    /// the last sessions and the end of the journal.
    ///
    /// # Errors
    /// Returns an error when the journal cannot be read.
    pub fn context(&self) -> Result<String, MemoryError> {
        self.context_at(now())
    }

    pub(crate) fn context_at(&self, at: i64) -> Result<String, MemoryError> {
        let (day, time, weekday) = self.clock(at)?;
        let mut context = format!("It is {}, {day}, {time}.", weekday_name(weekday));
        let (before, current) = self.recent_sessions(at)?;
        if let Some(session) = &current {
            let (first_day, first_time, _) = self.clock(session.start)?;
            let first_day = if first_day == day { "today" } else { &first_day };
            let _ = write!(context, " The person has been at the Mac since {first_time} {first_day}.");
        }
        if !self.is_writing() {
            context.push_str(" They have turned remembering off: nothing from now on is written down.");
        }
        let mut parts = Vec::new();
        let facts = self.facts_told()?;
        if !facts.is_empty() {
            parts.push(format!("# What you know\n{facts}"));
        }
        if let Some(last) = before.last() {
            parts.push(format!("# The session before this one\n{}", self.session_told(last)?));
        }
        if let Some(session) = &current {
            let episodes = self.episodes(session.start, session.end + 1)?;
            if !episodes.is_empty() {
                parts.push(format!("# This session so far\n{}", episodes_within(&episodes, SESSION_CHARS)));
            }
        }
        let latest = self.latest(LATEST)?;
        if let Some(last) = latest.last() {
            self.has_told(last.id);
            let start = start_of_latest(&latest, at, self.last_reviewed()?);
            parts.push(format!(
                "# The end of the journal; `recall` has all of it\n{}",
                tell(&latest[start..])
            ));
        }
        if !parts.is_empty() {
            context.push_str("\n\nYour memory, for when it has to do with what they ask:\n\n");
            context.push_str(&parts.join("\n\n"));
        }
        Ok(context)
    }

    /// What to tell the model along with a new request: the time, and what the person had in
    /// front since the last one. Call [`Self::was_told`] once the request has reached it.
    ///
    /// # Errors
    /// Returns an error when the journal cannot be read.
    pub fn meanwhile(&self) -> Result<String, MemoryError> {
        self.meanwhile_at(now())
    }

    pub(crate) fn meanwhile_at(&self, at: i64) -> Result<String, MemoryError> {
        let (_, time, _) = self.clock(at)?;
        let places = self.untold_places()?;
        let mut told = format!("It is {time}.");
        if !places.is_empty() {
            told.push_str(" In front since the last request:");
            for entry in &places[places.len().saturating_sub(PLACES_BETWEEN)..] {
                let _ = write!(told, "\n{} {}", entry.time, place(entry));
            }
        }
        Ok(told)
    }

    /// What is known and what was done in the last days, for the person to read.
    ///
    /// # Errors
    /// Returns an error when the journal cannot be read.
    pub fn shown(&self) -> Result<String, MemoryError> {
        let facts = self.facts_told()?;
        let facts = (!facts.is_empty()).then(|| format!("What it knows:\n{facts}"));
        let parts: Vec<String> =
            facts.into_iter().chain([self.overview(now())?]).filter(|part| !part.is_empty()).collect();
        Ok(parts.join("\n\n"))
    }

    fn facts_told(&self) -> Result<String, MemoryError> {
        let lines: Vec<String> =
            self.facts()?.iter().map(|fact| format!("{}. {}", fact.number, fact.text)).collect();
        Ok(lines.join("\n"))
    }

    /// The last sessions in a line each, and all that was done in this one.
    pub(crate) fn overview(&self, at: i64) -> Result<String, MemoryError> {
        let (before, current) = self.recent_sessions(at)?;
        let mut parts = Vec::new();
        if !before.is_empty() {
            let lines: Vec<String> =
                before.iter().map(|session| self.session_told(session)).collect::<Result<_, _>>()?;
            parts.push(format!("Earlier sessions:\n{}", lines.join("\n")));
        }
        if let Some(session) = current {
            let (day, time, _) = self.clock(session.start)?;
            let mut lines = vec![format!("This session, since {time} {day}:")];
            let episodes = self.episodes(session.start, session.end + 1)?;
            if !episodes.is_empty() {
                lines.push(episodes_told(&episodes));
            }
            lines.extend(by_the_hour(&self.unreviewed(session.start, session.end + 1)?));
            parts.push(lines.join("\n"));
        }
        Ok(parts.join("\n\n"))
    }

    /// The sessions of the last days, and the one that is going on at `at`.
    fn recent_sessions(&self, at: i64) -> Result<(Vec<Session>, Option<Session>), MemoryError> {
        let mut before = self.sessions(self.midnight_before(at, DAYS_TOLD)?)?;
        let current = before.pop_if(|last| at - last.end < REST);
        Ok((before, current))
    }

    /// A session in one line.
    fn session_told(&self, session: &Session) -> Result<String, MemoryError> {
        let (day, first, weekday) = self.clock(session.start)?;
        let (_, last, _) = self.clock(session.end)?;
        let what = match &session.summary {
            Some(summary) if !summary.is_empty() => summary.clone(),
            _ => in_short(&self.between(session.start, session.end + 1)?),
        };
        Ok(format!("{}, {day}, {first}-{last}. {what}", weekday_name(weekday)))
    }
}

pub(crate) fn weekday_name(number: usize) -> &'static str {
    WEEKDAYS.get(number).copied().unwrap_or_default()
}

/// The entries line by line, with the day wherever a new one begins.
pub(crate) fn tell(entries: &[Entry]) -> String {
    by_day(entries.iter().map(|entry| (entry.day.as_str(), line(entry))))
}

/// The things that were done line by line, in the same way.
pub(crate) fn episodes_told(episodes: &[Episode]) -> String {
    by_day(episodes.iter().map(|episode| (episode.day.as_str(), episode_line(episode))))
}

/// The things that were done in at most `most` characters. When they do not fit, the last ones
/// are whole, those before them short, and the first ones are left out.
fn episodes_within(episodes: &[Episode], most: usize) -> String {
    let length = |line: &str| line.chars().count() + 1;
    let whole: Vec<String> = episodes.iter().map(episode_line).collect();
    let do_all_fit = whole.iter().map(|line| length(line)).sum::<usize>() <= most;
    let mut room = most;
    let mut told: Vec<(&str, String)> = Vec::new();
    for (episode, whole) in episodes.iter().zip(whole).rev() {
        let line = if do_all_fit || room > most / 2 {
            whole
        } else {
            format!("{} {}", episode.time, cut(&episode.text, SHORT_CHARS))
        };
        let Some(left) = room.checked_sub(length(&line)) else { break };
        room = left;
        told.push((&episode.day, line));
    }
    let left_out = episodes.len() - told.len();
    let told = by_day(told.into_iter().rev());
    match left_out {
        0 => told,
        _ => format!("{left_out} earlier things are in `recall`.\n{told}"),
    }
}

fn episode_line(episode: &Episode) -> String {
    format!("{} {} {}", episode.time, episode.text, episode.address).trim_end().to_owned()
}

/// Lines of the given days, with the day wherever a new one begins.
fn by_day<'a>(lines: impl Iterator<Item = (&'a str, String)>) -> String {
    let mut told: Vec<String> = Vec::new();
    let mut day = "";
    for (its_day, line) in lines {
        if its_day != day {
            told.push(format!("[{its_day}]"));
            day = its_day;
        }
        told.push(line);
    }
    told.join("\n")
}

/// One entry, as in `09:14 The person: Відкрий таблицю.`
pub(crate) fn line(entry: &Entry) -> String {
    let what = match entry.kind {
        Kind::Asked => format!("The person: {}", cut(&entry.text, ENTRY_CHARS)),
        Kind::Answered => format!("You: {}", cut(&entry.text, ENTRY_CHARS)),
        // An address is of use only as a whole.
        Kind::Opened => format!("You opened {}", entry.text),
        Kind::Left => format!("In front after that: {}", place(entry)),
        Kind::Front => format!("In front: {}", place(entry)),
    };
    format!("{} {what}", entry.time)
}

/// Where the last entries begin that a conversation starts with. `reviewed` is the last one of
/// which what was done is told already.
fn start_of_latest(entries: &[Entry], now: i64, reviewed: i64) -> usize {
    let mut length = 0;
    for (index, entry) in entries.iter().enumerate().rev() {
        length += line(entry).chars().count() + 1;
        let room = if now - entry.at <= FRESH {
            FRESH_CHARS
        } else if entry.id > reviewed {
            LATEST_CHARS
        } else {
            REVIEWED_CHARS
        };
        if length > room {
            return index + 1;
        }
    }
    0
}

/// One line for each hour in which something happened.
pub(crate) fn by_the_hour(entries: &[Entry]) -> Vec<String> {
    let hour = |entry: &Entry| (entry.day.clone(), entry.time.get(..2).unwrap_or_default().to_owned());
    entries
        .chunk_by(|a, b| hour(a) == hour(b))
        .map(|entries| {
            let (day, hour) = hour(&entries[0]);
            format!("{day}, {hour}:00-{hour}:59. {}", in_short(entries))
        })
        .collect()
}

/// What was in front the longest and what was asked for, in one line.
fn in_short(entries: &[Entry]) -> String {
    let mut sentences = Vec::new();
    let mut places = places_by_time(entries);
    places.truncate(PLACES_IN_SHORT);
    if !places.is_empty() {
        let places: Vec<String> = places
            .into_iter()
            .map(|(place, seconds)| format!("{place} ({} min)", (seconds + 30) / 60))
            .collect();
        sentences.push(format!("In front: {}.", places.join("; ")));
    }
    let asked: Vec<&Entry> = entries.iter().filter(|entry| entry.kind == Kind::Asked).collect();
    if !asked.is_empty() {
        let requests: Vec<String> = asked
            .iter()
            .take(REQUESTS_IN_SHORT)
            .map(|entry| format!("{} \"{}\"", entry.time, cut(&entry.text, SHORT_CHARS)))
            .collect();
        let more = match asked.len() - requests.len() {
            0 => String::new(),
            more => format!("; and {more} more"),
        };
        sentences.push(format!("The person asked: {}{more}.", requests.join("; ")));
    }
    sentences.join(" ")
}

/// The places among `entries` with how long each was in front, in seconds, the longest first.
fn places_by_time(entries: &[Entry]) -> Vec<(String, i64)> {
    let mut places: Vec<(String, i64)> = Vec::new();
    let seen: Vec<&Entry> =
        entries.iter().filter(|entry| matches!(entry.kind, Kind::Front | Kind::Left)).collect();
    for (index, entry) in seen.iter().enumerate() {
        let until = seen.get(index + 1).copied().or(entries.last()).map_or(entry.at, |next| next.at);
        let seconds = (until - entry.at).min(LONGEST_LOOK);
        let name = place(entry);
        match places.iter_mut().find(|(known, _)| *known == name) {
            Some((_, total)) => *total += seconds,
            None => places.push((name, seconds)),
        }
    }
    places.sort_by_key(|(_, seconds)| std::cmp::Reverse(*seconds));
    places
}

/// A place, as in `Safari, "Оцінка", https://example.com/1`.
fn place(entry: &Entry) -> String {
    let mut text = entry.app.clone();
    if !entry.text.is_empty() {
        let _ = write!(text, ", \"{}\"", cut(&entry.text, SHORT_CHARS));
    }
    if !entry.address.is_empty() {
        let _ = write!(text, ", {}", entry.address);
    }
    text
}

/// The first `most` characters of `text`, with a sign when there are more.
pub(crate) fn cut(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}...", text[..end].trim_end()),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::{LATEST_CHARS, PLACES_BETWEEN, SESSION_CHARS};
    use crate::episodes;
    use crate::journal::tests::{at, journal, on, page};
    use crate::{Event, Journal};

    #[test]
    fn an_empty_journal_tells_the_time_and_nothing_else() {
        let journal = journal();
        let context = journal.context_at(at(&journal, "19:40")).expect("a context");
        assert_eq!(context, "It is Tuesday, 2026-12-22, 19:40.");
        assert_eq!(journal.meanwhile_at(at(&journal, "19:41")).expect("told"), "It is 19:41.");
    }

    #[test]
    fn a_conversation_starts_with_the_last_lines() {
        let journal = journal();
        let sheet = page("Google Chrome", "Оцінка", "https://example.com/1");
        for (time, event) in [
            ("09:00", Event::Front(&page("Finder", "Downloads", ""))),
            ("09:14", Event::Asked("Відкрий оцінку")),
            ("09:14", Event::Opened("https://example.com/1")),
            ("09:14", Event::Left(&sheet)),
            ("09:14", Event::Answered("Відкрив.")),
        ] {
            journal.record_at(event, at(&journal, time)).expect("written");
        }
        let context = journal.context_at(at(&journal, "09:20")).expect("a context");
        assert!(context.starts_with(
            "It is Tuesday, 2026-12-22, 09:20. The person has been at the Mac since 09:00 today."
        ));
        let (_, told) = context.split_once("`recall` has all of it\n").expect("the last lines");
        assert_eq!(
            told,
            "[2026-12-22]\n\
             09:00 In front: Finder, \"Downloads\"\n\
             09:14 The person: Відкрий оцінку\n\
             09:14 You opened https://example.com/1\n\
             09:14 In front after that: Google Chrome, \"Оцінка\", https://example.com/1\n\
             09:14 You: Відкрив."
        );
    }

    /// Ten hours of work with a request every minute, the first of them about a table.
    pub(crate) fn a_long_day() -> Journal {
        let journal = journal();
        let sheet = page("Google Chrome", "Оцінка Acme", "https://example.com/estimate");
        journal.record_at(Event::Asked("відкрий таблицю оцінки"), at(&journal, "09:02")).expect("written");
        journal.record_at(Event::Left(&sheet), at(&journal, "09:02")).expect("written");
        for minute in 30..600 {
            let moment = at(&journal, "09:00") + minute * 60;
            let window = page("Code", &format!("file{}.rs", minute % 7), "");
            for event in [
                Event::Asked(&format!("запит номер {minute} про щось зовсім інше")),
                Event::Front(&window),
                Event::Answered("Готово, зробив усе, що ти просив."),
            ] {
                journal.record_at(event, moment).expect("written");
            }
        }
        journal
    }

    #[test]
    fn a_long_day_starts_a_conversation_as_quickly_as_a_short_one() {
        let journal = a_long_day();
        let context = journal.context_at(at(&journal, "19:05")).expect("a context");
        assert!(context.contains("since 09:02 today"), "{context}");
        assert!(context.contains("запит номер 599"), "{context}");
        assert!(context.chars().count() < LATEST_CHARS + 300, "{}", context.chars().count());
    }

    #[test]
    fn a_conversation_that_is_still_going_on_is_told_in_more_detail() {
        let journal = a_long_day();
        for number in 0..60 {
            let text = format!("свіжа думка номер {number}, яку ми ще обговорюємо зараз і не закінчили");
            journal.record_at(Event::Asked(&text), at(&journal, "19:10")).expect("written");
        }
        let length = |time: &str| journal.context_at(at(&journal, time)).expect("a context").chars().count();
        assert!(length("19:12") > 3_000, "{}", length("19:12"));
        assert!(length("19:40") < LATEST_CHARS + 300, "{}", length("19:40"));
    }

    #[test]
    fn in_the_tenth_hour_the_overview_still_knows_the_first() {
        let journal = a_long_day();
        let overview = journal.overview(at(&journal, "19:05")).expect("an overview");
        let mut lines = overview.lines();
        assert_eq!(lines.next(), Some("This session, since 09:02 2026-12-22:"));
        let first_hour = lines.next().expect("the first hour");
        assert!(first_hour.starts_with("2026-12-22, 09:00-09:59."), "{first_hour}");
        assert!(
            first_hour.contains("Google Chrome, \"Оцінка Acme\", https://example.com/estimate"),
            "{first_hour}"
        );
        assert!(first_hour.contains("09:02 \"відкрий таблицю оцінки\""), "{first_hour}");
        assert_eq!(lines.count(), 9);
    }

    #[test]
    fn work_past_midnight_goes_on_and_days_before_are_told_in_a_line() {
        let journal = journal();
        let front = |day: &str, time: &str, title: &str| {
            let moment = on(&journal, day, time);
            journal.record_at(Event::Front(&page("Figma", title, "")), moment).expect("written");
        };
        front("2026-12-20", "11:00", "Макети");
        front("2026-12-20", "11:20", "Логотип");
        front("2026-12-21", "23:50", "Іконки");
        journal.record_at(Event::Asked("Ще раз"), on(&journal, "2026-12-22", "00:10")).expect("written");
        let context = journal.context_at(at(&journal, "00:20")).expect("a context");
        assert!(context.contains("since 23:50 2026-12-21."), "{context}");
        assert!(
            context.contains("[2026-12-21]\n23:50 In front: Figma, \"Іконки\"\n[2026-12-22]\n00:10"),
            "{context}"
        );
        let overview = journal.overview(at(&journal, "00:20")).expect("an overview");
        let earlier =
            "Earlier sessions:\nSunday, 2026-12-20, 11:00-11:20. In front: Figma, \"Макети\" (20 min)";
        assert!(overview.starts_with(earlier), "{overview}");
        assert_eq!(overview.matches("Іконки").count(), 1, "nothing is told twice: {overview}");
    }

    #[test]
    fn a_conversation_starts_with_what_is_known_and_what_was_done() {
        let journal = journal();
        let add = |day: &str, time: &str, text: &str, address: &str| {
            let moment = on(&journal, day, time);
            journal.record_at(Event::Asked("далі"), moment).expect("written");
            episodes::add(&journal.lock().database, moment, text, address).expect("added");
            moment
        };
        let yesterday = add("2026-12-21", "10:00", "Договір оренди", "");
        episodes::close(&journal.lock().database, yesterday, "Розібрали договір.").expect("closed");
        for hour in 0..10 {
            for part in 0..6 {
                let what = format!(
                    "Справа номер {part} о годині {hour}, з довгою назвою, щоб на всі не вистачило місця"
                );
                add(
                    "2026-12-22",
                    &format!("{:02}:{part}5", hour + 9),
                    &what,
                    "https://example.com/a/long/address",
                );
            }
        }
        journal.keep_fact("Саша - менеджер", 1).expect("kept");
        let context = journal.context_at(at(&journal, "19:05")).expect("a context");
        let parts: Vec<&str> = context.split("\n\n").collect();
        assert_eq!(parts[2], "# What you know\n1. Саша - менеджер");
        assert_eq!(
            parts[3],
            "# The session before this one\nMonday, 2026-12-21, 10:00-10:00. Розібрали договір."
        );
        assert!(
            parts[4].starts_with("# This session so far\n")
                && parts[4].contains("earlier things are in `recall`.")
        );
        assert!(parts[4].ends_with("18:55 Справа номер 5 о годині 9, з довгою назвою, щоб на всі не вистачило місця https://example.com/a/long/address"));
        assert!(parts[4].chars().count() < SESSION_CHARS + 100, "{}", parts[4].chars().count());
        let overview = journal.overview(at(&journal, "19:05")).expect("an overview");
        assert!(overview.contains("09:05 Справа номер 0 о годині 0"), "the first hour is there: {overview}");
    }

    #[test]
    fn a_request_brings_what_was_in_front_since_the_last_one() {
        let journal = journal();
        journal
            .record_at(Event::Front(&page("Finder", "Downloads", "")), at(&journal, "09:00"))
            .expect("written");
        journal.context_at(at(&journal, "09:01")).expect("a context");
        journal
            .record_at(Event::Front(&page("Figma", "Макети", "")), at(&journal, "09:30"))
            .expect("written");
        let told = "It is 09:40. In front since the last request:\n09:30 Figma, \"Макети\"";
        assert_eq!(journal.meanwhile_at(at(&journal, "09:40")).expect("told"), told);
        assert_eq!(
            journal.meanwhile_at(at(&journal, "09:40")).expect("told"),
            told,
            "nothing reached the model yet"
        );
        journal.was_told();
        assert_eq!(journal.meanwhile_at(at(&journal, "09:41")).expect("told"), "It is 09:41.");
        journal.record_at(Event::Asked("Відкрий пошту"), at(&journal, "09:42")).expect("written");
        assert_eq!(
            journal.meanwhile_at(at(&journal, "09:43")).expect("told"),
            "It is 09:43.",
            "it heard that itself"
        );
        for number in 0..20 {
            let window = page("Code", &format!("file{number}.rs"), "");
            journal.record_at(Event::Front(&window), at(&journal, "10:00") + number).expect("written");
        }
        let told = journal.meanwhile_at(at(&journal, "10:10")).expect("told");
        assert_eq!(told.lines().count(), PLACES_BETWEEN + 1);
        assert!(told.ends_with("file19.rs\""), "{told}");
    }
}
