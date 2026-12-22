//! The bar at the top of the main display: what it can say, and where everything in it lies.
//! Pure, in points from the bar's top left corner; `bar_panel` draws it.

/// How wide the bar is on each side of the camera housing: two signs with empty space around them.
const SIDE: f64 = END * 2.0 + SIGN * 2.0;
/// What takes the place of the camera housing on a display without one, or beside it.
const MIDDLE: f64 = 150.0;
/// The least height of the row with the signs.
const MIN_ROW: f64 = 28.0;
/// Empty space at both ends of the row, and beside the camera housing.
const END: f64 = 8.0;
/// How wide each sign of the row is.
const SIGN: f64 = 31.0;
/// Empty space beside what is under the row, and under it.
const MARGIN: f64 = 14.0;
const FOOT: f64 = 11.0;
/// Empty space between two things under the row.
const GAP: f64 = 8.0;
/// How high the line about the task is, with the line that fills under it.
const TASK: f64 = 20.0;
/// The side of the button that stops the assistant.
const STOP: f64 = 26.0;
/// How high the field to write in is.
const FIELD: f64 = 30.0;
/// How far the lower corners are cut.
pub const CUT: f64 = 9.0;
/// Within this distance of the middle of a display the bar is drawn to it.
const SNAP: f64 = 30.0;

/// The longest words shown whole while they are spoken. More of them are cut from the front.
const MAX_SPOKEN: usize = 150;

/// What the bar says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    /// The person's own words, as they were understood.
    Heard(String),
    /// What the assistant is doing.
    Doing(String),
    /// What the assistant is saying: the end of it, when it is long.
    Said(String),
    /// What the assistant wrote instead of saying it.
    Written(String),
}

impl Line {
    /// The words as they fit in.
    pub fn text(&self) -> String {
        match self {
            Self::Heard(text) | Self::Doing(text) | Self::Written(text) => tidy(text),
            Self::Said(text) => end_of(&tidy(text), MAX_SPOKEN),
        }
    }

    /// The most lines it takes up.
    pub fn max_lines(&self) -> usize {
        match self {
            Self::Doing(_) => 1,
            Self::Heard(_) | Self::Said(_) => 3,
            Self::Written(_) => 10,
        }
    }
}

/// The text with every run of spaces and line breaks as one space.
fn tidy(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The last words of `text`, at most `most` characters of them.
fn end_of(text: &str, most: usize) -> String {
    let count = text.chars().count();
    if count <= most {
        return text.to_owned();
    }
    let end: String = text.chars().skip(count - most).collect();
    let whole = end.split_once(' ').map_or(end.as_str(), |(_, whole)| whole);
    format!("…{whole}")
}

/// A line about the open task and how much of it is done, from 0 to 1.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskLine {
    /// What it says.
    pub text: String,
    /// The share of its steps that are done, if it has steps.
    pub done: Option<f64>,
}

/// Everything the bar shows besides its signs.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Shown {
    /// The open task.
    pub task: Option<TaskLine>,
    /// What is heard, done or said.
    pub line: Option<Line>,
    /// Whether there is something to stop.
    pub can_stop: bool,
    /// Whether the microphone is off.
    pub is_muted: bool,
}

/// A part of the bar, by its top left corner and its size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    /// Distance from the bar's left edge.
    pub x: f64,
    /// Distance from its top edge.
    pub y: f64,
    /// Width.
    pub width: f64,
    /// Height.
    pub height: f64,
}

impl Area {
    const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self { x, y, width, height }
    }
}

/// Where the bar hangs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    /// The height of the menu bar.
    pub row: f64,
    /// How wide the camera housing is that the bar lies around, if it does.
    pub notch: Option<f64>,
}

/// Where everything in the bar lies.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// The whole bar's width.
    pub width: f64,
    /// Its height.
    pub height: f64,
    /// The wing, which is clicked to write.
    pub wing: Area,
    /// Turns the microphone off and on.
    pub mute: Area,
    /// One word about how things are, where there is no camera housing.
    pub word: Option<Area>,
    /// Opens the settings.
    pub settings: Area,
    /// Closes the app.
    pub quit: Area,
    /// The line about the task.
    pub task: Option<Area>,
    /// What is heard, done or said.
    pub text: Option<Area>,
    /// Stops the assistant.
    pub stop: Option<Area>,
    /// The field to write in.
    pub field: Option<Area>,
}

