//! The displays of this Mac: the number each one has in commands, where it lies, and how it is
//! described to the model.

use core_graphics::display::CGDisplay;
use osd_command::MAX_DISPLAYS;
use osd_engine::MAIN_DISPLAY;
use osd_input::{DesktopGeometry, DisplayGeometry, PictureGeometry, ScreenPoint};
use osd_inspect::Frame;
use osd_inspect::macos::Screen;
use osd_overlay::DisplayArea;
use osd_remote::DisplayInfo;
use std::time::Duration;

/// How long to wait for the main thread, the only one that knows the names, to tell them.
const NAMES_WAIT: Duration = Duration::from_millis(300);
/// Most characters of a display's name that are used.
const MAX_NAME_CHARS: usize = 40;
/// What macOS puts into the name of an iPad used as a display.
const SIDECAR: &str = "Sidecar";

/// A display as the window server has it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Connected {
    id: u32,
    frame: Frame,
    is_built_in: bool,
}

/// One of the displays.
#[derive(Debug, Clone, PartialEq)]
pub struct Display {
    number: u32,
    connected: Connected,
    picture_size: (f64, f64),
    /// Its name and the part of it windows may fill. Unknown until the main thread has told.
    screen: Option<Screen>,
}

impl Display {
    /// The number it has in commands.
    pub fn number(&self) -> u32 {
        self.number
    }

    /// What macOS calls it while it is connected.
    pub fn id(&self) -> u32 {
        self.connected.id
    }

    /// Its place on the desktop, in global points from the top left of the main display.
    pub fn frame(&self) -> Frame {
        self.connected.frame
    }

    /// Width and height of its picture, in pixels.
    pub fn picture_size(&self) -> (f64, f64) {
        self.picture_size
    }

    /// The part of it that the menu bar and the Dock leave free.
    pub fn usable(&self) -> Frame {
        self.screen.as_ref().map_or(self.connected.frame, |screen| screen.usable)
    }

    fn geometry(&self) -> DisplayGeometry {
        let Frame { x, y, width, height } = self.connected.frame;
        let picture = PictureGeometry {
            display_origin: ScreenPoint { x, y },
            points_per_pixel: width / self.picture_size.0,
            width: self.picture_size.0,
            height: self.picture_size.1,
        };
        DisplayGeometry { number: self.number, width, height, picture }
    }

    fn area(&self) -> DisplayArea {
        let Frame { x, y, width, height } = self.connected.frame;
        let points_per_pixel = width / self.picture_size.0;
        DisplayArea { number: self.number, x, y, width, height, points_per_pixel }
    }

    /// Its name as it may stand in a sentence. `None` when it has none, or it is not known yet.
    fn name(&self) -> Option<String> {
        self.screen.as_ref().map(|screen| plain(&screen.name)).filter(|name| !name.is_empty())
    }

    /// What the person would call it, told to the model.
    fn description(&self) -> String {
        match self.name() {
            _ if self.connected.is_built_in => "the Mac's own screen".to_owned(),
            Some(name) if name.contains(SIDECAR) => "an iPad".to_owned(),
            Some(name) => format!("a display called {name}"),
            None => "a display".to_owned(),
        }
    }

    /// What it is called on the phone, short enough for a button.
    fn title(&self) -> String {
        match self.name() {
            _ if self.connected.is_built_in => "Mac".to_owned(),
            Some(name) if name.contains(SIDECAR) => "iPad".to_owned(),
            Some(name) => name,
            None => format!("Display {}", self.number),
        }
    }
}

/// The name of a display as it may stand in a sentence: it comes from the device.
fn plain(name: &str) -> String {
    let is_plain = |character: &char| character.is_alphanumeric() || " .-_+()".contains(*character);
    name.chars().filter(is_plain).take(MAX_NAME_CHARS).collect::<String>().trim().to_owned()
}

/// All displays of this Mac. A display keeps its number for as long as it is connected.
#[derive(Debug, Clone, PartialEq)]
pub struct Displays {
    main: Display,
    others: Vec<Display>,
}

impl Displays {
    /// The displays there are now. The picture of the main one is as large as `picture_size`
    /// gives for its size in points, and the others are shown in no more detail than that one:
    /// the model aims as well in the smaller pictures and is done with them sooner. `None` when
    /// there is no display.
    pub fn now(picture_size: impl Fn(f64, f64) -> (f64, f64), screens: &[Screen]) -> Option<Self> {
        Self::arranged(&connected(), None, picture_size, screens)
    }

