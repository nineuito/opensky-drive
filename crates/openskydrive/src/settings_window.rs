//! The settings window: everything the person can choose, in one place, and what the session has
//! cost so far. It does what the menu does and shows the same.

use crate::brains::Kind;
use crate::setup::install_edit_menu;
use crate::status_item::{Actions, BrainsShown, PlanShown, plan_title};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSBackingStoreType, NSBorderType, NSButton, NSColor,
    NSControl, NSControlStateValueOff, NSControlStateValueOn, NSFont, NSFontWeightSemibold,
    NSGridCellPlacement, NSGridRowAlignment, NSGridView, NSPopUpButton, NSRunningApplication, NSStackView,
    NSTextDelegate, NSTextField, NSTextView, NSTextViewDelegate, NSView, NSWindow, NSWindowDelegate,
    NSWindowStyleMask, NSWorkspace,
};
use objc2_foundation::{
    NSArray, NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRange, NSRect, NSSize, NSString, NSTimer,
    ns_string,
};
use osd_engine::local::{Language, VOICES};
use osd_engine::tutor_mode::TutorMode;
use std::cell::{Cell, OnceCell, RefCell};
use std::ptr::NonNull;
use std::rc::Rc;

/// Empty space around everything in the window.
const MARGIN: f64 = 22.0;
/// How wide the field with the names is, and how high.
const NAMES_SIZE: NSSize = NSSize::new(420.0, 76.0);
/// Empty space around the names in it.
const NAMES_INSET: NSSize = NSSize::new(2.0, 5.0);
/// How often what is shown is brought up to date while the window is open.
const REFRESH_SECONDS: f64 = 1.0;
const NAMES_NOTE: &str =
    "Projects, people, products: one per line. They are then recognised when you say them.";
const COST_NOTE: &str = "An estimate by the service's list prices, not the bill.";

/// Something in the window that the person can use. Its number is the control's tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(isize)]
enum Part {
    Voice = 1,
    Sample,
    Language,
    Replies,
    Model,
    Account,
    AsksFirst,
    Cursor,
    Lessons,
    Memory,
    ShowMemory,
    Forget,
    Phone,
    PhoneLink,
    Quit,
}

impl Part {
    const ALL: [Self; 15] = [
        Self::Voice,
        Self::Sample,
        Self::Language,
        Self::Replies,
        Self::Model,
        Self::Account,
        Self::AsksFirst,
        Self::Cursor,
        Self::Lessons,
        Self::Memory,
        Self::ShowMemory,
        Self::Forget,
        Self::Phone,
        Self::PhoneLink,
        Self::Quit,
    ];

    fn with_tag(tag: isize) -> Option<Self> {
        Self::ALL.into_iter().find(|part| *part as isize == tag)
    }
}

/// The languages to choose from, in the order of the menu.
const LANGUAGES: [Option<Language>; 4] =
    [None, Some(Language::Ukrainian), Some(Language::Russian), Some(Language::English)];

/// What a language is called in the menu.
fn language_title(language: Option<Language>) -> &'static str {
    language.map_or("The language I speak", Language::name)
}

/// What a voice is called in the menu: `F2` is the second woman's.
fn voice_title(voice: &str) -> String {
    let (kind, number) = voice.split_at(1);
    format!("{} {number}", if kind == "F" { "Woman" } else { "Man" })
}

/// The controls whose state changes while the window is open.
struct Controls {
    window: Retained<NSWindow>,
    voice: Retained<NSPopUpButton>,
    sample: Retained<NSButton>,
    language: Retained<NSPopUpButton>,
    replies: Retained<NSPopUpButton>,
    model: Retained<NSPopUpButton>,
    account: Retained<NSButton>,
    cost: Retained<NSTextField>,
    asks_first: Retained<NSButton>,
    cursor: Retained<NSButton>,
    lessons: Retained<NSPopUpButton>,
    names: Retained<NSTextView>,
    memory: Retained<NSButton>,
    phone: Retained<NSButton>,
    phone_link: Retained<NSButton>,
}