/// What lies under the row of signs.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Contents {
    /// How high the words are at the width that [`text_width`] gives; `None` without any.
    pub text_height: Option<f64>,
    /// Whether a task is open.
    pub has_task: bool,
    /// Whether there is something to stop.
    pub can_stop: bool,
    /// Whether the person writes.
    pub is_written_in: bool,
}

/// The bar's width at `place`.
pub fn width(place: Place) -> f64 {
    SIDE * 2.0 + place.notch.unwrap_or(MIDDLE)
}

/// How wide the words may be at `place`.
pub fn text_width(place: Place, can_stop: bool) -> f64 {
    width(place) - MARGIN * 2.0 - if can_stop { STOP + GAP } else { 0.0 }
}

/// Plans the bar at `place` with these `contents`.
pub fn plan(place: Place, contents: Contents) -> Plan {
    let width = width(place);
    let row = place.row.max(MIN_ROW);
    let sign = |x: f64| Area::new(x, 0.0, SIGN, row);
    let inside = width - MARGIN * 2.0;
    let mut y = row;
    let mut below = |height: f64, margin_above: f64| {
        let top = y + margin_above;
        y = top + height;
        top
    };
    let task = contents.has_task.then(|| Area::new(MARGIN, below(TASK, GAP), inside, TASK));
    // The button is higher than a single line, which then lies in the middle beside it.
    let words = contents.text_height;
    let (text, stop) = if words.is_some() || contents.can_stop {
        let text_height = words.unwrap_or_default();
        let height = if contents.can_stop { text_height.max(STOP) } else { text_height };
        let top = below(height, GAP);
        let text = words.map(|text_height| {
            Area::new(
                MARGIN,
                top + (height - text_height) / 2.0,
                text_width(place, contents.can_stop),
                text_height,
            )
        });
        (text, contents.can_stop.then(|| Area::new(width - MARGIN - STOP + 4.0, top, STOP, STOP)))
    } else {
        (None, None)
    };
    let field = contents.is_written_in.then(|| Area::new(MARGIN, below(FIELD, GAP), inside, FIELD));
    let has_more = task.is_some() || text.is_some() || stop.is_some() || field.is_some();
    Plan {
        width,
        height: if has_more { y + FOOT } else { row },
        wing: sign(END),
        mute: sign(END + SIGN),
        word: place.notch.is_none().then(|| Area::new(SIDE, 0.0, MIDDLE, row)),
        settings: sign(width - END - SIGN * 2.0),
        quit: sign(width - END - SIGN),
        task,
        text,
        stop,
        field,
    }
}

/// The corners of a bar of this size, its lower ones cut, from the top left clockwise.
pub fn outline(width: f64, height: f64) -> [(f64, f64); 6] {
    [
        (0.0, 0.0),
        (width, 0.0),
        (width, height - CUT),
        (width - CUT, height),
        (CUT, height),
        (0.0, height - CUT),
    ]
}