    /// The displays there are now, if anything about them is different.
    pub fn changed(&self, picture_size: impl Fn(f64, f64) -> (f64, f64)) -> Option<Self> {
        let found = connected();
        let is_same = found.iter().eq(self.iter().map(|display| &display.connected));
        // The main thread learns of a new display a moment later than the window server.
        if is_same && self.iter().all(|display| display.screen.is_some()) {
            return None;
        }
        let screens = osd_inspect::macos::screens_from_main_thread(NAMES_WAIT).unwrap_or_default();
        Self::arranged(&found, Some(self), picture_size, &screens).filter(|now| now != self)
    }

    /// Numbers what was `found`, the main display first: one that was there `before` keeps its
    /// number, and a new one takes the lowest that is free.
    fn arranged(
        found: &[Connected],
        before: Option<&Self>,
        picture_size: impl Fn(f64, f64) -> (f64, f64),
        screens: &[Screen],
    ) -> Option<Self> {
        let (main, others) = found.split_first()?;
        let known = |display: &Connected| {
            before?.others.iter().find(|known| known.id() == display.id).map(Display::number)
        };
        let mut taken: Vec<u32> = others.iter().filter_map(known).collect();
        let mut number_of = |display: &Connected| {
            known(display).unwrap_or_else(|| {
                let free = (MAIN_DISPLAY + 1..).find(|number| !taken.contains(number)).unwrap_or(u32::MAX);
                taken.push(free);
                free
            })
        };
        let pixels_per_point = picture_size(main.frame.width, main.frame.height).0 / main.frame.width;
        let numbered = |display: &Connected, number| Display {
            number,
            connected: *display,
            picture_size: picture_size(
                display.frame.width * pixels_per_point,
                display.frame.height * pixels_per_point,
            ),
            screen: screens.iter().find(|screen| screen.display_id == display.id).cloned(),
        };
        Some(Self {
            main: numbered(main, MAIN_DISPLAY),
            others: others.iter().map(|display| numbered(display, number_of(display))).collect(),
        })
    }

    /// The main display.
    pub fn main(&self) -> &Display {
        &self.main
    }

    /// Every display, the main one first.
    pub fn iter(&self) -> impl Iterator<Item = &Display> {
        std::iter::once(&self.main).chain(&self.others)
    }

    /// True when there is only the main one.
    pub fn is_single(&self) -> bool {
        self.others.is_empty()
    }

    /// The display with this number.
    ///
    /// # Errors
    /// Returns a message for the model when there is none.
    pub fn get(&self, number: u32) -> Result<&Display, String> {
        self.iter()
            .find(|display| display.number == number)
            .ok_or_else(|| format!("there is no display {number}"))
    }

    /// How the pictures of the displays sit on the desktop.
    pub fn geometry(&self) -> DesktopGeometry {
        DesktopGeometry::new(self.main.geometry(), self.others.iter().map(Display::geometry).collect())
    }

    /// Where the overlay draws.
    pub fn areas(&self) -> Vec<DisplayArea> {
        self.iter().map(Display::area).collect()
    }

    /// The displays as the person's phone is told of them.
    pub fn for_phone(&self) -> Vec<DisplayInfo> {
        let one = |display: &Display| {
            let (width, height) = display.picture_size;
            DisplayInfo { number: display.number, name: display.title(), width, height }
        };
        self.iter().map(one).collect()
    }

    /// The display that shows the most of `frame`, or the main one when none shows any of it.
    pub fn holding(&self, frame: Frame) -> &Display {
        let shown = |display: &Display| overlap(display.frame(), frame);
        self.others
            .iter()
            .fold(&self.main, |best, display| if shown(display) > shown(best) { display } else { best })
    }

    /// The display the keys go to: the one that holds the front window, or the main one when
    /// the app in front has none.
    pub fn with_front_window(&self) -> &Display {
        if self.is_single() {
            return &self.main;
        }
        let windows = osd_input::macos::windows_on_screen().unwrap_or_default();
        osd_inspect::macos::frontmost_app()
            .and_then(|app| osd_input::front_window_of(app.process_id, &windows).copied())
            .map_or(&self.main, |window| {
                self.holding(Frame { x: window.x, y: window.y, width: window.width, height: window.height })
            })
    }

    /// The app in front, and with several displays the one its window is on.
    pub fn app_in_front(&self) -> Option<String> {
        let app = osd_inspect::macos::frontmost_app()?.name;
        Some(match self.with_front_window().number() {
            _ if self.is_single() => app,
            MAIN_DISPLAY => format!("{app}, on the main display"),
            number => format!("{app}, on display {number}"),
        })
    }

