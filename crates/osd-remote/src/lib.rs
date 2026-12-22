//! Remote control of the Mac from a phone: a small web server that only this Mac can reach, for
//! a private tunnel to pass on. Its page shows the screen, takes requests for the assistant, and
//! lets the person click and type on the Mac themselves.
//!
//! What there is to see and to control is behind [`Desk`], so the server can be run without a
//! Mac's screen.

mod entrance;
mod hub;
mod key;
mod qr;
mod screen;
mod server;
mod tunnel;

pub use entrance::Entrance;
pub use hub::{DisplayInfo, Hub, Line, News, Speaker, State};
pub use key::AccessKey;
pub use qr::{QrCode, qr_code};
pub use screen::View;
pub use server::{Server, link};
pub use tunnel::close_tunnels;
use tunnel::{Tunnel, TunnelError};

use osd_capture::Pixels;
use osd_command::Command;

/// The port the server listens on, and the tunnel passes on under the same number.
pub const PORT: u16 = 47_590;

/// The Mac, as the server sees it. The methods may block: they are called off the thread that
/// serves the page.
pub trait Desk: Send + Sync + 'static {
    /// Takes a picture of a part of a display, with four bytes a pixel: blue, green, red and one
    /// that is not used.
    ///
    /// # Errors
    /// Returns a message for the person when none can be taken.
    fn look(&self, view: &View) -> Result<Pixels, String>;

    /// Passes on to the assistant what the person wrote.
    fn ask(&self, text: String);

    /// Stops what the assistant says and does.
    fn stop(&self);

    /// Carries out what the person does themselves: a click, a key, some text.
    ///
    /// # Errors
    /// Returns a message for the person when it could not be done.
    fn act(&self, command: Command) -> Result<(), String>;

    /// Told when the first page connects (true) and when the last one is gone (false).
    fn on_watched(&self, is_watched: bool);
}
