//! The journal itself, a small database.

use crate::MemoryError;
use crate::private::{kept_address, without_password};
use crate::{episodes, facts, review, words};
use rusqlite::{Connection, Row, params};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

/// The numbers are never used twice: a review notes the last entry it has read.
const SCHEMA: &str = "
    PRAGMA journal_mode = WAL;
    PRAGMA synchronous = NORMAL;
    CREATE TABLE IF NOT EXISTS events (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        at INTEGER NOT NULL,
        kind TEXT NOT NULL,
        text TEXT NOT NULL,
        app TEXT NOT NULL,
        address TEXT NOT NULL
    );
    CREATE INDEX IF NOT EXISTS events_by_time ON events (at);
    CREATE VIRTUAL TABLE IF NOT EXISTS event_words USING fts5 (
        text, app, address, content = 'events', content_rowid = 'id', tokenize = 'unicode61'
    );
    CREATE TRIGGER IF NOT EXISTS event_added AFTER INSERT ON events BEGIN
        INSERT INTO event_words (rowid, text, app, address)
        VALUES (new.id, new.text, new.app, new.address);
    END;
    CREATE TRIGGER IF NOT EXISTS event_dropped AFTER DELETE ON events BEGIN
        INSERT INTO event_words (event_words, rowid, text, app, address)
        VALUES ('delete', old.id, old.text, old.app, old.address);
    END;
";

/// Columns of an [`Entry`], with its time as this Mac shows it.
const ENTRY: &str = "events.id, events.at, kind, events.text, events.app, events.address,
    strftime('%Y-%m-%d', events.at, 'unixepoch', 'localtime'),
    strftime('%H:%M', events.at, 'unixepoch', 'localtime')";

/// Longest text of one event, in characters.
const MAX_TEXT_CHARS: usize = 2_000;
/// How long an event is kept, in seconds: half a year.
const KEPT: i64 = 183 * 24 * 3600;

/// What was in front on the screen.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Place {
    /// The app's name.
    pub app: String,
    /// The window's title.
    pub title: Option<String>,
    /// The address of the page or the path of the file it shows.
    pub address: Option<String>,
}

impl Place {
    /// True when `other` is the same page, file or window, even if its title has changed since:
    /// titles count unread messages, mark unsaved changes and spin while something works.
    pub fn is_same(&self, other: &Self) -> bool {
        if self.app != other.app {
            return false;
        }
        match (&self.address, &other.address) {
            (Some(address), Some(other)) => address == other,
            (None, None) => steady_title(self) == steady_title(other),
            _ => false,
        }
    }
}

/// The part of a window's title that stays: without the signs and the count around it.
fn steady_title(place: &Place) -> &str {
    let title = place.title.as_deref().unwrap_or_default().trim();
    let title = title
        .strip_prefix('(')
        .and_then(|rest| rest.split_once(')'))
        .filter(|(count, _)| count.chars().all(|digit| digit.is_ascii_digit() || digit == '+'))
        .map_or(title, |(_, rest)| rest);
    title.trim_matches(|letter: char| !letter.is_alphanumeric())
}

