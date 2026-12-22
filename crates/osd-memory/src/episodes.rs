//! What was done in each session: a line for each thing, and a few sentences once the session
//! is over. A session is one stretch of work at the Mac, until a long pause.

use crate::MemoryError;
use crate::journal::Journal;
use crate::words;
use rusqlite::{Connection, Row, params};

/// A pause this long, in seconds, ends a session.
pub(crate) const REST: i64 = 4 * 3600;

pub(crate) const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS episodes (
        id INTEGER PRIMARY KEY,
        at INTEGER NOT NULL,
        text TEXT NOT NULL,
        address TEXT NOT NULL
    );
    CREATE INDEX IF NOT EXISTS episodes_by_time ON episodes (at);
    CREATE VIRTUAL TABLE IF NOT EXISTS episode_words USING fts5 (
        text, address, content = 'episodes', content_rowid = 'id', tokenize = 'unicode61'
    );
    CREATE TRIGGER IF NOT EXISTS episode_added AFTER INSERT ON episodes BEGIN
        INSERT INTO episode_words (rowid, text, address) VALUES (new.id, new.text, new.address);
    END;
    CREATE TABLE IF NOT EXISTS sessions (
        start INTEGER PRIMARY KEY,
        summary TEXT NOT NULL
    );
";

/// The columns [`episode`] reads.
const EPISODE: &str = "episodes.text, episodes.address,
    strftime('%Y-%m-%d', episodes.at, 'unixepoch', 'localtime'),
    strftime('%H:%M', episodes.at, 'unixepoch', 'localtime')";

/// One thing that was done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Episode {
    /// What it was and how it ended.
    pub text: String,
    /// Where it can be opened again; empty when nowhere.
    pub address: String,
    /// The day it began, as in `2026-12-22`.
    pub day: String,
    /// The time it began, as in `09:14`.
    pub time: String,
}

/// One session as the journal has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Session {
    /// When its first entry was written.
    pub start: i64,
    /// When its last entry was written.
    pub end: i64,
    /// That entry.
    pub last_event: i64,
    /// What it was about, once it is over and was reviewed. Empty when there was nothing to say.
    pub summary: Option<String>,
}

/// Adds a thing that was done.
pub(crate) fn add(database: &Connection, at: i64, text: &str, address: &str) -> rusqlite::Result<()> {
    database.execute(
        "INSERT INTO episodes (at, text, address) VALUES (?1, ?2, ?3)",
        params![at, text, address],
    )?;
    Ok(())
}

/// Ends the session that began at `start`.
pub(crate) fn close(database: &Connection, start: i64, summary: &str) -> rusqlite::Result<()> {
    database.execute(
        "INSERT OR REPLACE INTO sessions (start, summary) VALUES (?1, ?2)",
        params![start, summary],
    )?;
    Ok(())
}

impl Journal {
    /// The sessions from `from` on, the oldest first.
    pub(crate) fn sessions(&self, from: i64) -> Result<Vec<Session>, MemoryError> {
        let inner = self.lock();
        let mut query = inner.database.prepare_cached(
            "SELECT found.start, found.end, found.last, sessions.summary FROM (
                SELECT min(at) AS start, max(at) AS end, max(id) AS last FROM (
                    SELECT id, at, sum(pause IS NULL OR pause >= ?2) OVER (ORDER BY id) AS number FROM (
                        SELECT id, at, at - lag(at) OVER (ORDER BY id) AS pause FROM events WHERE at >= ?1
                    )
                ) GROUP BY number
             ) AS found LEFT JOIN sessions ON sessions.start = found.start ORDER BY found.last",
        )?;
        let sessions = query.query_map(params![from, REST], |row| {
            Ok(Session {
                start: row.get(0)?,
                end: row.get(1)?,
                last_event: row.get(2)?,
                summary: row.get(3)?,
            })
        })?;
        Ok(sessions.collect::<Result<_, _>>()?)
    }

    /// The things done that began from `from` up to, but not at, `until`, in their order.
    pub(crate) fn episodes(&self, from: i64, until: i64) -> Result<Vec<Episode>, MemoryError> {
        let inner = self.lock();
        let mut query = inner.database.prepare_cached(&format!(
            "SELECT {EPISODE} FROM episodes WHERE at >= ?1 AND at < ?2 ORDER BY at, id"
        ))?;
        let episodes = query.query_map(params![from, until], episode)?;
        Ok(episodes.collect::<Result<_, _>>()?)
    }

    /// The `most` things done in that time that fit the words best, in their order.
    pub(crate) fn matching_episodes(
        &self,
        text: &str,
        from: i64,
        until: i64,
        most: usize,
    ) -> Result<Vec<Episode>, MemoryError> {
        let Some(words) = words::query(text) else { return Ok(Vec::new()) };
        let inner = self.lock();
        let mut query = inner.database.prepare_cached(&format!(
            "SELECT {EPISODE} FROM (
                SELECT id AS number FROM episode_words JOIN episodes ON id = episode_words.rowid
                WHERE episode_words MATCH ?1 AND at >= ?2 AND at < ?3
                ORDER BY bm25(episode_words), id DESC LIMIT ?4
             ) JOIN episodes ON episodes.id = number ORDER BY at, id"
        ))?;
        let episodes = query.query_map(params![words, from, until, most as i64], episode)?;
        Ok(episodes.collect::<Result<_, _>>()?)
    }
}

fn episode(row: &Row<'_>) -> rusqlite::Result<Episode> {
    Ok(Episode { text: row.get(0)?, address: row.get(1)?, day: row.get(2)?, time: row.get(3)? })
}

#[cfg(test)]
mod tests {
    use super::{add, close};
    use crate::Event;
    use crate::journal::tests::{journal, on};

    #[test]
    fn a_long_pause_begins_another_session() {
        let journal = journal();
        for (day, time) in [
            ("2026-12-21", "10:00"),
            ("2026-12-21", "13:30"),
            ("2026-12-21", "23:30"),
            ("2026-12-22", "01:00"),
            ("2026-12-22", "09:00"),
        ] {
            journal.record_at(Event::Asked("Відкрий пошту"), on(&journal, day, time)).expect("written");
        }
        let first = on(&journal, "2026-12-21", "10:00");
        let night = on(&journal, "2026-12-21", "23:30");
        let morning = on(&journal, "2026-12-22", "09:00");
        close(&journal.lock().database, first, "Пошта").expect("closed");
        let sessions = journal.sessions(0).expect("sessions");
        let told: Vec<_> =
            sessions.iter().map(|each| (each.start, each.last_event, each.summary.as_deref())).collect();
        assert_eq!(told, [(first, 2, Some("Пошта")), (night, 4, None), (morning, 5, None)]);
        assert_eq!(sessions[1].end, on(&journal, "2026-12-22", "01:00"));
    }

    #[test]
    fn what_was_done_is_found_by_its_words() {
        let journal = journal();
        for (at, text) in
            [(1, "Кошторис для Олени: вийшло сорок годин"), (2, "Договір оренди"), (3, "Новий кошторис")]
        {
            add(&journal.lock().database, at, text, "").expect("added");
        }
        let found = |words: &str, most: usize| -> Vec<String> {
            let episodes = journal.matching_episodes(words, 0, 10, most).expect("found");
            episodes.into_iter().map(|episode| episode.text).collect()
        };
        assert_eq!(found("кошториси", 5), ["Кошторис для Олени: вийшло сорок годин", "Новий кошторис"]);
        assert_eq!(found("кошторис Олена", 1), ["Кошторис для Олени: вийшло сорок годин"]);
        assert!(found("квитки", 5).is_empty());
    }
}