struct State {
    actions: Rc<Actions>,
    controls: OnceCell<Controls>,
    /// The names of the models in the menu, in its order.
    models: RefCell<Vec<String>>,
    /// The app that was in front when the window was opened.
    before: RefCell<Option<Retained<NSRunningApplication>>>,
    timer: RefCell<Option<Retained<NSTimer>>>,
    has_new_names: Cell<bool>,
}

thread_local! {
    /// The window, on the main thread, where AppKit requires windows to be used.
    static WINDOW: OnceCell<Retained<Target>> = const { OnceCell::new() };
}

/// Makes the settings available to [`show`]. They do what `actions` say.
pub fn install(mtm: MainThreadMarker, actions: Rc<Actions>) {
    WINDOW.with(|window| {
        // Set once, here.
        let _ = window.set(Target::new(mtm, actions));
    });
}

/// Opens the window in front of everything. On the main thread.
pub fn show() {
    WINDOW.with(|window| {
        if let Some(target) = window.get() {
            target.show();
        }
    });
}

/// As [`show`], from any thread.
pub fn show_soon() {
    crate::brain_dialog::show_soon(|_| show());
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements, and this class adds no `Drop` logic
    // beyond dropping its Rust fields. It is created and used on the main thread only.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OpenSkyDriveSettingsTarget"]
    #[ivars = State]
    struct Target;

    impl Target {
        #[unsafe(method(use:))]
        fn use_part(&self, sender: Option<&AnyObject>) {
            let control = sender.and_then(|sender| sender.downcast_ref::<NSControl>());
            if let Some(part) = control.and_then(|control| Part::with_tag(control.tag())) {
                self.on_used(part);
                self.refresh();
            }
        }
    }

    unsafe impl NSObjectProtocol for Target {}

    unsafe impl NSWindowDelegate for Target {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _notification: &NSNotification) {
            self.on_closed();
        }
    }

    unsafe impl NSTextDelegate for Target {
        #[unsafe(method(textDidChange:))]
        fn text_did_change(&self, _notification: &NSNotification) {
            self.ivars().has_new_names.set(true);
        }

        #[unsafe(method(textDidEndEditing:))]
        fn text_did_end_editing(&self, _notification: &NSNotification) {
            self.keep_names();
        }
    }

    unsafe impl NSTextViewDelegate for Target {}
);

impl Target {
    fn new(mtm: MainThreadMarker, actions: Rc<Actions>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(State {
            actions,
            controls: OnceCell::new(),
            models: RefCell::default(),
            before: RefCell::default(),
            timer: RefCell::default(),
            has_new_names: Cell::new(false),
        });
        // SAFETY: the designated initialiser of the superclass, called once on a freshly
        // allocated object whose fields are set.
        unsafe { msg_send![super(this), init] }
    }

    fn controls(&self) -> &Controls {
        self.ivars().controls.get_or_init(|| self.build())
    }