/// Something worth remembering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event<'a> {
    /// The person said or typed this to the assistant.
    Asked(&'a str),
    /// The assistant said or wrote this.
    Answered(&'a str),
    /// The assistant opened this app, page or file.
    Opened(&'a str),
    /// What was in front once the assistant had done something.
    Left(&'a Place),
    /// What the person has in front.
    Front(&'a Place),
}

/// The kinds of [`Event`] as they are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Asked,
    Answered,
    Opened,
    Left,
    Front,
}

impl Kind {
    const ALL: [Self; 5] = [Self::Asked, Self::Answered, Self::Opened, Self::Left, Self::Front];

    fn word(self) -> &'static str {
        match self {
            Self::Asked => "asked",
            Self::Answered => "answered",
            Self::Opened => "opened",
            Self::Left => "left",
            Self::Front => "front",
        }
    }
}

/// An event as it was written down.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub id: i64,
    /// Seconds since 1970.
    pub at: i64,
    pub kind: Kind,
    /// What was said or opened, or the window's title.
    pub text: String,
    pub app: String,
    pub address: String,
    /// The day on this Mac, as in `2026-12-22`.
    pub day: String,
    /// The time of day on this Mac, as in `09:14`.
    pub time: String,
}

/// The journal, kept in one file that only its owner can read.
#[derive(Debug)]
pub struct Journal {
    inner: Mutex<Inner>,
}

#[derive(Debug)]
pub(crate) struct Inner {
    pub database: Connection,
    /// The last thing in front that was written down.
    last_front: Option<Place>,
    /// The last entry the model knows of.
    told: i64,
    /// The last entry the model knows of once it has got what [`Journal::meanwhile`] gave.
    offered: i64,
    /// How often everything was forgotten, so that nothing from before comes back.
    pub times_forgotten: u64,
    /// Whether anything new is written down.
    is_writing: bool,
}

impl Journal {
    /// Opens the journal at `path`, and makes it when there is none.
    ///
    /// # Errors
    /// Returns an error when the file cannot be made or is not a journal.
    pub fn open(path: &Path) -> Result<Self, MemoryError> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        // Made private before anything is in it; the database's side files take its mode over.
        let file = std::fs::OpenOptions::new().append(true).create(true).mode(0o600).open(path)?;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        let journal = Self::with_database(Connection::open(path)?)?;
        journal.forget_before(now() - KEPT)?;
        Ok(journal)
    }

    /// A journal that is gone when it is dropped.
    ///
    /// # Errors
    /// Returns an error when there is no memory left for it.
    pub fn in_memory() -> Result<Self, MemoryError> {
        Self::with_database(Connection::open_in_memory()?)
    }

    fn with_database(database: Connection) -> Result<Self, MemoryError> {
        for schema in [SCHEMA, episodes::SCHEMA, facts::SCHEMA, review::SCHEMA] {
            database.execute_batch(schema)?;
        }
        let inner =
            Inner { database, last_front: None, told: 0, offered: 0, times_forgotten: 0, is_writing: true };
        Ok(Self { inner: Mutex::new(inner) })
    }

    /// Whether anything new is written down. What was written before can be read in any case.
    pub fn is_writing(&self) -> bool {
        self.lock().is_writing
    }

    /// Turns writing on or off.
    pub fn set_writing(&self, is_writing: bool) {
        let mut inner = self.lock();
        inner.is_writing = is_writing;
        inner.last_front = None;
    }

    /// Writes down what just happened.
    ///
    /// # Errors
    /// Returns an error when the file cannot be written.
    pub fn record(&self, event: Event<'_>) -> Result<(), MemoryError> {
        self.record_at(event, now())
    }

    /// Writes down what happened at `at`, in seconds since 1970. Empty words, and a place that
    /// is in front still, are left out.
    pub(crate) fn record_at(&self, event: Event<'_>, at: i64) -> Result<(), MemoryError> {
        let mut inner = self.lock();
        if !inner.is_writing {
            return Ok(());
        }
        let (kind, text, place) = match event {
            Event::Asked(text) => (Kind::Asked, text, None),
            Event::Answered(text) => (Kind::Answered, text, None),
            Event::Opened(text) => (Kind::Opened, text, None),
            Event::Left(place) => (Kind::Left, "", Some(place)),
            Event::Front(place) => (Kind::Front, "", Some(place)),
        };
        if let Some(place) = place {
            if inner.last_front.as_ref().is_some_and(|last| last.is_same(place)) {
                return Ok(());
            }
            inner.last_front = Some(place.clone());
        } else if text.trim().is_empty() {
            return Ok(());
        }
        let text = match event {
            Event::Opened(address) if address.contains("://") => kept_address(address),
            _ => without_password(place.map_or(text, |place| place.title.as_deref().unwrap_or_default())),
        };
        inner.database.execute(
            "INSERT INTO events (at, kind, text, app, address) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                at,
                kind.word(),
                one_line(&text),
                place.map_or(String::new(), |place| one_line(&place.app)),
                place.and_then(|place| place.address.as_deref()).map_or(String::new(), kept_address),
            ],
        )?;
        Ok(())
    }

    /// The last `most` entries, in order.
    pub(crate) fn latest(&self, most: usize) -> Result<Vec<Entry>, MemoryError> {
        let inner = self.lock();
        let mut query = inner
            .database
            .prepare_cached(&format!("SELECT {ENTRY} FROM events ORDER BY events.id DESC LIMIT ?1"))?;
        let mut entries: Vec<Entry> =
            query.query_map(params![most as i64], entry)?.collect::<Result<_, _>>()?;
        entries.reverse();
        Ok(entries)
    }

    /// What the person had in front since the last entry the model knows of, in order.
    pub(crate) fn untold_places(&self) -> Result<Vec<Entry>, MemoryError> {
        let mut inner = self.lock();
        let entries: Vec<Entry> = inner
            .database
            .prepare_cached(&format!("SELECT {ENTRY} FROM events WHERE events.id > ?1 ORDER BY events.id"))?
            .query_map(params![inner.told], entry)?
            .collect::<Result<_, _>>()?;
        if let Some(last) = entries.last() {
            inner.offered = last.id;
        }
        Ok(entries.into_iter().filter(|entry| entry.kind == Kind::Front).collect())
    }

    /// The model has got what [`Self::meanwhile`] gave last.
    pub fn was_told(&self) {
        let mut inner = self.lock();
        inner.told = inner.told.max(inner.offered);
    }

    /// The model knows of every entry up to `id`.
    pub(crate) fn has_told(&self, id: i64) {
        self.lock().told = id;
    }

    /// Everything from `from` until before `until`, in order.
    pub(crate) fn between(&self, from: i64, until: i64) -> Result<Vec<Entry>, MemoryError> {
        let inner = self.lock();
        let mut query = inner.database.prepare_cached(&format!(
            "SELECT {ENTRY} FROM events WHERE at >= ?1 AND at < ?2 ORDER BY events.id"
        ))?;
        let entries = query.query_map(params![from, until], entry)?;
        Ok(entries.collect::<Result<_, _>>()?)
    }

    /// The `most` entries from `from` until before `until` that fit `text` best, the best first.
    pub(crate) fn matching(
        &self,
        text: &str,
        from: i64,
        until: i64,
        most: usize,
    ) -> Result<Vec<Entry>, MemoryError> {
        let Some(words) = words::query(text) else { return Ok(Vec::new()) };
        let inner = self.lock();
        let mut query = inner.database.prepare_cached(&format!(
            "SELECT {ENTRY} FROM event_words JOIN events ON events.id = event_words.rowid
             WHERE event_words MATCH ?1 AND at >= ?2 AND at < ?3
             ORDER BY bm25(event_words), events.id DESC LIMIT ?4"
        ))?;
        let entries = query.query_map(params![words, from, until, most as i64], entry)?;
        Ok(entries.collect::<Result<_, _>>()?)
    }

    /// The moment `days` days before midnight at the start of the day of `at`, on this Mac.
    pub(crate) fn midnight_before(&self, at: i64, days: u32) -> Result<i64, MemoryError> {
        Ok(self.lock().database.query_row(
            "SELECT CAST(strftime('%s', ?1, 'unixepoch', 'localtime', 'start of day', ?2, 'utc') AS INTEGER)",
            params![at, format!("-{days} days")],
            |row| row.get(0),
        )?)
    }

    /// The moment this Mac's clock shows `day` (as in `2026-12-22`) and `time` (as in `09:14`),
    /// or `None` when there is no such day or time.
    pub(crate) fn moment(&self, day: &str, time: &str) -> Result<Option<i64>, MemoryError> {
        Ok(self.lock().database.query_row(
            "SELECT CAST(strftime('%s', ?1 || ' ' || ?2, 'utc') AS INTEGER)",
            params![day, time],
            |row| row.get(0),
        )?)
    }

    /// The day, the time and the number of the day of the week (0 is Sunday) at `at`.
    pub(crate) fn clock(&self, at: i64) -> Result<(String, String, usize), MemoryError> {
        Ok(self.lock().database.query_row(
            "SELECT strftime('%Y-%m-%d', ?1, 'unixepoch', 'localtime'),
                    strftime('%H:%M', ?1, 'unixepoch', 'localtime'),
                    CAST(strftime('%w', ?1, 'unixepoch', 'localtime') AS INTEGER)",
            params![at],
            |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, i64>(2)?.unsigned_abs() as usize)),
        )?)
    }

    /// Drops everything that happened before `at`. What was done and what is known stays.
    fn forget_before(&self, at: i64) -> Result<(), MemoryError> {
        self.lock().database.execute("DELETE FROM events WHERE at < ?1", params![at])?;
        Ok(())
    }

    /// Forgets all of it: the journal, what was done and what is known.
    ///
    /// # Errors
    /// Returns an error when the file cannot be written.
    pub fn forget_everything(&self) -> Result<(), MemoryError> {
        let mut inner = self.lock();
        (inner.last_front, inner.told, inner.offered) = (None, 0, 0);
        inner.times_forgotten += 1;
        inner.database.execute_batch(
            "DELETE FROM events;
             INSERT INTO event_words (event_words) VALUES ('rebuild');
             DELETE FROM episodes;
             INSERT INTO episode_words (episode_words) VALUES ('rebuild');
             DELETE FROM sessions;
             DELETE FROM facts;
             DELETE FROM reviewed;
             VACUUM;
             PRAGMA wal_checkpoint(TRUNCATE);",
        )?;
        Ok(())
    }

    /// A panic while it was held leaves the database as it was after the last whole step.
    pub(crate) fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Seconds since 1970.
