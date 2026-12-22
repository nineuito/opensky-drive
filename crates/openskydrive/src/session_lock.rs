//! One session at a time: two would hear the same words, answer them in two voices and click
//! twice.

use crate::settings;
use anyhow::Context;
use std::fs::{File, TryLockError};
use std::path::Path;
use std::time::{Duration, Instant};

const FILE: &str = "session.lock";
/// How long a session that is just ending is waited for.
const PATIENCE: Duration = Duration::from_secs(3);
const PAUSE: Duration = Duration::from_millis(50);

/// Makes this process the one with the session, for as long as the returned file is open. macOS
/// lets go of the lock when the process ends, however it ends.
///
/// # Errors
/// Returns an error when another process has a session, or when the file cannot be locked.
pub fn take() -> anyhow::Result<File> {
    let path = settings::path(FILE).context("the home folder is unknown")?;
    take_at(&path, PATIENCE)
}

fn take_at(path: &Path, patience: Duration) -> anyhow::Result<File> {
    let unusable = || format!("{} cannot be locked", path.display());
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).with_context(unusable)?;
    }
    let file = File::create(path).with_context(unusable)?;
    let started = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if started.elapsed() < patience => std::thread::sleep(PAUSE),
            Err(TryLockError::WouldBlock) => {
                anyhow::bail!("OpenSkyDrive is already running: look for OSD in the menu bar")
            }
            Err(TryLockError::Error(error)) => return Err(error).with_context(unusable),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_session_is_refused_while_one_goes_on_and_let_in_when_it_ends() {
        let folder = tempfile::tempdir().expect("temp dir");
        let path = folder.path().join("OpenSkyDrive").join(FILE);
        let first = take_at(&path, Duration::ZERO).expect("the first session");
        let refused = take_at(&path, Duration::ZERO).expect_err("one goes on");
        assert!(refused.to_string().contains("already running"), "{refused}");
        let ending = std::thread::spawn(move || {
            std::thread::sleep(PAUSE);
            drop(first);
        });
        assert!(take_at(&path, Duration::from_secs(10)).is_ok());
        ending.join().expect("the first session ended");
    }
}