    fn show(&self) {
        let mtm = self.mtm();
        let state = self.ivars();
        let window = &self.controls().window;
        if !window.isVisible() {
            state.before.replace(NSWorkspace::sharedWorkspace().frontmostApplication());
            self.controls().names.setString(&NSString::from_str(&(state.actions.names)()));
            state.has_new_names.set(false);
            window.center();
            state.timer.replace(Some(self.keep_fresh()));
            install_edit_menu(mtm, &NSApplication::sharedApplication(mtm));
        }
        self.refresh();
        #[expect(
            deprecated,
            reason = "`activate` alone does not bring an app without a Dock icon to the front"
        )]
        NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
        window.makeKeyAndOrderFront(None);
    }

    fn keep_fresh(&self) -> Retained<NSTimer> {
        let block = RcBlock::new(|_: NonNull<NSTimer>| {
            WINDOW.with(|window| {
                if let Some(target) = window.get() {
                    target.refresh();
                }
            });
        });
        // SAFETY: called on the main thread, whose run loop then calls the block there.
        unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(REFRESH_SECONDS, true, &block) }
    }

    fn on_closed(&self) {
        self.keep_names();
        if let Some(timer) = self.ivars().timer.take() {
            timer.invalidate();
        }
        let app = NSApplication::sharedApplication(self.mtm());
        // Without a window, Command-Q would be meant for another app.
        app.setMainMenu(None);
        if let Some(before) = self.ivars().before.take() {
            app.yieldActivationToApplication(&before);
            before.activateWithOptions(NSApplicationActivationOptions::empty());
        }
    }

    fn keep_names(&self) {
        if self.ivars().has_new_names.replace(false) {
            (self.ivars().actions.on_names)(self.controls().names.string().to_string());
        }
    }

    fn on_used(&self, part: Part) {
        let actions = &self.ivars().actions;
        let controls = self.controls();
        let is_on = |button: &NSButton| button.state() == NSControlStateValueOn;
        let chosen = |popup: &NSPopUpButton| usize::try_from(popup.indexOfSelectedItem()).unwrap_or_default();
        match part {
            Part::Voice => {
                if let (Some(voice), Some(name)) = (&actions.voice, VOICES.get(chosen(&controls.voice))) {
                    (voice.on_voice)(name);
                    (voice.on_sample)();
                }
            }
            Part::Sample => {
                if let Some(voice) = &actions.voice {
                    (voice.on_sample)();
                }
            }
            Part::Language => {
                if let (Some(voice), Some(language)) =
                    (&actions.voice, LANGUAGES.get(chosen(&controls.language)))
                {
                    (voice.on_language)(*language);
                }
            }
            Part::Replies => (actions.on_reply_spoken)(chosen(&controls.replies) == 0),
            Part::Model => {
                let name = self.ivars().models.borrow().get(chosen(&controls.model)).cloned();
                if let (Some(brains), Some(name)) = (&actions.brains, name) {
                    (brains.on_choose)(&name);
                }
            }
            Part::Account => {
                if let Some(brains) = &actions.brains {
                    match (brains.shown)().plan {
                        PlanShown::SignedOut => (brains.on_sign_in)(),
                        PlanShown::SigningIn => (brains.on_cancel_sign_in)(),
                        PlanShown::SignedIn { .. } => (brains.on_sign_out)(),
                    }
                }
            }
            Part::AsksFirst => (actions.on_asks_first)(is_on(&controls.asks_first)),
            Part::Cursor => {
                let is_shown = is_on(&controls.cursor);
                actions.is_cursor_shown.set(is_shown);
                (actions.on_cursor_shown)(is_shown);
            }
            Part::Lessons => {
                if let Some(mode) = TutorMode::ALL.get(chosen(&controls.lessons)) {
                    (actions.on_tutor_mode)(*mode);
                }
            }
            Part::Memory | Part::ShowMemory | Part::Forget => {
                if let Some(memory) = &actions.memory {
                    match part {
                        Part::Memory => (memory.on_switch)(is_on(&controls.memory)),
                        Part::ShowMemory => (memory.on_show)(),
                        _ => (memory.on_forget)(),
                    }
                }
            }
            Part::Phone => (actions.phone.on_switch)(is_on(&controls.phone)),
            Part::PhoneLink => (actions.phone.on_show_link)(),
            Part::Quit => {
                self.keep_names();
                (actions.on_quit)();
            }
        }
    }

    /// Shows everything as it is now: the model and the menu can change it too.
    fn refresh(&self) {
        let Some(controls) = self.ivars().controls.get() else { return };
        let actions = &self.ivars().actions;
        let select = |popup: &NSPopUpButton, index: Option<usize>| {
            if let Some(index) = index {
                popup.selectItemAtIndex(index.cast_signed());
            }
        };
        let tick = |button: &NSButton, is_on: bool| {
            button.setState(if is_on { NSControlStateValueOn } else { NSControlStateValueOff });
        };
        if let Some(voice) = &actions.voice {
            let manner = (voice.manner)();
            select(&controls.voice, VOICES.iter().position(|voice| *voice == manner.voice));
            select(&controls.language, LANGUAGES.iter().position(|language| *language == manner.chosen));
        }
        let is_reply_spoken = (actions.is_reply_spoken)();
        select(&controls.replies, Some(usize::from(!is_reply_spoken)));
        controls.sample.setEnabled(is_reply_spoken);
        select(&controls.lessons, TutorMode::ALL.iter().position(|mode| *mode == (actions.tutor_mode)()));
        controls.cost.setStringValue(&NSString::from_str(&(actions.cost)()));
        tick(&controls.asks_first, (actions.asks_first)());
        tick(&controls.cursor, actions.is_cursor_shown.get());
        if let Some(memory) = &actions.memory {
            tick(&controls.memory, (memory.is_on)());
        }
        let is_phone_let_in = (actions.phone.is_on)();
        tick(&controls.phone, is_phone_let_in);
        controls.phone_link.setEnabled(is_phone_let_in);
        if let Some(brains) = &actions.brains {
            self.show_brains(controls, &(brains.shown)());
        }
    }

    fn show_brains(&self, controls: &Controls, shown: &BrainsShown) {
        let of_plan: &[_] = match &shown.plan {
            PlanShown::SignedIn { models, .. } => models,
            PlanShown::SignedOut | PlanShown::SigningIn => &[],
        };
        let models: Vec<_> = shown.claude.iter().chain(&shown.openai).chain(of_plan).collect();
        let names: Vec<String> = models.iter().map(|model| model.name.clone()).collect();
        // Written anew only when it changed: the person may have the menu open.
        if *self.ivars().models.borrow() != names {
            controls.model.removeAllItems();
            for model in &models {
                controls.model.addItemWithTitle(&NSString::from_str(&model.title));
            }
            self.ivars().models.replace(names);
        }
        if let Some(index) = models.iter().position(|model| model.name == shown.answering) {
            controls.model.selectItemAtIndex(index.cast_signed());
        }
        let is_plan_in_use = Kind::of(&shown.answering) == Kind::ChatGpt;
        let (title, hint) = match &shown.plan {
            PlanShown::SignedOut => ("Use My ChatGPT Plan…", None),
            PlanShown::SigningIn => ("Cancel Sign-In", None),
            PlanShown::SignedIn { person, .. } => {
                ("Sign Out of ChatGPT", Some(plan_title(person.as_deref(), is_plan_in_use)))
            }
        };
        controls.account.setTitle(&NSString::from_str(title));
        controls.account.setToolTip(hint.map(|hint| NSString::from_str(&hint)).as_deref());
        let is_signed_in = matches!(shown.plan, PlanShown::SignedIn { .. });
        controls.account.setEnabled(!(is_signed_in && is_plan_in_use));
    }

    fn popup(&self, part: Part, titles: impl IntoIterator<Item = String>) -> Retained<NSPopUpButton> {
        let popup = NSPopUpButton::new(self.mtm());
        for title in titles {
            popup.addItemWithTitle(&NSString::from_str(&title));
        }
        self.connect(&popup, part);
        popup
    }

    fn button(&self, part: Part, title: &str) -> Retained<NSButton> {
        // SAFETY: without an action; `connect` sets it.
        let button = unsafe {
            NSButton::buttonWithTitle_target_action(&NSString::from_str(title), None, None, self.mtm())
        };
        self.connect(&button, part);
        button
    }

    fn checkbox(&self, part: Part, title: &str) -> Retained<NSButton> {
        // SAFETY: as in `button`.
        let checkbox = unsafe {
            NSButton::checkboxWithTitle_target_action(&NSString::from_str(title), None, None, self.mtm())
        };
        self.connect(&checkbox, part);
        checkbox
    }

    fn connect(&self, control: &NSControl, part: Part) {
        control.setTag(part as isize);
        // SAFETY: the target is kept for as long as the app runs, and has this selector.
        unsafe {
            control.setTarget(Some(self));
            control.setAction(Some(sel!(use:)));
        }
    }

    fn build(&self) -> Controls {
        let mtm = self.mtm();
        let actions = &self.ivars().actions;
        let grid = Grid::new(mtm);

        let voice = self.popup(Part::Voice, VOICES.iter().map(|voice| voice_title(voice)));
        let sample = self.button(Part::Sample, "Listen");
        let language =
            self.popup(Part::Language, LANGUAGES.map(|language| language_title(language).to_owned()));
        let replies =
            self.popup(Part::Replies, ["Spoken aloud", "Written in the bar"].map(ToOwned::to_owned));
        replies.setEnabled(actions.can_speak);
        grid.heading("Voice");
        if actions.voice.is_some() {
            grid.row("Voice", &[&voice, &sample]);
            grid.row("Answer in", &[&language]);
        }
        grid.row("Replies", &[&replies]);

        let model = self.popup(Part::Model, []);
        let account = self.button(Part::Account, "");
        let cost = NSTextField::labelWithString(ns_string!(""), mtm);
        grid.heading("Who answers");
        if actions.brains.is_some() {
            grid.row("Model", &[&model, &account]);
        }
        grid.row("Spent since start", &[&cost, &note(COST_NOTE, mtm)]);

        let asks_first = self.checkbox(Part::AsksFirst, "Ask before clicks that pay, buy, send or delete");
        let cursor = self.checkbox(Part::Cursor, "Show the assistant's own cursor");
        let lessons = self.popup(Part::Lessons, TutorMode::ALL.map(|mode| mode.title().to_owned()));
        lessons.setEnabled(actions.can_tutor);
        grid.heading("On the screen");
        grid.row("", &[&asks_first]);
        grid.row("", &[&cursor]);
        grid.row("Lessons on the board", &[&lessons]);

        grid.heading("Names it should know");
        let scroll = NSTextView::scrollableTextView(mtm);
        scroll.setFrame(NSRect::new(NSPoint::ZERO, NAMES_SIZE));
        scroll.setBorderType(NSBorderType::BezelBorder);
        let names = scroll
            .documentView()
            .and_then(|view| view.downcast::<NSTextView>().ok())
            .unwrap_or_else(|| NSTextView::new(mtm));
        names.setFont(Some(&NSFont::systemFontOfSize(NSFont::systemFontSize())));
        names.setRichText(false);
        names.setTextContainerInset(NAMES_INSET);
        names.setDelegate(Some(ProtocolObject::from_ref(self)));
        scroll.widthAnchor().constraintEqualToConstant(NAMES_SIZE.width).setActive(true);
        scroll.heightAnchor().constraintEqualToConstant(NAMES_SIZE.height).setActive(true);
        grid.whole(&scroll);
        grid.whole(&note(NAMES_NOTE, mtm));

        let memory = self.checkbox(Part::Memory, "Remember what I do");
        let show_memory = self.button(Part::ShowMemory, "Show…");
        let forget = self.button(Part::Forget, "Forget Everything…");
        let phone = self.checkbox(Part::Phone, "Let my phone in");
        let phone_link = self.button(Part::PhoneLink, "Show Link…");
        grid.heading("Memory and phone");
        if actions.memory.is_some() {
            grid.row("", &[&memory, &show_memory, &forget]);
        }
        grid.row("", &[&phone, &phone_link]);

        let quit = self.button(Part::Quit, "Quit OpenSkyDrive");
        let version = note(&format!("Version {}", env!("CARGO_PKG_VERSION")), mtm);
        grid.space();
        grid.row("", &[&quit, &version]);

        let window = new_window(mtm, &grid.view);
        window.setDelegate(Some(ProtocolObject::from_ref(self)));
        Controls {
            window,
            voice,
            sample,
            language,
            replies,
            model,
            account,
            cost,
            asks_first,
            cursor,
            lessons,
            names,
            memory,
            phone,
            phone_link,
        }
    }
}

