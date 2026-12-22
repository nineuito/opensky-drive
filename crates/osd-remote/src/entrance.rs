//! Keeps the page open to the person's other devices: the tunnel is opened in the background,
//! and tried for again while there is none.

use crate::{Tunnel, TunnelError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// The pause before a tunnel that could not be opened is tried again.
const RETRY: Duration = Duration::from_secs(30);
/// Said while it is not known yet whether there is a way in.
const STILL_OPENING: &str = "Tailscale is still opening the way in. Look again in a moment.";

#[derive(Debug)]
struct State {
    /// The address of the page, or what is in the way.
    address: Result<String, String>,
    /// True once `address` tells of a try and not only of the beginning.
    is_known: bool,
    /// No longer wanted.
    is_over: bool,
}

struct Shared {
    state: Mutex<State>,
    has_changed: Condvar,
}

impl Default for Shared {
    fn default() -> Self {
        let state = State { address: Err(STILL_OPENING.to_owned()), is_known: false, is_over: false };
        Self { state: Mutex::new(state), has_changed: Condvar::new() }
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The state once it is no longer as `is_waiting` says, or after `patience`.
    fn wait(&self, patience: Duration, is_waiting: impl Fn(&State) -> bool) -> MutexGuard<'_, State> {
        let waited = self.has_changed.wait_timeout_while(self.state(), patience, |state| is_waiting(state));
        waited.unwrap_or_else(PoisonError::into_inner).0
    }

    /// Opens the tunnel, however many tries it takes, and closes it once it is not wanted.
    fn keep_open(&self, open: impl Fn() -> Result<Tunnel, TunnelError>, retry: Duration) {
        loop {
            let opened = open();
            let address = opened.as_ref().map(Tunnel::address).map_err(ToString::to_string);
            let mut state = self.state();
            if let Err(reason) = &address
                && !(state.is_known && state.address == address)
            {
                tracing::warn!(reason, "the phone cannot reach this Mac");
            }
            state.address = address;
            state.is_known = true;
            drop(state);
            self.has_changed.notify_all();
            match opened {
                Ok(tunnel) => {
                    let is_wanted = |state: &mut State| !state.is_over;
                    drop(self.has_changed.wait_while(self.state(), is_wanted));
                    return tunnel.close();
                }
                Err(_) if self.wait(retry, |state| !state.is_over).is_over => return,
                Err(_) => {}
            }
        }
    }
}

/// The way in for the person's other devices, for as long as this lives.
pub struct Entrance(Arc<Shared>);

impl Entrance {
    /// Begins to open `port` of this Mac to them.
    pub fn open(port: u16) -> Self {
        let shared = Arc::new(Shared::default());
        std::thread::spawn({
            let shared = Arc::clone(&shared);
            move || shared.keep_open(|| Tunnel::open(port), RETRY)
        });
        Self(shared)
    }

    /// The address of the page on them, waiting up to `patience` for it to be known.
    ///
    /// # Errors
    /// Returns what is in the way, in words for the person.
    pub fn address(&self, patience: Duration) -> Result<String, String> {
        self.0.wait(patience, |state| !state.is_known).address.clone()
    }
}

impl Drop for Entrance {
    fn drop(&mut self) {
        self.0.state().is_over = true;
        self.0.has_changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    const SOON: Duration = Duration::from_millis(5);
    const PATIENCE: Duration = Duration::from_secs(5);

    /// An entrance whose tunnel is opened with `open`, and the thread that does it.
    fn entrance(
        open: impl Fn() -> Result<Tunnel, TunnelError> + Send + 'static,
        retry: Duration,
    ) -> (Entrance, std::thread::JoinHandle<()>) {
        let shared = Arc::new(Shared::default());
        let thread = std::thread::spawn({
            let shared = Arc::clone(&shared);
            move || shared.keep_open(open, retry)
        });
        (Entrance(shared), thread)
    }

    #[test]
    fn a_tunnel_that_cannot_be_opened_is_tried_again_until_it_is_there() {
        let tries = Arc::new(AtomicU32::new(0));
        let open = {
            let tries = Arc::clone(&tries);
            move || match tries.fetch_add(1, Ordering::SeqCst) {
                0 | 1 => Err(TunnelError::NotConnected),
                _ => Ok(Tunnel::example()),
            }
        };
        let (entrance, thread) = entrance(open, SOON);
        let is_shut = |state: &State| state.address.is_err();
        let address = entrance.0.wait(PATIENCE, is_shut).address.clone();
        assert_eq!(address, Ok(Tunnel::example().address()));
        drop(entrance);
        thread.join().expect("it ends once it is not wanted");
        assert_eq!(tries.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn the_person_is_told_what_is_in_the_way_and_nothing_is_tried_once_it_is_turned_off() {
        let (entrance, thread) = entrance(|| Err(TunnelError::NotInstalled), PATIENCE);
        assert_eq!(entrance.address(PATIENCE), Err(TunnelError::NotInstalled.to_string()));
        drop(entrance);
        thread.join().expect("it ends without waiting for the next try");
    }

    #[test]
    fn until_the_first_try_is_over_the_person_is_asked_to_wait() {
        let entrance = Entrance(Arc::new(Shared::default()));
        assert_eq!(entrance.address(SOON), Err(STILL_OPENING.to_owned()));
    }
}