/// Where the bar comes to rest when it was moved so that its middle is `offset` points from the
/// middle of a display `display_width` points wide, with a camera housing `notch` points wide: whole
/// on the display, and either around the housing, in the middle, or beside it.
pub fn settle(offset: f64, display_width: f64, notch: Option<f64>) -> f64 {
    let beside = SIDE * 2.0 + MIDDLE;
    let most = ((display_width - beside) / 2.0).max(0.0);
    let offset = if offset.is_finite() { offset } else { 0.0 };
    let (nearest, middle) = match notch {
        Some(notch) => (f64::midpoint(beside, notch), f64::midpoint(beside, notch) / 2.0),
        None => (0.0, SNAP),
    };
    if offset.abs() < middle || most < nearest {
        return 0.0;
    }
    offset.abs().clamp(nearest, most).copysign(offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUSING: Place = Place { row: 33.0, notch: Some(179.0) };
    const PLAIN: Place = Place { row: 24.0, notch: None };

    fn full() -> Contents {
        Contents { text_height: Some(32.0), has_task: true, can_stop: true, is_written_in: true }
    }

    fn areas(plan: &Plan) -> Vec<Area> {
        let more = [plan.word, plan.task, plan.text, plan.stop, plan.field];
        let signs = [plan.wing, plan.mute, plan.settings, plan.quit];
        signs.into_iter().chain(more.into_iter().flatten()).collect()
    }

    fn overlap(one: &Area, other: &Area) -> bool {
        one.x < other.x + other.width
            && other.x < one.x + one.width
            && one.y < other.y + other.height
            && other.y < one.y + one.height
    }

    #[test]
    fn at_rest_the_bar_is_no_higher_than_the_menu_bar() {
        let plan = plan(HOUSING, Contents::default());
        assert_eq!((plan.width, plan.height), (335.0, 33.0));
        assert_eq!((plan.task, plan.text, plan.stop, plan.field), (None, None, None, None));
    }

    #[test]
    fn nothing_lies_behind_the_camera_housing() {
        let plan = plan(HOUSING, full());
        let housing = Area::new((plan.width - 179.0) / 2.0, 0.0, 179.0, 33.0);
        for area in areas(&plan) {
            assert!(!overlap(&area, &housing), "{area:?}");
        }
        assert_eq!(plan.word, None);
    }

    #[test]
    fn everything_is_inside_the_bar_and_beside_everything_else() {
        let some = |change: fn(&mut Contents)| {
            let mut contents = Contents::default();
            change(&mut contents);
            contents
        };
        let contents = [
            full(),
            some(|contents| contents.text_height = Some(16.0)),
            some(|contents| contents.can_stop = true),
            some(|contents| contents.has_task = true),
            some(|contents| contents.is_written_in = true),
        ];
        for (place, contents) in [HOUSING, PLAIN].into_iter().flat_map(|place| contents.map(|it| (place, it)))
        {
            let plan = plan(place, contents);
            let areas = areas(&plan);
            for (index, area) in areas.iter().enumerate() {
                assert!(area.x >= 0.0 && area.x + area.width <= plan.width, "{area:?} {contents:?}");
                assert!(area.y >= 0.0 && area.y + area.height <= plan.height, "{area:?} {contents:?}");
                for other in &areas[index + 1..] {
                    assert!(!overlap(area, other), "{area:?} {other:?}");
                }
            }
        }
    }

    #[test]
    fn a_display_without_a_camera_housing_has_a_word_in_its_place() {
        let plan = plan(PLAIN, Contents::default());
        assert_eq!(plan.word, Some(Area::new(78.0, 0.0, 150.0, 28.0)));
        assert_eq!(plan.height, 28.0, "never too low for its signs");
    }

    #[test]
    fn words_get_the_room_the_stop_button_leaves() {
        assert_eq!(text_width(HOUSING, false), 307.0);
        assert_eq!(text_width(HOUSING, true), 273.0);
        let one_line = Contents { text_height: Some(16.0), can_stop: true, ..Contents::default() };
        let plan = plan(HOUSING, one_line);
        let (Some(text), Some(stop)) = (plan.text, plan.stop) else { panic!("both are shown") };
        assert_eq!(text.y + text.height / 2.0, stop.y + stop.height / 2.0, "side by side");
    }

    #[test]
    fn the_outline_has_its_lower_corners_cut() {
        let corners = outline(335.0, 33.0);
        assert_eq!(corners[1], (335.0, 0.0));
        assert_eq!([corners[2], corners[3]], [(335.0, 24.0), (326.0, 33.0)]);
    }

    #[test]
    fn a_moved_bar_stays_on_the_display_and_is_drawn_to_the_middle() {
        let settled = |offset| settle(offset, 1470.0, None);
        assert_eq!(settled(12.0), 0.0);
        assert_eq!(settled(-200.0), -200.0);
        assert_eq!((settled(5000.0), settled(-5000.0)), (582.0, -582.0));
        assert_eq!(settled(f64::NAN), 0.0);
        assert_eq!(settle(100.0, 200.0, None), 0.0, "a display narrower than the bar");
    }

    #[test]
    fn a_moved_bar_is_never_half_behind_the_camera_housing() {
        let settled = |offset| settle(offset, 1470.0, Some(179.0));
        assert_eq!(settled(100.0), 0.0, "around it");
        assert_eq!((settled(150.0), settled(-150.0)), (242.5, -242.5), "beside it");
        assert_eq!(settled(400.0), 400.0);
        assert_eq!(settle(400.0, 700.0, Some(179.0)), 0.0, "no room beside it");
    }

    #[test]
    fn long_speech_is_shown_by_its_end_and_a_written_reply_whole() {
        let long = "слово ".repeat(60);
        let said = Line::Said(long.clone()).text();
        assert!(said.starts_with("…слово") && said.ends_with("слово"), "{said}");
        assert!(said.chars().count() <= MAX_SPOKEN);
        assert_eq!(Line::Written(long.clone()).text(), long.trim());
        assert_eq!(Line::Said(" Готово.\n".to_owned()).text(), "Готово.");
    }
}
