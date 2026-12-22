//! The on-screen overlay: annotations the model draws and the agent cursor.
//!
//! [`Scene`] is the platform-independent bookkeeping. On macOS, [`install`] creates the
//! click-through window on the main thread and returns an [`OverlayHandle`] that any thread can
//! use to draw. Displays besides the main one get a window each with
//! [`OverlayHandle::set_displays`].

pub mod bar;
pub mod chip_text;
pub mod cursor;
mod scene;

#[cfg(target_os = "macos")]
mod bar_panel;
#[cfg(target_os = "macos")]
mod confirm;
#[cfg(target_os = "macos")]
mod cursor_layer;
#[cfg(target_os = "macos")]
mod desktop;
#[cfg(target_os = "macos")]
mod window;

pub use cursor::Mood;
pub use scene::{Scene, SceneChange, ShapeKey};

#[cfg(target_os = "macos")]
pub use bar_panel::BarActions;
#[cfg(target_os = "macos")]
pub use desktop::DisplayArea;
#[cfg(target_os = "macos")]
pub use handle::{OverlayHandle, Way, install, install_bar};

#[cfg(target_os = "macos")]
mod handle {
    use crate::bar::Shown;
    use crate::bar_panel::{self, Bar, BarActions};
    use crate::cursor::Mood;
    use crate::desktop::{DesktopOverlay, DisplayArea};
    use dispatch2::DispatchQueue;
    use objc2::MainThreadMarker;
    use objc2_core_foundation::CGSize;
    use osd_command::{Command, Point};
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Mutex, PoisonError, mpsc};
    use std::time::Duration;

    /// How long [`OverlayHandle::ask`] waits for the main thread to hide the chip.
    const HIDE_WAIT: Duration = Duration::from_secs(1);
    /// How often a question on the chip checks for a stop while it waits.
    const ASK_POLL: Duration = Duration::from_millis(250);
    /// How long macOS takes to send clicks past the bar once it lets them through.
    const WAY_WAIT: Duration = Duration::from_millis(30);

    /// How long to wait for the main thread to render a snapshot.
    const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(5);

    thread_local! {
        /// The overlay lives on the main thread, where AppKit requires windows to be used.
        static OVERLAY: RefCell<Option<DesktopOverlay>> = const { RefCell::new(None) };
        /// The confirm chip, made the first time it is needed.
        static CHIP: RefCell<Option<crate::confirm::ConfirmChip>> = const { RefCell::new(None) };
    }

    /// Creates the overlay window over the main display on the main thread and shows it.
    ///
    /// `points_per_pixel` is how many screen points one picture pixel covers. Returns `None`
    /// when there is no screen to draw on.
    pub fn install(mtm: MainThreadMarker, points_per_pixel: f64) -> Option<OverlayHandle> {
        let desktop = DesktopOverlay::new(mtm, points_per_pixel)?;
        let window_number = desktop.window_number();
        OVERLAY.with(|overlay| overlay.replace(Some(desktop)));
        Some(OverlayHandle { window_number })
    }

    /// Puts the bar at the top of the main display, `offset` points from its middle. False when
    /// there is no display.
    pub fn install_bar(mtm: MainThreadMarker, offset: f64, actions: BarActions) -> bool {
        bar_panel::install(mtm, offset, actions)
    }

    /// Where the bar is, in points from the top left of the main display: left edge, width and
    /// height. It hangs from the top edge.
    static BAR_PLACE: Mutex<Option<(f64, f64, f64)>> = Mutex::new(None);
    /// How many clicks are on their way past the bar.
    static WAYS: AtomicUsize = AtomicUsize::new(0);

    /// Notes where the bar is now, on the main thread. A question that is shown keeps clear of it.
    pub(crate) fn note_bar_place(place: (f64, f64, f64)) {
        let before = BAR_PLACE.lock().unwrap_or_else(PoisonError::into_inner).replace(place);
        if before != Some(place) {
            CHIP.with(|chip| {
                if let Some(chip) = chip.borrow().as_ref() {
                    chip.settle();
                }
            });
        }
    }

    /// How far down the bar reaches between `left` and `right`, in points from the top of the main
    /// display.
    pub(crate) fn bar_reach(left: f64, right: f64) -> f64 {
        let place = *BAR_PLACE.lock().unwrap_or_else(PoisonError::into_inner);
        place.filter(|(x, width, _)| *x < right && x + width > left).map_or(0.0, |(_, _, height)| height)
    }

    /// While this lives, the mouse reaches what is under the bar.
    #[derive(Debug)]
    pub struct Way(());

    impl Way {
        fn open() -> Self {
            WAYS.fetch_add(1, Ordering::SeqCst);
            let (done, is_done) = mpsc::channel();
            OverlayHandle::on_bar(move |bar| {
                bar.let_through(true);
                let _ = done.send(());
            });
            if is_done.recv_timeout(HIDE_WAIT).is_ok() {
                std::thread::sleep(WAY_WAIT);
            }
            Self(())
        }
    }

    impl Drop for Way {
        fn drop(&mut self) {
            if WAYS.fetch_sub(1, Ordering::SeqCst) == 1 {
                OverlayHandle::on_bar(|bar| bar.let_through(WAYS.load(Ordering::SeqCst) > 0));
            }
        }
    }

    /// A handle for drawing on the overlay from any thread.
    ///
    /// Every call is forwarded to the main thread and returns immediately.
    #[derive(Debug, Clone, Copy)]
    pub struct OverlayHandle {
        window_number: isize,
    }

    impl OverlayHandle {
        /// The overlay's window number, used to keep it out of screen captures.
        pub fn window_number(&self) -> isize {
            self.window_number
        }

        /// Draws on these displays from now on, the main one among them. Those that stay as
        /// they are keep their drawings.
        pub fn set_displays(&self, areas: Vec<DisplayArea>) {
            Self::on_main(move |overlay| overlay.set_displays(&areas));
            Self::on_bar(Bar::lay_out);
        }

        /// Shows this in the bar from now on.
        pub fn show_in_bar(&self, shown: Shown) {
            Self::on_bar(move |bar| bar.show(shown));
        }

        /// Has the mouse reach what is under the bar for as long as the returned way lives, when
        /// one of `places` is under it. They are points from the top left of the main display.
        pub fn make_way(&self, places: impl IntoIterator<Item = (f64, f64)>) -> Option<Way> {
            let (left, width, height) = (*BAR_PLACE.lock().unwrap_or_else(PoisonError::into_inner))?;
            let is_under = |(x, y): (f64, f64)| x >= left && x <= left + width && (0.0..=height).contains(&y);
            places.into_iter().any(is_under).then(Way::open)
        }

        /// Applies a drawing command. Commands that are not annotations are ignored.
        pub fn apply(&self, command: Command) {
            Self::on_main(move |overlay| overlay.apply(&command));
        }

        /// Moves the agent cursor to a picture position.
        pub fn set_cursor(&self, point: Point) {
            Self::on_main(move |overlay| overlay.set_cursor(point));
        }

        /// Takes the agent cursor off the screen until it is next given a position.
        pub fn hide_cursor(&self) {
            Self::on_main(DesktopOverlay::hide_cursor);
        }

        /// Shows a click where the agent cursor is.
        pub fn click_cursor(&self) {
            Self::on_main(DesktopOverlay::click_cursor);
        }

        /// Shows on the agent cursor and in the bar what the assistant is doing.
        pub fn set_mood(&self, mood: Mood) {
            Self::on_main(move |overlay| overlay.set_cursor_mood(mood));
            Self::on_bar(move |bar| bar.set_mood(mood));
        }

        /// Shows on the agent cursor and in the bar how loud the person (while listening) or the
        /// assistant (while speaking) is, from 0 to 1. Meant to be called about 30 times a second.
        pub fn set_level(&self, level: f64) {
            Self::on_main(move |overlay| overlay.set_cursor_level(level));
            Self::on_bar(move |bar| bar.set_level(level));
        }

        /// Shows an arc around the agent cursor that is filled as far as a task is done, from 0
        /// to 1; `None` takes it away.
        pub fn set_cursor_progress(&self, done: Option<f64>) {
            Self::on_main(move |overlay| overlay.set_cursor_progress(done));
        }

        /// Turns the agent cursor on or off. Drawings are not affected.
        pub fn set_cursor_enabled(&self, is_enabled: bool) {
            Self::on_main(move |overlay| overlay.set_cursor_enabled(is_enabled));
        }

        /// Lets screen recordings see the drawings, the bar and the confirm chip. The caller must
        /// then keep this app's windows out of the pictures it takes for the model.
        pub fn set_visible_in_recordings(&self, is_visible: bool) {
            Self::on_main(move |overlay| overlay.set_visible_in_recordings(is_visible));
            Self::on_bar(move |bar| bar.set_visible_in_recordings(is_visible));
            Self::on_chip(move |chip| chip.set_visible_in_recordings(is_visible));
        }

        /// Updates how many screen points one pixel of the main display's picture covers.
        pub fn set_points_per_pixel(&self, points_per_pixel: f64) {
            Self::on_main(move |overlay| overlay.set_points_per_pixel(points_per_pixel));
        }

        /// Renders the overlay to a PNG file, with every drawing complete, and waits until
        /// it is written.
        ///
        /// Must not be called from the main thread, which is where the rendering happens.
        ///
        /// # Errors
        /// Returns a description of the failure, including the main thread not answering.
        pub fn snapshot_png(&self, path: PathBuf) -> Result<(), String> {
            Self::snapshot(path, false, None)
        }

        /// As [`OverlayHandle::snapshot_png`], but of this very instant: animations are shown
        /// part-way through, as they are on screen.
        ///
        /// # Errors
        /// Returns a description of the failure, including the main thread not answering.
        pub fn snapshot_moment_png(&self, path: PathBuf) -> Result<(), String> {
            Self::snapshot(path, true, None)
        }

        /// As [`OverlayHandle::snapshot_moment_png`], of only a box `width` by `height`
        /// screen points centred on the picture position `centre`: quick enough to be the
        /// frames of a recording.
        ///
        /// # Errors
        /// Returns a description of the failure, including the main thread not answering.
        pub fn snapshot_moment_region_png(
            &self,
            path: PathBuf,
            centre: Point,
            (width, height): (f64, f64),
        ) -> Result<(), String> {
            Self::snapshot(path, true, Some((centre, CGSize::new(width, height))))
        }

        fn snapshot(
            path: PathBuf,
            is_in_motion: bool,
            region: Option<(Point, CGSize)>,
        ) -> Result<(), String> {
            let (sender, receiver) = mpsc::channel();
            Self::on_main(move |overlay| {
                // The receiver only disappears if the caller gave up waiting.
                let _ = sender.send(overlay.snapshot_region_png(&path, is_in_motion, region));
            });
            receiver
                .recv_timeout(SNAPSHOT_TIMEOUT)
                .map_err(|_| "the main thread did not render the snapshot in time".to_owned())?
        }

        /// Draws the bar as it is at this instant to a PNG file and waits until it is written.
        ///
        /// Must not be called from the main thread, which is where the drawing happens.
        ///
        /// # Errors
        /// Returns a description of the failure, including that there is no bar.
        pub fn snapshot_bar_png(&self, path: PathBuf) -> Result<(), String> {
            let (sender, receiver) = mpsc::channel();
            Self::on_bar(move |bar| {
                // The receiver only disappears if the caller gave up waiting.
                let _ = sender.send(bar.snapshot_png(&path));
            });
            receiver.recv_timeout(SNAPSHOT_TIMEOUT).map_err(|_| "there is no bar to draw".to_owned())?
        }

        /// Opens the field of the bar, as a click on the wing does.
        pub fn write_in_bar(&self) {
            Self::on_bar(Bar::start_writing);
        }

        /// Shows the confirm chip with `question` and waits up to `timeout` for the person to
        /// click Allow or Don't. Any other outcome is no: the time running out, `should_stop`
        /// turning true, no screen, or the main thread not answering. Blocks the calling
        /// thread, never the main one.
        pub fn ask(&self, question: &str, timeout: Duration, should_stop: &dyn Fn() -> bool) -> bool {
            let (sender, receiver) = mpsc::channel();
            let deadline = std::time::Instant::now() + timeout;
            let text = crate::chip_text::chip_text(question, timeout.as_secs());
            Self::on_chip(move |chip| chip.show(&text, sender));
            let answer = loop {
                let left = deadline.saturating_duration_since(std::time::Instant::now());
                if left.is_zero() || should_stop() {
                    break false;
                }
                let shown_seconds = left.as_secs();
                match receiver.recv_timeout(left.min(ASK_POLL)) {
                    Ok(answer) => break answer,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break false,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        let seconds_left =
                            deadline.saturating_duration_since(std::time::Instant::now()).as_secs();
                        if seconds_left != shown_seconds {
                            let text = crate::chip_text::chip_text(question, seconds_left);
                            Self::on_chip(move |chip| chip.set_text(&text));
                        }
                    }
                }
            };
            // Gone before the step goes on: it would otherwise be read, or clicked, as part of
            // the app under it. No chip (no screen) drops the sender at once.
            let (hidden, is_hidden) = std::sync::mpsc::channel::<()>();
            Self::on_chip(move |chip| {
                chip.hide();
                let _ = hidden.send(());
            });
            let _ = is_hidden.recv_timeout(HIDE_WAIT);
            answer
        }

        fn on_bar(work: impl FnOnce(&Bar) + Send + 'static) {
            DispatchQueue::main().exec_async(move || bar_panel::with_bar(work));
        }

        fn on_chip(work: impl FnOnce(&crate::confirm::ConfirmChip) + Send + 'static) {
            DispatchQueue::main().exec_async(move || {
                CHIP.with(|chip| {
                    let mut chip = chip.borrow_mut();
                    if chip.is_none() {
                        // This closure runs on the main queue, so the marker is always there.
                        let Some(mtm) = MainThreadMarker::new() else { return };
                        *chip = crate::confirm::ConfirmChip::new(mtm);
                    }
                    match chip.as_ref() {
                        Some(chip) => work(chip),
                        None => tracing::warn!("the confirm chip could not be made: no screen"),
                    }
                });
            });
        }

        fn on_main(work: impl FnOnce(&mut DesktopOverlay) + Send + 'static) {
            DispatchQueue::main().exec_async(move || {
                OVERLAY.with(|overlay| match overlay.borrow_mut().as_mut() {
                    Some(overlay) => work(overlay),
                    None => tracing::warn!("overlay command dropped: the overlay is not installed"),
                });
            });
        }
    }
}
