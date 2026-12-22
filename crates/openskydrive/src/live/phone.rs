//! The Mac used from the person's phone: what the phone sees and does here, and the way to it
//! that the menu's "Phone Remote" opens and closes.

use super::wake_listener::WakeListener;
use super::{Shared, Signal, follow_displays, stop_by_hand};
use crate::displays::Display;
use crate::runner::{IS_SHUTTING_DOWN, SharedExecutor, lock};
use crate::{session_log, settings};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_foundation::{NSActivityOptions, NSObjectProtocol, NSProcessInfo, ns_string};
use osd_board::BoardHandle;
use osd_capture::macos::Mirror;
use osd_capture::{Pixels, Region};
use osd_command::Command;
use osd_overlay::OverlayHandle;
use osd_remote::{AccessKey, Desk, Entrance, PORT, Server, View, link};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, mpsc};
use std::time::Duration;

/// The setting file with the key of the link.
const KEY_FILE: &str = "phone-key";
/// How long the assistant may take to let go of the mouse and keyboard.
const HAND_OVER_WAIT: Duration = Duration::from_secs(2);
const NOT_HANDED_OVER: &str = "The Mac is busy. Try once more.";
/// How long the person waits at the Mac to see the link, or why there is none yet.
const ADDRESS_WAIT: Duration = Duration::from_secs(4);

/// What the phone sees and does here.
pub(super) struct PhoneDesk {
    pub(super) shared: Arc<Shared>,
    pub(super) executor: SharedExecutor,
    pub(super) overlay: OverlayHandle,
    pub(super) board: Option<BoardHandle>,
    pub(super) picture_width: u32,
    /// Recordings show the drawings also while no phone looks (`--record`).
    pub(super) is_recorded: bool,
    pub(super) signals: mpsc::Sender<Signal>,
    pub(super) listener: Arc<OnceLock<Arc<WakeListener>>>,
    /// What shows each display, by its id, with the display as it was then.
    pub(super) mirrors: Mutex<HashMap<u32, (Display, Mirror)>>,
}

impl PhoneDesk {
    /// Has the assistant let go of the mouse and keyboard, as when the person takes them at the
    /// Mac, and waits until it has.
    fn take_over(&self) -> Result<(), String> {
        self.shared.give_way();
        let (free, is_free) = mpsc::channel();
        // The conductor only stops when the process exits.
        let _ = self.signals.send(Signal::PhoneActs(free));
        is_free.recv_timeout(HAND_OVER_WAIT).map_err(|_| NOT_HANDED_OVER.to_owned())
    }
}

impl Desk for PhoneDesk {
    fn look(&self, view: &View) -> Result<Pixels, String> {
        follow_displays(&self.shared, &self.executor, self.overlay, self.picture_width);
        let displays = self.shared.displays();
        let display = displays.get(view.display)?;
        let area = area_in_points(display, view.region);
        let mut mirrors = self.mirrors.lock().unwrap_or_else(PoisonError::into_inner);
        // Put back only after it has worked: one that failed is made anew.
        let kept = mirrors.remove(&display.id()).filter(|(known, _)| known == display);
        let mirror = match kept {
            Some((_, mirror)) => mirror,
            None => Mirror::for_display(display.id()).map_err(|error| error.to_string())?,
        };
        let pixels = mirror.capture(area, view.width).map_err(|error| error.to_string())?;
        mirrors.insert(display.id(), (display.clone(), mirror));
        Ok(pixels)
    }

    fn ask(&self, text: String) {
        if let Some(listener) = self.listener.get() {
            listener.wake();
        }
        // The conductor only stops when the process exits.
        let _ = self.signals.send(Signal::Asked(text));
    }

    fn stop(&self) {
        stop_by_hand(&self.shared, &self.signals);
    }

    fn act(&self, command: Command) -> Result<(), String> {
        follow_displays(&self.shared, &self.executor, self.overlay, self.picture_width);
        // A click while the assistant asks something is the answer, and it waits for that.
        let is_answer =
            matches!(command, Command::Click { .. }) && self.shared.is_asking.load(Ordering::SeqCst);
        if !is_answer {
            self.take_over()?;
        }
        let mut executor = lock(&self.executor);
        if IS_SHUTTING_DOWN.load(Ordering::SeqCst) {
            return Err(NOT_HANDED_OVER.to_owned());
        }
        if !is_answer {
            // What the assistant was doing has let go of the executor.
            self.shared.cancel.store(false, Ordering::SeqCst);
        }
        executor.execute_by_touch(&command).map_err(|error| error.to_string())
    }

    fn on_watched(&self, is_watched: bool) {
        session_log::record("phone", if is_watched { "connected" } else { "disconnected" });
        // Safe for the model's pictures: the capturer leaves this app's windows out.
        self.overlay.set_visible_in_recordings(is_watched || self.is_recorded);
        if let Some(board) = self.board {
            board.set_visible_in_recordings(is_watched);
        }
    }
}

