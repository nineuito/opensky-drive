//! The overlay of the whole desktop: a window over each display.

use crate::cursor::Mood;
use crate::window::OverlayWindow;
use objc2::MainThreadMarker;
use objc2_app_kit::NSScreen;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use osd_command::{Command, Point};
use std::path::Path;

/// A display to draw on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayArea {
    /// The number the display has in commands; the main one is 1.
    pub number: u32,
    /// Left edge in global screen points, measured from the top left of the main display.
    pub x: f64,
    /// Top edge.
    pub y: f64,
    /// Width in points.
    pub width: f64,
    /// Height in points.
    pub height: f64,
    /// Screen points covered by one pixel of its picture.
    pub points_per_pixel: f64,
}

/// The overlay windows of all displays. Lives on the main thread.
pub struct DesktopOverlay {
    mtm: MainThreadMarker,
    main: OverlayWindow,
    others: Vec<(DisplayArea, OverlayWindow)>,
    /// What a window that is added later has to show like the others.
    mood: Mood,
    is_cursor_enabled: bool,
    progress: Option<f64>,
    is_visible_in_recordings: bool,
    hud: Option<String>,
}

impl DesktopOverlay {
    /// Creates the overlay over the main display. `None` when there is no screen to draw on.
    pub fn new(mtm: MainThreadMarker, points_per_pixel: f64) -> Option<Self> {
        // The first screen is the main display, the same one input coordinates are mapped to.
        // `mainScreen` would follow keyboard focus to another display.
        let frame = NSScreen::screens(mtm).firstObject()?.frame();
        Some(Self {
            mtm,
            main: OverlayWindow::new(mtm, frame, points_per_pixel)?,
            others: Vec::new(),
            mood: Mood::Idle,
            is_cursor_enabled: true,
            progress: None,
            is_visible_in_recordings: false,
            hud: None,
        })
    }

    /// Puts a window over each of `areas`, the main display among them. The windows of displays
    /// that stay as they are keep what is drawn on them.
    pub fn set_displays(&mut self, areas: &[DisplayArea]) {
        let Some(main) = areas.iter().find(|area| area.number == 1) else { return };
        if self.main.frame() == frame_of(main, main.height) {
            self.main.set_points_per_pixel(main.points_per_pixel);
        } else if let Some(window) = self.window_over(main, main.height) {
            self.main = window;
            self.main.set_hud(self.hud.as_deref());
        }
        let mut before = std::mem::take(&mut self.others);
        for area in areas.iter().filter(|area| area.number != 1) {
            let window = match before.iter().position(|(known, _)| known == area) {
                Some(index) => Some(before.swap_remove(index).1),
                None => self.window_over(area, main.height),
            };
            self.others.extend(window.map(|window| (*area, window)));
        }
    }

    /// A new window that looks as the others do.
    fn window_over(&self, area: &DisplayArea, main_height: f64) -> Option<OverlayWindow> {
        let mut window = OverlayWindow::new(self.mtm, frame_of(area, main_height), area.points_per_pixel)?;
        window.set_visible_in_recordings(self.is_visible_in_recordings);
        window.set_cursor_mood(self.mood);
        window.set_cursor_enabled(self.is_cursor_enabled);
        window.set_cursor_progress(self.progress);
        Some(window)
    }

    fn windows(&mut self) -> impl Iterator<Item = (u32, &mut OverlayWindow)> {
        let others = self.others.iter_mut().map(|(area, window)| (area.number, window));
        std::iter::once((1, &mut self.main)).chain(others)
    }

    /// The window number of the main display's overlay.
    pub fn window_number(&self) -> isize {
        self.main.window_number()
    }

    /// Applies a drawing command. Commands that are not annotations are ignored.
    pub fn apply(&mut self, command: &Command) {
        let Command::Draw(shape) = command else {
            return self.windows().for_each(|(_, window)| window.apply(command));
        };
        // A shape drawn again on another display is no longer on the one it was on.
        let erase = shape.id.clone().map(|id| Command::Clear { id: Some(id) });
        let display = shape.display();
        for (number, window) in self.windows() {
            if number == display {
                window.apply(command);
            } else if let Some(erase) = &erase {
                window.apply(erase);
            }
        }
    }