    /// False once the display at `place` is gone, or lies elsewhere or is of another size than
    /// known here: positions in its picture are then no longer right.
    pub fn is_in_place_at(&self, place: ScreenPoint) -> bool {
        let number = self.geometry().display_at(place).number;
        let found = connected();
        self.get(number).is_ok_and(|display| {
            let is_main = found.first() == Some(&display.connected);
            if number == MAIN_DISPLAY { is_main } else { !is_main && found.contains(&display.connected) }
        })
    }

    /// What the model is told with a picture of `display`. Nothing when it is the only one,
    /// which the instructions speak of.
    pub fn about(&self, display: &Display) -> String {
        if self.is_single() {
            return String::new();
        }
        let (width, height) = display.picture_size;
        let main = format!("the main display ({})", self.main.description());
        let what = if display.number == MAIN_DISPLAY {
            main
        } else {
            format!("{} {} {main}", display.description(), side(display.frame(), self.main.frame()))
        };
        format!("{what}. Its picture is {width:.0} x {height:.0} pixels")
    }

    /// One line for the session log.
    pub fn summary(&self) -> String {
        let one = |display: &Display| {
            let Frame { x, y, width, height } = display.frame();
            let (across, down) = display.picture_size;
            format!(
                "{}: {} at {x:.0},{y:.0}, {width:.0} x {height:.0} points, picture {across:.0} x {down:.0}",
                display.number,
                display.description(),
            )
        };
        self.iter().map(one).collect::<Vec<_>>().join("; ")
    }
}

/// The displays the window server draws on, the main one first and the others from left to
/// right. Empty when it does not tell.
fn connected() -> Vec<Connected> {
    let main = CGDisplay::main().id;
    let mut found: Vec<Connected> = CGDisplay::active_displays()
        .unwrap_or_default()
        .into_iter()
        .map(CGDisplay::new)
        // One that shows the same as another is not a place of its own.
        .filter(|display| display.id == main || display.mirrors_display() == 0)
        .map(|display| {
            let bounds = display.bounds();
            let frame = Frame {
                x: bounds.origin.x,
                y: bounds.origin.y,
                width: bounds.size.width,
                height: bounds.size.height,
            };
            Connected { id: display.id, frame, is_built_in: display.is_builtin() }
        })
        .collect();
    found.sort_by(|a, b| {
        (a.id != main)
            .cmp(&(b.id != main))
            .then(a.frame.x.total_cmp(&b.frame.x))
            .then(a.frame.y.total_cmp(&b.frame.y))
    });
    found.truncate(MAX_DISPLAYS as usize);
    found
}

/// The area two frames share.
fn overlap(a: Frame, b: Frame) -> f64 {
    let along = |start_a: f64, size_a: f64, start_b: f64, size_b: f64| {
        ((start_a + size_a).min(start_b + size_b) - start_a.max(start_b)).max(0.0)
    };
    along(a.x, a.width, b.x, b.width) * along(a.y, a.height, b.y, b.height)
}

