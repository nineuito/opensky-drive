//! The OpenSkyDrive command language.
//!
//! The engine controls the Mac by emitting plain text, one command per line.
//! This crate turns those lines into typed [`Command`] values. It is pure and
//! platform independent, so it can be tested anywhere.
//!
//! Coordinates are pixels in the picture the model was last shown, with the
//! origin at the top-left corner. With several displays there is a picture of
//! each: positions are on the main one, or on the one named by a line such as
//! `on display 2` before them. A position can also carry the number itself:
//! `2:640,360`.
//!
//! ```
//! use osd_command::{parse_line, Command, MouseButton};
//!
//! let command = parse_line("click right 640,360").unwrap();
//! assert!(matches!(command, Command::Click { button: MouseButton::Right, .. }));
//! ```

mod color;
mod draw;
pub mod grid;
mod key;
mod parse;
pub mod web_address;

use std::fmt;

pub use color::Color;
pub use draw::{Shape, ShapeKind, Style};
pub use key::{Key, KeyChord, Modifiers, NamedKey};
/// What `window` does to the frontmost window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowAction {
    /// Fill the left half of the screen.
    Left,
    /// Fill the right half of the screen.
    Right,
    /// Fill the screen, below the menu bar and beside the Dock.
    Maximize,
    /// Stand in the middle of the screen, taking up this much of its width and height in
    /// hundredths, or as large as it is.
    Center(Option<(u32, u32)>),
    /// Cover the whole screen with the menu bar and the Dock gone (true), or leave that mode.
    FullScreen(bool),
    /// Send the window to the Dock.
    Minimize,
    /// Close the window.
    Close,
    /// Move it to the display with this number.
    ToDisplay(u32),
}

pub use parse::{
    MAX_ELEMENT_TEXT_CHARS, MAX_KEY_PRESSES, MAX_TARGETS, MAX_WAIT_TEXT_CHARS, ParseError, parse_batch,
    parse_line, parse_line_on,
};

/// What a `wait` line waits for.
#[derive(Debug, Clone, PartialEq)]
pub enum WaitCondition {
    /// Until the picture changes, or only the part between two corners when given.
    Changed {
        /// Top-left and bottom-right corners, in picture pixels; `None` watches all of it.
        region: Option<(Point, Point)>,
    },
    /// Until the picture stops changing.
    Still,
    /// Until this text shows in the front window, as Accessibility reads it.
    Text(String),
}

/// How far apart the pictures of two displays lie, in picture pixels: further than any
/// picture is wide and any number in a command is large.
const DISPLAY_STRIDE: f64 = 1_000_000.0;
/// The number of the main display.
pub const MAIN_DISPLAY: u32 = 1;
/// The highest number a display can have.
pub const MAX_DISPLAYS: u32 = 9;

/// A point in picture pixels, origin top-left.
///
/// The pictures of several displays lie side by side in one plane, so a point says both which
/// display it is on and where in the picture of that display. The main display is number 1 and
/// comes first: a point on it is simply a position in its picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    /// Horizontal position in picture pixels.
    pub x: f64,
    /// Vertical position in picture pixels.
    pub y: f64,
}

impl Point {
    /// Creates a point from its two coordinates.
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    /// The point at `x`, `y` in the picture of the display with this number, counted from 1.
    pub fn on_display(number: u32, x: f64, y: f64) -> Self {
        Self::new(x + f64::from(number.saturating_sub(MAIN_DISPLAY)) * DISPLAY_STRIDE, y)
    }

    /// The number of the display the point is on.
    pub fn display(self) -> u32 {
        // A little to the left of the main picture is still on its display.
        (self.x / DISPLAY_STRIDE).floor().clamp(0.0, f64::from(MAX_DISPLAYS - MAIN_DISPLAY)) as u32
            + MAIN_DISPLAY
    }

    /// Where the point is in the picture of its display.
    pub fn in_picture(self) -> Self {
        Self::new(self.x - f64::from(self.display() - MAIN_DISPLAY) * DISPLAY_STRIDE, self.y)
    }

    /// The position as a line writes it whose other positions are on `display`: `640,360`, or
    /// `2:640,360` when it is on another one. Up to two decimals.
    fn written_on(self, display: u32) -> String {
        let Self { x, y } = self.in_picture();
        let rounded = |value: f64| (value * 100.0).round() / 100.0;
        let number = if self.display() == display { String::new() } else { format!("{}:", self.display()) };
        format!("{number}{},{}", rounded(x), rounded(y))
    }
}

/// The way positions are told: `640,360`, and `640,360 on display 2` away from the main one.
impl fmt::Display for Point {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { x, y } = self.in_picture();
        match formatter.precision() {
            Some(precision) => write!(formatter, "{x:.precision$},{y:.precision$}")?,
            None => write!(formatter, "{x},{y}")?,
        }
        if self.display() == MAIN_DISPLAY {
            Ok(())
        } else {
            write!(formatter, " on display {}", self.display())
        }
    }
}

/// Where a pointer move ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MoveTarget {
    /// An absolute position in the picture.
    Absolute(Point),
    /// An offset from the current pointer position, in picture pixels.
    Relative {
        /// Horizontal offset.
        dx: f64,
        /// Vertical offset.
        dy: f64,
    },
}

/// A mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseButton {
    /// The primary button.
    Left,
    /// The secondary button.
    Right,
    /// The middle button.
    Middle,
}