    /// Glides the agent cursor to a picture position, showing it if it was not yet placed. On
    /// another display than before it appears there at once.
    pub fn set_cursor(&mut self, point: Point) {
        for (number, window) in self.windows() {
            if number == point.display() {
                window.set_cursor(point);
            } else {
                window.hide_cursor();
            }
        }
    }

    /// Takes the agent cursor off the screen until it is next given a position.
    pub fn hide_cursor(&mut self) {
        self.windows().for_each(|(_, window)| window.hide_cursor());
    }

    /// Shows a click where the agent cursor is.
    pub fn click_cursor(&mut self) {
        self.windows().for_each(|(_, window)| window.click_cursor());
    }

    /// Shows on the agent cursor what the assistant is doing.
    pub fn set_cursor_mood(&mut self, mood: Mood) {
        self.mood = mood;
        self.windows().for_each(|(_, window)| window.set_cursor_mood(mood));
    }

    /// Shows how loud the voice is on the agent cursor, from 0 to 1.
    pub fn set_cursor_level(&mut self, level: f64) {
        self.windows().for_each(|(_, window)| window.set_cursor_level(level));
    }

    /// Shows how much of a task is done around the agent cursor; `None` takes it away.
    pub fn set_cursor_progress(&mut self, done: Option<f64>) {
        self.progress = done;
        self.windows().for_each(|(_, window)| window.set_cursor_progress(done));
    }

    /// Turns the agent cursor on or off. Drawings are not affected.
    pub fn set_cursor_enabled(&mut self, is_enabled: bool) {
        self.is_cursor_enabled = is_enabled;
        self.windows().for_each(|(_, window)| window.set_cursor_enabled(is_enabled));
    }

    /// Shows `line` in a pill at the top of the main display, or takes it away with `None`.
    pub fn set_hud(&mut self, line: Option<String>) {
        self.main.set_hud(line.as_deref());
        self.hud = line;
    }

    /// Lets screen recordings and screen sharing see the drawings, or hides them again.
    pub fn set_visible_in_recordings(&mut self, is_visible: bool) {
        self.is_visible_in_recordings = is_visible;
        self.windows().for_each(|(_, window)| window.set_visible_in_recordings(is_visible));
    }

    /// Updates the picture scale of the main display.
    pub fn set_points_per_pixel(&mut self, points_per_pixel: f64) {
        self.main.set_points_per_pixel(points_per_pixel);
    }

    /// Renders the overlay of one display to a PNG file: the one `region` is on, or the main
    /// one. See [`OverlayWindow::snapshot_region_png`].
    ///
    /// # Errors
    /// Returns a description of the step that failed.
    pub fn snapshot_region_png(
        &self,
        path: &Path,
        is_in_motion: bool,
        region: Option<(Point, CGSize)>,
    ) -> Result<(), String> {
        let display = region.map_or(1, |(centre, _)| centre.display());
        let window = match self.others.iter().find(|(area, _)| area.number == display) {
            Some((_, window)) => window,
            None => &self.main,
        };
        window.snapshot_region_png(path, is_in_motion, region)
    }
}

/// The area in AppKit's coordinates, which start at the bottom left of the main display.
fn frame_of(area: &DisplayArea, main_height: f64) -> CGRect {
    let origin = CGPoint::new(area.x, main_height - area.y - area.height);
    CGRect::new(origin, CGSize::new(area.width, area.height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn areas_are_turned_into_frames_that_start_at_the_bottom_left() {
        let area =
            |x, y, width, height| DisplayArea { number: 2, x, y, width, height, points_per_pixel: 1.0 };
        let main = frame_of(&area(0.0, 0.0, 1470.0, 956.0), 956.0);
        assert_eq!((main.origin.x, main.origin.y), (0.0, 0.0));
        let right = frame_of(&area(1470.0, 0.0, 1314.0, 985.0), 956.0);
        assert_eq!((right.origin.x, right.origin.y, right.size.height), (1470.0, -29.0, 985.0));
        let above = frame_of(&area(0.0, -600.0, 1000.0, 600.0), 956.0);
        assert_eq!((above.origin.x, above.origin.y), (0.0, 956.0));
    }
}