/// The part of `display` at `region` of its picture, or all of it, in points from its top left.
fn area_in_points(display: &Display, region: Option<Region>) -> Region {
    let frame = display.frame();
    let Some(region) = region else {
        return Region { left: 0.0, top: 0.0, right: frame.width, bottom: frame.height };
    };
    let points_per_pixel = frame.width / display.picture_size().0;
    Region {
        left: region.left * points_per_pixel,
        top: region.top * points_per_pixel,
        right: (region.right * points_per_pixel).min(frame.width),
        bottom: (region.bottom * points_per_pixel).min(frame.height),
    }
}

/// Keeps the Mac and its displays awake for as long as it lives: asleep or locked, it cannot be
/// used from afar.
struct Awake(Retained<ProtocolObject<dyn NSObjectProtocol>>);

impl Awake {
    fn begin() -> Self {
        let options = NSActivityOptions::UserInitiated | NSActivityOptions::IdleDisplaySleepDisabled;
        let reason = ns_string!("This Mac can be used from the phone");
        Self(NSProcessInfo::processInfo().beginActivityWithOptions_reason(options, reason))
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        // SAFETY: the activity that `beginActivityWithOptions_reason` gave, ended once.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
    }
}

/// What stands while the Mac can be used from the phone.
struct Way {
    key: AccessKey,
    entrance: Entrance,
    _server: Server,
    _awake: Awake,
}

/// The way from the phone to this Mac. Lives on the main thread, where the menu opens and closes
/// it.
pub(super) struct Phone {
    desk: Arc<PhoneDesk>,
    way: RefCell<Option<Way>>,
}

impl Phone {
    pub(super) fn new(desk: PhoneDesk) -> Self {
        Self { desk: Arc::new(desk), way: RefCell::new(None) }
    }

    pub(super) fn is_open(&self) -> bool {
        self.way.borrow().is_some()
    }

    /// Lets the phone in with the link it has, or with a first one.
    ///
    /// # Errors
    /// Returns an error when there is no key for the link or the port is taken.
    pub(super) fn open(&self) -> std::io::Result<()> {
        let kept = settings::read(KEY_FILE).as_deref().and_then(AccessKey::parse);
        self.open_with(kept.map_or_else(new_key, Ok)?)
    }

    /// Lets the phone in with a new link only.
    ///
    /// # Errors
    /// As [`Phone::open`].
    pub(super) fn renew(&self) -> std::io::Result<()> {
        let key = new_key()?;
        self.close();
        self.open_with(key)
    }

    fn open_with(&self, key: AccessKey) -> std::io::Result<()> {
        let hub = Arc::clone(&self.desk.shared.hub);
        let desk: Arc<dyn Desk> = Arc::<PhoneDesk>::clone(&self.desk);
        let server = Server::start(desk, hub, key.clone())?;
        let way = Way { key, entrance: Entrance::open(PORT), _server: server, _awake: Awake::begin() };
        self.way.replace(Some(way));
        session_log::record("phone", "the way in is open");
        Ok(())
    }

    /// Lets no phone in any more.
    pub(super) fn close(&self) {
        if self.way.take().is_some() {
            session_log::record("phone", "the way in is closed");
        }
    }

    /// The link that opens this Mac on the phone.
    ///
    /// # Errors
    /// Returns what is in the way, in words for the person.
    pub(super) fn link(&self) -> Result<String, String> {
        let way = self.way.borrow();
        let way = way.as_ref().ok_or("Phone Remote is off.")?;
        way.entrance.address(ADDRESS_WAIT).map(|address| link(&address, &way.key))
    }
}

/// Makes a key for the link and keeps it for the next launch.
fn new_key() -> std::io::Result<AccessKey> {
    let key = AccessKey::generate()?;
    settings::write_current(KEY_FILE, || key.as_str().to_owned())?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::displays::tests::mac_and_ipad;

    #[test]
    fn what_the_phone_looks_at_is_found_in_points_on_each_display() {
        let displays = mac_and_ipad();
        for display in displays.iter() {
            let (frame, (width, height)) = (display.frame(), display.picture_size());
            let whole = area_in_points(display, None);
            assert_eq!((whole.right, whole.bottom), (frame.width, frame.height));
            let quarter = Region { left: width / 2.0, top: height / 2.0, right: width, bottom: height };
            let area = area_in_points(display, Some(quarter));
            assert!(
                (area.left - frame.width / 2.0).abs() < 1.0 && (area.top - frame.height / 2.0).abs() < 1.0
            );
            assert!(area.right <= frame.width && area.bottom <= frame.height, "never beyond the display");
        }
    }
}
