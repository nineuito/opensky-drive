//! What the assistant sees: pictures of the displays, and which of them the model has.

use crate::batch;
use crate::displays::{Display, Displays};
use osd_capture::macos::ScreenCapturer;
use osd_capture::{CaptureError, ChangeDetector, Frame, Pixels, Region};
use osd_engine::{DisplayPicture, MAIN_DISPLAY};
use std::collections::HashMap;

/// One display, as it is looked at.
struct Eye {
    display: Display,
    /// What the model is told with a picture of it.
    about: String,
    /// Made at the first look, and anew after one that failed.
    capturer: Option<ScreenCapturer>,
    /// The picture the model has of it.
    seen: ChangeDetector,
}

impl Eye {
    fn open(&mut self) -> Option<&ScreenCapturer> {
        if self.capturer.is_none() {
            let width = self.display.picture_size().0 as u32;
            match ScreenCapturer::for_display(self.display.id(), width, batch::is_hidden_from_pictures) {
                Ok(capturer) => self.capturer = Some(capturer),
                Err(error) => tracing::error!(%error, "screen capture is unavailable"),
            }
        }
        self.capturer.as_ref()
    }

    /// What was captured. After a failure the next look starts afresh, in case the capturer
    /// itself went bad.
    fn checked<T>(&mut self, result: Result<T, CaptureError>) -> Option<T> {
        result
            .inspect_err(|error| {
                tracing::error!(%error, display = self.display.number(), "could not take a picture");
                self.capturer = None;
            })
            .ok()
    }
}

/// The pictures of all displays, taken at one moment: the main one's first.
#[derive(Debug, Clone)]
pub struct Look {
    frames: Vec<(u32, Frame)>,
}

impl Look {
    /// Each picture with the number of its display.
    pub fn iter(&self) -> impl Iterator<Item = (u32, &Frame)> {
        self.frames.iter().map(|(number, frame)| (*number, frame))
    }

    /// The picture of one display, unless it could not be taken.
    pub fn of(&self, number: u32) -> Option<&Frame> {
        self.iter().find(|(display, _)| *display == number).map(|(_, frame)| frame)
    }
}

/// The pictures of a look that go to the model.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct NewPictures {
    /// Of the display in use.
    pub in_use: Option<DisplayPicture>,
    /// Of the others.
    pub others: Vec<DisplayPicture>,
}

/// Looks at the displays and remembers which pictures of them the model has.
pub struct Sight {
    /// The main display first.
    eyes: Vec<Eye>,
}

impl Sight {
    /// Will look at `displays`.
    pub fn new(displays: &Displays) -> Self {
        let mut sight = Self { eyes: Vec::new() };
        sight.follow(displays);
        sight
    }

    /// Goes on with `displays`. What the model has seen of a display that is as it was counts.
    pub fn follow(&mut self, displays: &Displays) {
        let mut before = std::mem::take(&mut self.eyes);
        let eye = |display: &Display| {
            let about = displays.about(display);
            match before.iter().position(|eye| eye.display == *display && eye.about == about) {
                Some(index) => before.swap_remove(index),
                None => {
                    Eye { display: display.clone(), about, capturer: None, seen: ChangeDetector::default() }
                }
            }
        };
        self.eyes = displays.iter().map(eye).collect();
    }

    /// Starts afresh for a conversation in which nothing was seen yet.
    pub fn forget(&mut self) {
        for eye in &mut self.eyes {
            eye.seen = ChangeDetector::default();
        }
    }

    fn eye(&self, number: u32) -> Option<&Eye> {
        self.eyes.iter().find(|eye| eye.display.number() == number)
    }

    fn eye_mut(&mut self, number: u32) -> Option<&mut Eye> {
        self.eyes.iter_mut().find(|eye| eye.display.number() == number)
    }

    /// Takes pictures of all displays at once. `None` when the main one's could not be taken.
    pub fn look(&mut self) -> Option<Look> {
        for eye in &mut self.eyes {
            eye.open();
        }
        let capturers: Vec<_> = self.eyes.iter().filter_map(|eye| eye.capturer.as_ref()).collect();
        let results = ScreenCapturer::capture_together(&capturers);
        let open = self.eyes.iter_mut().filter(|eye| eye.capturer.is_some());
        let frames: Vec<_> = open
            .zip(results)
            .filter_map(|(eye, result)| Some((eye.display.number(), eye.checked(result)?)))
            .collect();
        frames.first().is_some_and(|(number, _)| *number == MAIN_DISPLAY).then_some(Look { frames })
    }

    fn capture<T>(
        &mut self,
        number: u32,
        capture: impl FnOnce(&ScreenCapturer) -> Result<T, CaptureError>,
    ) -> Option<T> {
        let eye = self.eye_mut(number)?;
        let result = capture(eye.open()?);
        eye.checked(result)
    }

    /// Takes a picture of one display.
    pub fn look_at(&mut self, number: u32) -> Option<Frame> {
        self.capture(number, ScreenCapturer::capture)
    }

    /// Takes an enlarged picture of a part of one display, as [`ScreenCapturer::capture_region`].
    pub fn look_closer(&mut self, number: u32, region: Region, shows_cursor: bool) -> Option<Frame> {
        self.capture(number, |capturer| capturer.capture_region(region, shows_cursor))
    }

    /// Takes a picture of `area`, in global points, on `display`, as
    /// [`ScreenCapturer::capture_area`].
    pub fn look_at_area(&mut self, display: &Display, area: osd_inspect::Frame, width: u32) -> Option<Frame> {
        let origin = display.frame();
        let (x, y) = (area.x - origin.x, area.y - origin.y);
        self.capture(display.number(), |capturer| capturer.capture_area(x, y, area.width, area.height, width))
    }

