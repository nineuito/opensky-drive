//! What is known beyond one session: people, projects, habits and decisions. A conversation
//! starts with all of it, so there is never much.

use crate::MemoryError;
use crate::journal::{Journal, one_line};
use rusqlite::{Connection, OptionalExtension, params};

/// Most facts a review may leave.
pub(crate) const MOST_FACTS: usize = 40;
/// Most characters of all of them.
pub(crate) const MOST_FACTS_CHARS: usize = 3_000;
/// Longest fact, in characters.
pub(crate) const FACT_CHARS: usize = 300;
/// Facts the person may ask for beyond that; the next review makes room again.
const SPARE_FACTS: usize = 20;

/// The numbers are never used twice: a conversation may still speak of a fact that was dropped.
pub(crate) const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS facts (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        text TEXT NOT NULL,
        is_asked INTEGER NOT NULL,
        confirmed INTEGER NOT NULL
    );
";

/// One fact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Fact {
    /// What it is called by.
    pub number: i64,
    /// The fact itself.
    pub text: String,
    /// True when the person asked for it to be remembered.
    pub is_asked: bool,
    /// The last day on which something showed that it is true.
    pub day: String,
}

/// All facts, the oldest first.
pub(crate) fn all(database: &Connection) -> rusqlite::Result<Vec<Fact>> {
    let mut query = database.prepare_cached(
        "SELECT id, text, is_asked, strftime('%Y-%m-%d', confirmed, 'unixepoch', 'localtime')
         FROM facts ORDER BY id",
    )?;
    let facts = query.query_map([], |row| {
        Ok(Fact { number: row.get(0)?, text: row.get(1)?, is_asked: row.get(2)?, day: row.get(3)? })
    })?;
    facts.collect()
}

/// Adds a fact and returns its number. One that is already there is only confirmed.
pub(crate) fn add(database: &Connection, text: &str, is_asked: bool, at: i64) -> rusqlite::Result<i64> {
    let known: Option<i64> = database
        .query_row("SELECT id FROM facts WHERE text = ?1", params![text], |row| row.get(0))
        .optional()?;
    if let Some(number) = known {
        confirm(database, number, at)?;
        return Ok(number);
    }
    database.execute(
        "INSERT INTO facts (text, is_asked, confirmed) VALUES (?1, ?2, ?3)",
        params![text, is_asked, at],
    )?;
    Ok(database.last_insert_rowid())
}

/// Puts `text` in the place of a fact. False when there is none with this number.
pub(crate) fn change(database: &Connection, number: i64, text: &str, at: i64) -> rusqlite::Result<bool> {
    let changed = database
        .execute("UPDATE facts SET text = ?2, confirmed = ?3 WHERE id = ?1", params![number, text, at])?;
    Ok(changed > 0)
}

/// Notes that a fact was true at `at`.
pub(crate) fn confirm(database: &Connection, number: i64, at: i64) -> rusqlite::Result<()> {
    database.execute("UPDATE facts SET confirmed = ?2 WHERE id = ?1", params![number, at])?;
    Ok(())
}

/// Drops a fact. False when there is none with this number.
pub(crate) fn drop(database: &Connection, number: i64) -> rusqlite::Result<bool> {
    Ok(database.execute("DELETE FROM facts WHERE id = ?1", params![number])? > 0)
}

/// How many characters `facts` have together.
pub(crate) fn size(facts: &[Fact]) -> usize {
    facts.iter().map(|fact| fact.text.chars().count()).sum()
}

impl Journal {
    /// All facts, the oldest first.
    pub(crate) fn facts(&self) -> Result<Vec<Fact>, MemoryError> {
        Ok(all(&self.lock().database)?)
    }

    /// Keeps what the person asked to remember and returns its number, or `None` when there is
    /// no room left.
    pub(crate) fn keep_fact(&self, text: &str, at: i64) -> Result<Option<i64>, MemoryError> {
        let inner = self.lock();
        if all(&inner.database)?.len() >= MOST_FACTS + SPARE_FACTS {
            return Ok(None);
        }
        Ok(Some(add(&inner.database, &one_line(text), true, at)?))
    }

    /// Drops a fact. False when there is none with this number.
    pub(crate) fn drop_fact(&self, number: i64) -> Result<bool, MemoryError> {
        Ok(drop(&self.lock().database, number)?)
    }
}

#[cfg(test)]
mod tests {
    use crate::journal::tests::journal;

    #[test]
    fn a_number_is_never_given_to_another_fact() {
        let journal = journal();
        let first = journal.keep_fact("Саша - менеджер", 1).expect("kept").expect("room");
        assert!(journal.drop_fact(first).expect("dropped"));
        let second = journal.keep_fact("Марина - дизайнерка", 2).expect("kept").expect("room");
        assert_ne!(first, second);
        assert!(!journal.drop_fact(first).expect("nothing to drop"));
        assert_eq!(
            journal.keep_fact(" Марина -  дизайнерка", 3).expect("known"),
            Some(second),
            "once is enough"
        );
    }

    #[test]
    fn the_room_for_facts_ends() {
        let journal = journal();
        let kept = (0..100)
            .filter(|number| journal.keep_fact(&format!("Факт {number}"), 1).expect("asked").is_some());
        assert_eq!(kept.count(), super::MOST_FACTS + super::SPARE_FACTS);
    }
}