/// The rows of the window: a name on the left, and what it names on the right.
struct Grid {
    view: Retained<NSGridView>,
}

impl Grid {
    fn new(mtm: MainThreadMarker) -> Self {
        let view = NSGridView::gridViewWithNumberOfColumns_rows(2, 0, mtm);
        view.setRowSpacing(9.0);
        view.setColumnSpacing(10.0);
        view.setRowAlignment(NSGridRowAlignment::FirstBaseline);
        view.columnAtIndex(0).setXPlacement(NSGridCellPlacement::Trailing);
        Self { view }
    }

    fn heading(&self, title: &str) {
        let label = NSTextField::labelWithString(&NSString::from_str(title), self.view.mtm());
        // SAFETY: a constant exported by AppKit.
        let weight = unsafe { NSFontWeightSemibold };
        label.setFont(Some(&NSFont::systemFontOfSize_weight(NSFont::systemFontSize(), weight)));
        let is_first = self.view.numberOfRows() == 0;
        self.across(&label, if is_first { 0.0 } else { 12.0 });
    }

    fn row(&self, title: &str, controls: &[&NSView]) {
        let mtm = self.view.mtm();
        let title = NSTextField::labelWithString(&NSString::from_str(title), mtm);
        let controls = NSStackView::stackViewWithViews(&NSArray::from_slice(controls), mtm);
        self.view.addRowWithViews(&NSArray::from_slice(&[&**title as &NSView, &*controls]));
    }