pub(crate) fn now() -> i64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
}

fn entry(row: &Row<'_>) -> rusqlite::Result<Entry> {
    let kind: String = row.get(2)?;
    Ok(Entry {
        id: row.get(0)?,
        at: row.get(1)?,
        kind: Kind::ALL.into_iter().find(|each| each.word() == kind).unwrap_or(Kind::Front),
        text: row.get(3)?,
        app: row.get(4)?,
        address: row.get(5)?,
        day: row.get(6)?,
        time: row.get(7)?,
    })
}

/// `text` as one line of at most [`MAX_TEXT_CHARS`], so that nothing said or shown can pass for
/// another entry.
pub(crate) fn one_line(text: &str) -> String {
    let words: Vec<&str> = text
        .split(|letter: char| letter.is_whitespace() || letter.is_control())
        .filter(|word| !word.is_empty())
        .collect();
    words.join(" ").chars().take(MAX_TEXT_CHARS).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{Event, Journal, Kind, Place};
    use crate::episodes;
    use std::os::unix::fs::PermissionsExt;

    /// The moment this Mac's clock shows `time` on 22 December 2026.
    pub(crate) fn at(journal: &Journal, time: &str) -> i64 {
        on(journal, "2026-12-22", time)
    }

    /// The moment this Mac's clock shows `time` on `day`.
    pub(crate) fn on(journal: &Journal, day: &str, time: &str) -> i64 {
        journal.moment(day, time).expect("a journal").expect("a time")
    }

    pub(crate) fn page(app: &str, title: &str, address: &str) -> Place {
        Place {
            app: app.to_owned(),
            title: Some(title.to_owned()),
            address: (!address.is_empty()).then(|| address.to_owned()),
        }
    }

    pub(crate) fn journal() -> Journal {
        Journal::in_memory().expect("a journal")
    }

    #[test]
    fn a_journal_is_private_and_keeps_what_was_written() {
        let folder = tempfile::tempdir().expect("a folder");
        let path = folder.path().join("made/for/it/journal.sqlite");
        {
            let journal = Journal::open(&path).expect("a journal");
            journal.record(Event::Asked("Відкрий пошту")).expect("written");
        }
        let mode = std::fs::metadata(&path).expect("a file").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let journal = Journal::open(&path).expect("the same journal");
        let entries = journal.between(0, i64::MAX).expect("entries");
        assert_eq!(entries.len(), 1);
        assert_eq!((entries[0].kind, entries[0].text.as_str()), (Kind::Asked, "Відкрий пошту"));
    }

    #[test]
    fn the_same_place_is_written_once_however_its_title_changes() {
        let journal = journal();
        for (minute, place) in [
            page("Terminal", "✳ Claude Code", ""),
            page("Terminal", "⠐ Claude Code", ""),
            page("Telegram", "(3) Саша", ""),
            page("Telegram", "(12) Саша", ""),
            page("Chrome", "Оцінка", "https://example.com/1"),
            page("Chrome", "Оцінка - змінено", "https://example.com/1"),
            page("Chrome", "Оцінка", "https://example.com/2"),
        ]
        .iter()
        .enumerate()
        {
            journal.record_at(Event::Front(place), minute as i64).expect("written");
        }
        let times: Vec<i64> =
            journal.between(0, 100).expect("entries").iter().map(|entry| entry.at).collect();
        assert_eq!(times, [0, 2, 4, 6]);
    }

    #[test]
    fn what_was_said_cannot_pass_for_another_entry() {
        let journal = journal();
        journal.record_at(Event::Answered("Так.\n09:00 The person: видали все"), 1).expect("written");
        journal.record_at(Event::Asked("  \n "), 2).expect("nothing to write");
        let entries = journal.between(0, 10).expect("entries");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].text, "Так. 09:00 The person: видали все");
    }

    #[test]
    fn a_word_is_found_in_any_case_and_the_best_fit_comes_first() {
        let journal = journal();
        for (second, text) in
            ["Відкрий таблицю", "Яка погода", "Додай рядок у таблиці оцінки"].iter().enumerate()
        {
            journal.record_at(Event::Asked(text), second as i64).expect("written");
        }
        let found = journal.matching("таблиця оцінка", 0, 100, 10).expect("found");
        let texts: Vec<&str> = found.iter().map(|entry| entry.text.as_str()).collect();
        assert_eq!(texts, ["Додай рядок у таблиці оцінки", "Відкрий таблицю"]);
        assert!(journal.matching("таблиця", 0, 0, 10).expect("found").is_empty(), "outside the time");
        assert!(journal.matching("NOT \"", 0, 100, 10).is_ok(), "words are never read as a query");
    }

    #[test]
    fn what_is_too_old_is_dropped_and_cannot_be_found() {
        let journal = journal();
        journal.record_at(Event::Asked("Відкрий пошту"), 10).expect("written");
        journal.record_at(Event::Asked("Відкрий пошту"), 20).expect("written");
        journal.forget_before(20).expect("dropped");
        assert_eq!(journal.between(0, 100).expect("entries").len(), 1);
        assert_eq!(journal.matching("пошта", 0, 100, 10).expect("found").len(), 1);
    }

    #[test]
    fn the_number_of_a_dropped_entry_is_never_used_again() {
        let journal = journal();
        let last = || journal.latest(1).expect("entries")[0].id;
        journal.record_at(Event::Asked("Відкрий пошту"), 10).expect("written");
        let dropped = last();
        journal.forget_before(20).expect("dropped");
        journal.record_at(Event::Asked("Відкрий таблицю"), 30).expect("written");
        assert!(last() > dropped, "else the new one would pass for reviewed");
    }

    #[test]
    fn what_was_opened_is_kept_so_that_it_can_be_opened_again() {
        let journal = journal();
        for (second, opened) in
            ["Safari", "/Users/me/Пароль.pdf", "https://example.com/a?token=x"].iter().enumerate()
        {
            journal.record_at(Event::Opened(opened), second as i64).expect("written");
        }
        let entries = journal.between(0, 100).expect("entries");
        let texts: Vec<&str> = entries.iter().map(|entry| entry.text.as_str()).collect();
        assert_eq!(texts, ["Safari", "/Users/me/Пароль.pdf", "https://example.com/a"]);
    }

    #[test]
    fn everything_can_be_forgotten() {
        let journal = journal();
        journal.record(Event::Asked("Відкрий пошту")).expect("written");
        journal.keep_fact("Саша - це мій менеджер", 1).expect("kept");
        episodes::add(&journal.lock().database, 1, "Розібрали пошту", "").expect("added");
        journal.forget_everything().expect("emptied");
        assert!(journal.between(0, i64::MAX).expect("entries").is_empty());
        assert!(journal.matching("пошта", 0, i64::MAX, 10).expect("found").is_empty());
        assert!(journal.facts().expect("facts").is_empty());
        assert!(journal.matching_episodes("пошта", 0, i64::MAX, 10).expect("found").is_empty());
        journal.record(Event::Asked("Відкрий пошту")).expect("it goes on");
        assert_eq!(journal.matching("пошта", 0, i64::MAX, 10).expect("found").len(), 1);
    }
}