/// Something that can be held down until `release`.
#[derive(Debug, Clone, PartialEq)]
pub enum HoldTarget {
    /// A mouse button.
    Button(MouseButton),
    /// A key or a modifier chord.
    Key(KeyChord),
}

/// What a pointer command aimed by description does once its positions are known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AimedAction {
    /// Move the pointer to the one target.
    Move,
    /// Click the one target.
    Click {
        /// Which button to click.
        button: MouseButton,
        /// Number of clicks: 1 single, 2 double, 3 triple.
        count: u8,
    },
    /// Drag from the first target through the rest.
    Drag {
        /// Which button is held during the drag.
        button: MouseButton,
    },
}

impl AimedAction {
    /// The command with coordinates that carries this action out at `points`, one per
    /// target and in the same order. `None` when the number of points does not fit.
    pub fn at(self, points: &[Point]) -> Option<Command> {
        match (self, points) {
            (Self::Move, [point]) => {
                Some(Command::Move { target: MoveTarget::Absolute(*point), speed: None })
            }
            (Self::Click { button, count }, [point]) => {
                Some(Command::Click { button, count, at: Some(*point) })
            }
            (Self::Drag { button }, [_, _, ..]) => Some(Command::Drag { button, path: points.to_vec() }),
            _ => None,
        }
    }
}

/// One parsed command.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Move the pointer. `speed` is screen points per second; `None` uses the session preset.
    Move {
        /// Where the move ends.
        target: MoveTarget,
        /// Optional speed override in screen points per second.
        speed: Option<f64>,
    },
    /// Click a mouse button, optionally moving to `at` first.
    Click {
        /// Which button to click.
        button: MouseButton,
        /// Number of clicks: 1 single, 2 double, 3 triple.
        count: u8,
        /// Optional position to click at; `None` clicks where the pointer is.
        at: Option<Point>,
    },
    /// Press at the first point, move through the rest, release at the last.
    Drag {
        /// Which button is held during the drag.
        button: MouseButton,
        /// At least two points.
        path: Vec<Point>,
    },
    /// Scroll by whole pixels. Positive `dy` scrolls the content down.
    Scroll {
        /// Vertical amount in pixels.
        dy: i32,
        /// Horizontal amount in pixels.
        dx: i32,
        /// Optional position to scroll at; `None` scrolls where the pointer is.
        at: Option<Point>,
    },
    /// Press and release a key chord.
    Press(KeyChord),
    /// Press several key chords one after another, the whole row `times` times over.
    Keys {
        /// The chords, in the order they are pressed. Never empty.
        chords: Vec<KeyChord>,
        /// How many times the row is pressed. At least 1.
        times: u32,
    },
    /// Hold a key, modifier chord or mouse button until `release`.
    Hold(HoldTarget),
    /// Release everything currently held.
    Release,
    /// Type literal text.
    Text(String),
    /// Trigger a named system shortcut, for example `spotlight`.
    Hotkey(String),
    /// Pause for the given number of milliseconds.
    Sleep {
        /// Pause length in milliseconds.
        milliseconds: u64,
    },
    /// Wait until something happens on the screen, at most `up_to_milliseconds`. Not
    /// happening in that time fails the line, so the rest of the batch does not run.
    Wait {
        /// What is waited for.
        condition: WaitCondition,
        /// The longest wait in milliseconds.
        up_to_milliseconds: u64,
    },
    /// Bring an app to the front by name, starting it if it is not running.
    Open(String),
    /// Open a web page (http or https only) in the default browser.
    OpenAddress(String),
    /// Open a document or a folder in its usual app: a path from `/` or `~/` on.
    OpenPath(String),
    /// Arrange the frontmost window.
    Window(WindowAction),
    /// The positions in the lines after this one are on the display with this number.
    OnDisplay(u32),
    /// Ask where things are in the picture: descriptions separated by `;`.
    Find(String),
    /// A pointer command aimed at things described in words instead of at coordinates. The
    /// positions are looked up when it runs.
    Aimed {
        /// What to do at the positions.
        action: AimedAction,
        /// One description for a move or a click; two or more for a drag.
        targets: Vec<String>,
    },
    /// Ask for an enlarged picture of the area around a point.
    Zoom(Point),
    /// Ask for a text snapshot of the accessibility tree.
    Inspect,
    /// Ask for the front window as a short page of text, with its controls numbered.
    Read,
    /// Act on a control numbered by the last `read`.
    Element {
        /// The control's number, `#N`.
        number: usize,
        /// What to do with it.
        action: ElementAction,
    },
    /// Name a grid of cells on the screen, so its cells can be used as positions.
    Grid {
        /// The grid's name, used as `NAME:e4`.
        name: String,
        /// Where it is and how it is cut.
        grid: grid::Grid,
    },
    /// End the current turn.
    Stop,
    /// Draw or replace an annotation on the overlay.
    Draw(Shape),
    /// Remove annotations: one by id, or all when `id` is `None`.
    Clear {
        /// The annotation to remove; `None` removes all of them.
        id: Option<String>,
    },
}

/// What to do with a control numbered by `read`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElementAction {
    /// Click it.
    Press,
    /// Click it, select what it holds, and type this text in its place.
    Fill(String),
    /// Click it to open its list, then choose the option with this name.
    Pick(String),
}

impl Command {
    /// True for commands that only change the overlay and never touch input.
    pub fn is_annotation(&self) -> bool {
        matches!(self, Command::Draw(_) | Command::Clear { .. })
    }
}