    /// Takes a picture of one display as raw pixels.
    pub fn pixels(&mut self, number: u32) -> Option<Pixels> {
        self.capture(number, ScreenCapturer::capture_pixels)
    }

    /// True when a display in `look` differs visibly from the picture the model has.
    pub fn has_news(&self, look: &Look) -> bool {
        look.iter().any(|(number, frame)| self.eye(number).is_some_and(|eye| eye.seen.is_new(frame)))
    }

    /// True when `frame` shows what the model's picture of that display shows, cell for cell.
    pub fn shows_the_same(&self, number: u32, frame: &Frame) -> bool {
        self.eye(number).is_some_and(|eye| eye.seen.shows_the_same(frame))
    }

    /// The pictures of `look` for the model: those of the displays it `needs`, and of any other
    /// that shows something new. From here on the model has them.
    pub fn hand_over(&mut self, look: Look, needs: &[u32], in_use: u32) -> NewPictures {
        let mut pictures = NewPictures::default();
        for (number, frame) in look.frames {
            let is_known = !needs.contains(&number) && self.shows_the_same(number, &frame);
            let Some(eye) = self.eye_mut(number).filter(|_| !is_known) else { continue };
            eye.seen.remember(&frame);
            let picture = DisplayPicture { number, about: eye.about.clone(), jpeg: frame.jpeg };
            if number == in_use {
                pictures.in_use = Some(picture);
            } else {
                pictures.others.push(picture);
            }
        }
        pictures
    }

    /// The thumbnails of the pictures the model has, by display.
    pub fn seen(&self) -> HashMap<u32, Vec<u8>> {
        self.eyes.iter().map(|eye| (eye.display.number(), eye.seen.last().to_vec())).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::displays::tests::{mac_and_ipad, only_the_mac};

    /// A picture of a screen of one brightness, which is also its JPEG here.
    fn frame(brightness: u8) -> Frame {
        Frame { jpeg: vec![brightness], width: 1280, height: 832, thumbnail: vec![brightness; 2560] }
    }

    fn look(main: u8, ipad: u8) -> Look {
        Look { frames: vec![(1, frame(main)), (2, frame(ipad))] }
    }

    /// A display's number and the brightness of its picture.
    type Shown = (u32, u8);

    /// The picture of the display in use, and those of the others.
    fn shown(pictures: &NewPictures) -> (Option<Shown>, Vec<Shown>) {
        let shown = |picture: &DisplayPicture| (picture.number, picture.jpeg[0]);
        (pictures.in_use.as_ref().map(shown), pictures.others.iter().map(shown).collect())
    }

    #[test]
    fn only_what_is_needed_or_new_goes_to_the_model() {
        let mut sight = Sight::new(&mac_and_ipad());
        assert_eq!(shown(&sight.hand_over(look(10, 50), &[1], 1)), (Some((1, 10)), vec![(2, 50)]));
        assert_eq!(shown(&sight.hand_over(look(10, 50), &[1], 1)), (Some((1, 10)), vec![]));
        assert_eq!(shown(&sight.hand_over(look(10, 50), &[2], 2)), (Some((2, 50)), vec![]));
        assert_eq!(shown(&sight.hand_over(look(90, 50), &[2], 2)), (Some((2, 50)), vec![(1, 90)]));
        assert_eq!(shown(&sight.hand_over(look(90, 50), &[], 2)), (None, vec![]));
    }

    #[test]
    fn a_new_conversation_gets_every_display_again() {
        let mut sight = Sight::new(&mac_and_ipad());
        sight.hand_over(look(10, 50), &[1], 1);
        assert!(!sight.has_news(&look(10, 50)) && sight.has_news(&look(10, 90)));
        sight.forget();
        assert!(sight.has_news(&look(10, 50)));
        assert_eq!(shown(&sight.hand_over(look(10, 50), &[1], 1)), (Some((1, 10)), vec![(2, 50)]));
    }

    #[test]
    fn a_display_that_stays_as_it_was_is_not_shown_again() {
        let mut sight = Sight::new(&mac_and_ipad());
        let pictures = sight.hand_over(look(10, 50), &[2], 2);
        let about = |picture: &DisplayPicture| picture.about.clone();
        let ipad = pictures.in_use.as_ref().map(about).expect("the iPad");
        assert!(ipad.starts_with("an iPad to the right of the main display"), "{ipad}");
        assert!(about(&pictures.others[0]).starts_with("the main display"), "{:?}", pictures.others[0]);
        sight.follow(&mac_and_ipad());
        assert!(sight.shows_the_same(1, &frame(10)) && sight.shows_the_same(2, &frame(50)));
    }

    #[test]
    fn a_display_shown_for_the_first_time_makes_the_model_see_which_is_which() {
        let mut sight = Sight::new(&only_the_mac());
        let only = Look { frames: vec![(1, frame(10))] };
        let pictures = sight.hand_over(only.clone(), &[1], 1);
        assert_eq!(pictures.in_use, Some(vec![10].into()), "there is nothing to tell of the only one");
        sight.follow(&mac_and_ipad());
        assert_eq!(shown(&sight.hand_over(look(10, 50), &[], 1)), (Some((1, 10)), vec![(2, 50)]));
        sight.follow(&only_the_mac());
        assert_eq!(sight.seen().keys().copied().collect::<Vec<_>>(), [1]);
        assert!(sight.has_news(&only));
    }
}
