//! The person's sign-in to ChatGPT, kept in a file that only they can read, and the commands
//! that begin and end it.

use crate::setup::open_address;
use crate::{print_stdout, session_lock, settings};
use osd_engine::chatgpt::Account;

const FILE: &str = "chatgpt.json";

/// The sign-in as it was left. One copy serves all who need it: a second one would not know of
/// tokens the first has renewed.
pub fn load() -> Account {
    Account::new(settings::read(FILE).as_deref(), |text| settings::write_current(FILE, || text.to_owned()))
}

/// Runs `openskydrive sign-in`.
///
/// # Errors
/// Returns an error when a session is running, which has a copy of its own, or when nobody
/// signed in.
pub fn run_sign_in() -> anyhow::Result<()> {
    let _lock = session_lock::take()?;
    let account = load();
    print_stdout("Your browser asks you to let OpenSkyDrive use your ChatGPT plan. Waiting for it...\n");
    account.sign_in(open_address, || true)?;
    let models: Vec<_> = account.models().into_iter().map(|model| model.name).collect();
    print_stdout(&format!(
        "Signed in as {}. Models of your plan: {}.\n",
        account.email().as_deref().unwrap_or("a person without an address"),
        if models.is_empty() { "not known yet".to_owned() } else { models.join(", ") }
    ));
    Ok(())
}

/// Runs `openskydrive sign-out`.
///
/// # Errors
/// Returns an error when a session is running, which has a copy of its own.
pub fn run_sign_out() -> anyhow::Result<()> {
    let _lock = session_lock::take()?;
    load().sign_out();
    print_stdout("Signed out of ChatGPT.\n");
    Ok(())
}