/// Where `display` lies as seen from `main`.
fn side(display: Frame, main: Frame) -> &'static str {
    if display.x >= main.x + main.width {
        "to the right of"
    } else if display.x + display.width <= main.x {
        "to the left of"
    } else if display.y >= main.y + main.height {
        "below"
    } else if display.y + display.height <= main.y {
        "above"
    } else {
        "beside"
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use osd_command::Point;

    const MAC: Connected =
        Connected { id: 1, frame: Frame { x: 0.0, y: 0.0, width: 1470.0, height: 956.0 }, is_built_in: true };
    const IPAD: Connected = Connected {
        id: 4,
        frame: Frame { x: 1470.0, y: 0.0, width: 1314.0, height: 985.0 },
        is_built_in: false,
    };
    const MONITOR: Connected = Connected {
        id: 7,
        frame: Frame { x: 0.0, y: -1080.0, width: 1920.0, height: 1080.0 },
        is_built_in: false,
    };

    fn picture_size(width: f64, height: f64) -> (f64, f64) {
        let (width, height) = osd_capture::picture_size(width, height, 1280);
        (f64::from(width), f64::from(height))
    }

    fn screens() -> Vec<Screen> {
        let screen = |display_id, name: &str, usable| Screen { display_id, name: name.to_owned(), usable };
        vec![
            screen(1, "Built-in Retina Display", Frame { y: 33.0, height: 862.0, ..MAC.frame }),
            screen(4, "Sidecar Display (AirPlay)", IPAD.frame),
            screen(7, "DELL <U2720Q>\n", MONITOR.frame),
        ]
    }

    fn arranged(found: &[Connected], before: Option<&Displays>) -> Displays {
        Displays::arranged(found, before, picture_size, &screens()).expect("displays")
    }

    /// The Mac alone, for tests of what needs displays but is not about them.
    pub fn only_the_mac() -> Displays {
        arranged(&[MAC], None)
    }

    /// The Mac with an iPad to the right of it.
    pub fn mac_and_ipad() -> Displays {
        arranged(&[MAC, IPAD], None)
    }

    fn numbers(displays: &Displays) -> Vec<(u32, u32)> {
        displays.iter().map(|display| (display.id(), display.number())).collect()
    }

    #[test]
    fn a_display_keeps_its_number_while_it_is_connected() {
        let both = arranged(&[MAC, IPAD, MONITOR], None);
        assert_eq!(numbers(&both), [(1, 1), (4, 2), (7, 3)]);
        let without_ipad = arranged(&[MAC, MONITOR], Some(&both));
        assert_eq!(numbers(&without_ipad), [(1, 1), (7, 3)]);
        let ipad_again = arranged(&[MAC, MONITOR, IPAD], Some(&without_ipad));
        assert_eq!(numbers(&ipad_again), [(1, 1), (7, 3), (4, 2)]);
    }

    #[test]
    fn a_display_that_becomes_the_main_one_is_number_one() {
        let both = mac_and_ipad();
        assert_eq!(numbers(&arranged(&[IPAD, MAC], Some(&both))), [(4, 1), (1, 2)]);
    }

    #[test]
    fn no_display_at_all_is_no_arrangement() {
        assert!(Displays::arranged(&[], None, picture_size, &[]).is_none());
    }

    #[test]
    fn the_model_is_told_what_a_display_is_and_where() {
        let displays = arranged(&[MAC, IPAD, MONITOR], None);
        let about = |number| displays.about(displays.get(number).expect("a display"));
        assert_eq!(
            about(2),
            "an iPad to the right of the main display (the Mac's own screen). Its picture is 1144 x 858 pixels"
        );
        assert!(about(3).starts_with("a display called DELL U2720Q above the main display"), "{}", about(3));
        let swapped = arranged(&[IPAD, MAC], Some(&displays));
        assert!(
            swapped
                .about(swapped.get(2).expect("the Mac"))
                .starts_with("the Mac's own screen to the left of the main display (an iPad)")
        );
    }

    #[test]
    fn no_picture_has_more_detail_than_that_of_the_main_display_or_is_wider_than_allowed() {
        let displays = arranged(&[MAC, IPAD, MONITOR], None);
        let sizes: Vec<_> = displays.iter().map(Display::picture_size).collect();
        assert_eq!(sizes, [(1280.0, 832.0), (1144.0, 858.0), (1280.0, 720.0)]);
    }

    #[test]
    fn a_display_without_a_name_is_still_described() {
        let displays = Displays::arranged(&[MAC, IPAD], None, picture_size, &[]).expect("displays");
        let ipad = displays.get(2).expect("the iPad");
        assert!(displays.about(ipad).starts_with("a display to the right of"));
        assert_eq!(ipad.usable(), IPAD.frame);
    }

    #[test]
    fn a_window_belongs_to_the_display_that_shows_most_of_it() {
        let displays = mac_and_ipad();
        let on = |x: f64, width: f64| displays.holding(Frame { x, y: 100.0, width, height: 500.0 }).number();
        assert_eq!((on(100.0, 800.0), on(1600.0, 800.0)), (1, 2));
        assert_eq!((on(1000.0, 800.0), on(1200.0, 800.0)), (1, 2));
        assert_eq!(on(9000.0, 100.0), 1, "a window on no display counts as the main one's");
    }

    #[test]
    fn positions_and_drawings_go_to_the_right_display() {
        let displays = mac_and_ipad();
        let place = displays.geometry().to_screen(Point::on_display(2, 572.0, 429.0)).expect("a place");
        assert_eq!((place.x, place.y), (1470.0 + 657.0, 492.75));
        let areas = displays.areas();
        assert_eq!((areas[1].number, areas[1].x, areas[1].width), (2, 1470.0, 1314.0));
        assert_eq!(displays.get(3).expect_err("no such display"), "there is no display 3");
    }
}