    /// Something that takes up both columns.
    fn whole(&self, view: &NSView) {
        self.across(view, 0.0);
    }

    fn space(&self) {
        let nothing = NSView::new(self.view.mtm());
        self.across(&nothing, 6.0);
    }

    fn across(&self, view: &NSView, space_above: f64) {
        let nothing = NSView::new(self.view.mtm());
        let row = self.view.addRowWithViews(&NSArray::from_slice(&[view, &nothing]));
        row.setTopPadding(space_above);
        row.mergeCellsInRange(NSRange::new(0, 2));
        row.cellAtIndex(0).setXPlacement(NSGridCellPlacement::Leading);
    }
}

fn note(text: &str, mtm: MainThreadMarker) -> Retained<NSTextField> {
    let note = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    note.setFont(Some(&NSFont::systemFontOfSize(NSFont::smallSystemFontSize())));
    note.setTextColor(Some(&NSColor::secondaryLabelColor()));
    note
}

fn new_window(mtm: MainThreadMarker, content: &NSView) -> Retained<NSWindow> {
    // SAFETY: the designated initialiser with ordinary arguments, on the main thread.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            NSRect::new(NSPoint::ZERO, NSSize::new(480.0, 600.0)),
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: the window is owned by `Retained`, so AppKit must not also release it on close.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(ns_string!("OpenSkyDrive"));
    let ground = NSView::new(mtm);
    content.setTranslatesAutoresizingMaskIntoConstraints(false);
    ground.addSubview(content);
    let constraints = [
        content.topAnchor().constraintEqualToAnchor_constant(&ground.topAnchor(), MARGIN),
        content.leadingAnchor().constraintEqualToAnchor_constant(&ground.leadingAnchor(), MARGIN),
        ground.trailingAnchor().constraintEqualToAnchor_constant(&content.trailingAnchor(), MARGIN),
        ground.bottomAnchor().constraintEqualToAnchor_constant(&content.bottomAnchor(), MARGIN),
    ];
    for constraint in constraints {
        constraint.setActive(true);
    }
    window.setContentView(Some(&ground));
    window.setContentSize(ground.fittingSize());
    window
}

#[cfg(test)]
mod tests {
    use super::{LANGUAGES, Part, VOICES, language_title, voice_title};

    #[test]
    fn each_control_is_known_by_its_tag() {
        for part in Part::ALL {
            assert_eq!(Part::with_tag(part as isize), Some(part));
        }
        assert_eq!(Part::with_tag(0), None);
    }

    #[test]
    fn voices_and_languages_have_names_of_their_own() {
        let voices: Vec<String> = VOICES.iter().map(|voice| voice_title(voice)).collect();
        assert_eq!((voices[0].as_str(), voices[9].as_str()), ("Woman 1", "Man 5"));
        let languages = LANGUAGES.map(language_title);
        assert_eq!(languages, ["The language I speak", "Ukrainian", "Russian", "English"]);
    }
}
