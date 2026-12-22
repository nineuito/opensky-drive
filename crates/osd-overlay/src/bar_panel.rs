//! The bar at the top of the main display, drawn with AppKit: the wing and the buttons around the
//! camera housing, and under them what is heard, done and said. It takes clicks, unlike the
//! overlay, and is kept out of the pictures for the model.

use crate::bar::{self, Area, Contents, Line, Place, Plan, Shown};
use crate::cursor::Mood;
use crate::cursor_layer::{CursorLayer, DEEP_RIM, LONG_FACET, SHORT_FACET, WHITE, color, without_actions};
use crate::window::write_png;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSAccessibility, NSBackingStoreType, NSButton, NSCellImagePosition, NSColor, NSControl,
    NSControlTextEditingDelegate, NSEvent, NSEventModifierFlags, NSEventType, NSFocusRingType, NSFont,
    NSFontWeightMedium, NSImage, NSImageSymbolConfiguration, NSLineBreakMode, NSPanel, NSResponder, NSScreen,
    NSStatusWindowLevel, NSTextAlignment, NSTextField, NSTextFieldDelegate, NSTextView, NSTrackingArea,
    NSTrackingAreaOptions, NSView, NSWindowCollectionBehavior, NSWindowDelegate, NSWindowSharingType,
    NSWindowStyleMask, NSWorkspace,
};
use objc2_core_foundation::{CFRetained, CGAffineTransform, CGFloat, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGMutablePath, CGPath};
use objc2_foundation::{NSNotification, NSObject, NSObjectProtocol, NSString, ns_string};
use objc2_quartz_core::{CABasicAnimation, CALayer, CAMediaTiming, CAShapeLayer};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

/// The colour of the bar, that of the logo's ground.
const INK: (u8, u8, u8) = (5, 8, 15);
/// For stopping, and for a microphone that is off.
const EMBER: (u8, u8, u8) = (255, 106, 26);
/// How large the wing is drawn, against the one that flies over the screen.
const WING_SCALE: f64 = 0.58;
/// How strongly a button shows until the pointer is over it.
const RESTING: CGFloat = 0.72;
/// The size of the signs, of words and of small words, in points.
const SIGN_SIZE: CGFloat = 13.0;
const TEXT_SIZE: CGFloat = 13.0;
const SMALL_TEXT_SIZE: CGFloat = 11.0;
/// How thick the line is that fills as a task gets done.
const PROGRESS: f64 = 2.0;
/// How long the bar takes to grow.
const GROWING_SECONDS: f64 = 0.16;
/// How far the pointer moves before a press on the bar means moving it.
const DRAG_START: f64 = 3.0;
const HINT: &str = "Write to me";

/// What the bar does. Called on the main thread.
pub struct BarActions {
    /// Turns the microphone off (true) or on again.
    pub on_mute: Box<dyn Fn(bool)>,
    /// Opens the settings.
    pub on_settings: Box<dyn Fn()>,
    /// Closes the app.
    pub on_quit: Box<dyn Fn()>,
    /// Stops what the assistant says and does.
    pub on_stop: Box<dyn Fn()>,
    /// The person began (true) to write, or gave it up.
    pub on_writing: Box<dyn Fn(bool)>,
    /// The person wrote this and sent it.
    pub on_written: Box<dyn Fn(String)>,
    /// The person pressed the mouse button on the bar.
    pub on_touched: Box<dyn Fn()>,
    /// The person moved the bar: how far its middle is from the middle of the display.
    pub on_moved: Box<dyn Fn(f64)>,
}

thread_local! {
    /// The bar, on the main thread, where AppKit requires windows to be used.
    static BAR: RefCell<Option<Rc<Bar>>> = const { RefCell::new(None) };
}

/// Puts the bar on the main display. False when there is none.
pub fn install(mtm: MainThreadMarker, offset: f64, actions: BarActions) -> bool {
    let bar = Bar::new(mtm, offset, actions).map(Rc::new);
    BAR.replace(bar);
    with_bar(Bar::lay_out);
    with_bar(|bar| bar.panel.orderFrontRegardless());
    BAR.with_borrow(Option::is_some)
}

/// Does `work` with the bar, if there is one. AppKit can call back into this file while it works.
pub fn with_bar(work: impl FnOnce(&Bar)) {
    let bar = BAR.with_borrow(Clone::clone);
    if let Some(bar) = bar {
        work(&bar);
    }
}

define_class!(
    // SAFETY: the superclass has no subclassing requirements that these overrides break, and this
    // class adds no `Drop` logic. It is used on the main thread only.
    #[unsafe(super(NSPanel))]
    #[thread_kind = MainThreadOnly]
    #[name = "OpenSkyDriveBarPanel"]
    struct BarPanel;

    impl BarPanel {
        /// A panel without a frame cannot be written in otherwise.
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            true
        }

        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            if event.r#type() == NSEventType::LeftMouseDown {
                with_bar(|bar| (bar.actions.on_touched)());
            }
            // SAFETY: the superclass's own method, with its own argument.
            unsafe { msg_send![super(self), sendEvent: event] }
        }

        /// The app is not in front while the person writes here, so no menu has these keys.
        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, event: &NSEvent) -> bool {
            let is_command = event.modifierFlags().contains(NSEventModifierFlags::Command);
            let key = event.charactersIgnoringModifiers().map(|key| key.to_string());
            let action = match key.as_deref() {
                Some("v") => sel!(paste:),
                Some("c") => sel!(copy:),
                Some("x") => sel!(cut:),
                Some("a") => sel!(selectAll:),
                // SAFETY: as above.
                _ => return unsafe { msg_send![super(self), performKeyEquivalent: event] },
            };
            let responder = self.firstResponder().filter(|_| is_command);
            responder.is_some_and(|responder: Retained<NSResponder>| {
                // SAFETY: these selectors take the sender, which may be nil.
                unsafe { responder.tryToPerform_with(action, None) }
            })
        }
    }
);

define_class!(
    // SAFETY: as for `BarPanel`.
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[name = "OpenSkyDriveBarButton"]
    struct BarButton;

    impl BarButton {
        /// The first click counts, although another app is in front.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.setAlphaValue(1.0);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.setAlphaValue(RESTING);
        }
    }
);

impl BarButton {
    /// A button that has `target` do `action`. `hint` says what it does.
    fn new(mtm: MainThreadMarker, target: &BarTarget, action: Sel, hint: &str) -> Retained<Self> {
        // SAFETY: an ordinary initialiser of a view, on a freshly allocated object.
        let button: Retained<Self> = unsafe { msg_send![Self::alloc(mtm), initWithFrame: CGRect::default()] };
        button.setBordered(false);
        button.setTitle(ns_string!(""));
        button.setAlphaValue(RESTING);
        button.set_hint(hint);
        // SAFETY: the target lives as long as the bar, which holds both.
        unsafe {
            button.setTarget(Some(target));
            button.setAction(Some(action));
        }
        let options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::ActiveAlways
            | NSTrackingAreaOptions::InVisibleRect;
        // SAFETY: the button is the owner of an area that it holds itself; without `userInfo`.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                CGRect::default(),
                options,
                Some(&button),
                None,
            )
        };
        button.addTrackingArea(&area);
        button
    }

    fn set_hint(&self, hint: &str) {
        let hint = NSString::from_str(hint);
        self.setToolTip(Some(&hint));
        self.setAccessibilityLabel(Some(&hint));
    }

    fn set_sign(&self, name: &str, tint: (u8, u8, u8)) {
        let image =
            NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None);
        // SAFETY: a constant exported by AppKit.
        let weight = unsafe { NSFontWeightMedium };
        let size = NSImageSymbolConfiguration::configurationWithPointSize_weight(SIGN_SIZE, weight);
        self.setImage(image.and_then(|image| image.imageWithSymbolConfiguration(&size)).as_deref());
        self.setImagePosition(NSCellImagePosition::ImageOnly);
        self.setContentTintColor(Some(&ns_color(tint, 1.0)));
    }
}

/// The press that may become a move of the bar.
#[derive(Debug, Clone, Copy)]
struct Drag {
    /// Where the pointer was, across the display.
    from: f64,
    /// Where the bar was then.
    offset: f64,
    has_moved: bool,
}

define_class!(
    // SAFETY: as for `BarPanel`.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OpenSkyDriveBarView"]
    #[ivars = Cell<Option<Drag>>]
    struct BarView;

    impl BarView {
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        /// The words are not in the way of moving the bar by them.
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: CGPoint) -> Option<Retained<NSView>> {
            // SAFETY: the superclass's own method, with its own argument.
            let hit: Option<Retained<NSView>> = unsafe { msg_send![super(self), hitTest: point] };
            hit.map(|view| match view.downcast::<NSTextField>() {
                Ok(field) if field.isEditable() => Retained::into_super(Retained::into_super(field)),
                Ok(_) => Retained::into_super(self.retain()),
                Err(view) => view,
            })
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            with_bar(|bar| {
                let from = NSEvent::mouseLocation().x;
                self.ivars().set(Some(Drag { from, offset: bar.offset.get(), has_moved: false }));
            });
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, _event: &NSEvent) {
            let Some(mut drag) = self.ivars().get() else { return };
            let way = NSEvent::mouseLocation().x - drag.from;
            drag.has_moved |= way.abs() > DRAG_START;
            self.ivars().set(Some(drag));
            if drag.has_moved {
                with_bar(|bar| bar.carry_to(drag.offset + way));
            }
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {
            if self.ivars().take().is_some_and(|drag| drag.has_moved) {
                with_bar(Bar::put_down);
            }
        }
    }
);

define_class!(
    // SAFETY: as for `BarPanel`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OpenSkyDriveBarTarget"]
    struct BarTarget;

    impl BarTarget {
        #[unsafe(method(write:))]
        fn write(&self, _sender: Option<&AnyObject>) {
            with_bar(|bar| if bar.is_written_in.get() { bar.give_up_writing() } else { bar.start_writing() });
        }

        #[unsafe(method(mute:))]
        fn mute(&self, _sender: Option<&AnyObject>) {
            with_bar(|bar| {
                let is_muted = !bar.shown.borrow().is_muted;
                let shown = Shown { is_muted, ..bar.shown.borrow().clone() };
                bar.show(shown);
                (bar.actions.on_mute)(is_muted);
            });
        }

        #[unsafe(method(settings:))]
        fn settings(&self, _sender: Option<&AnyObject>) {
            with_bar(|bar| (bar.actions.on_settings)());
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            with_bar(|bar| (bar.actions.on_quit)());
        }

        #[unsafe(method(stop:))]
        fn stop(&self, _sender: Option<&AnyObject>) {
            with_bar(|bar| (bar.actions.on_stop)());
        }

        /// Return was pressed in the field.
        #[unsafe(method(send:))]
        fn send(&self, _sender: Option<&AnyObject>) {
            with_bar(Bar::send_written);
        }
    }

    unsafe impl NSObjectProtocol for BarTarget {}

    unsafe impl NSWindowDelegate for BarTarget {
        /// The person went on in another app: what they wrote waits in the field.
        #[unsafe(method(windowDidResignKey:))]
        fn window_did_resign_key(&self, _notification: &NSNotification) {
            with_bar(Bar::give_up_writing);
        }
    }

    unsafe impl NSControlTextEditingDelegate for BarTarget {
        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn do_command(&self, _control: &NSControl, _view: &NSTextView, command: Sel) -> bool {
            let is_escape = command == sel!(cancelOperation:);
            if is_escape {
                with_bar(Bar::give_up_writing);
            }
            is_escape
        }
    }

    unsafe impl NSTextFieldDelegate for BarTarget {}
);

impl BarTarget {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: the designated initialiser of the superclass, on a freshly allocated object.
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

/// The bar and its parts. Lives on the main thread.
pub struct Bar {
    panel: Retained<BarPanel>,
    view: Retained<BarView>,
    /// Kept alive here: neither buttons nor windows hold on to it.
    _target: Retained<BarTarget>,
    plane: Retained<CAShapeLayer>,
    /// Holds the wing, smaller than the one that flies.
    wing_box: Retained<CALayer>,
    wing: RefCell<CursorLayer>,
    write: Retained<BarButton>,
    mute: Retained<BarButton>,
    settings: Retained<BarButton>,
    quit: Retained<BarButton>,
    stop: Retained<BarButton>,
    word: Retained<NSTextField>,
    task: Retained<NSTextField>,
    /// The whole length of the line that fills, and what is filled of it.
    progress: [Retained<CALayer>; 2],
    text: Retained<NSTextField>,
    /// Lies under the field as its ground.
    field_ground: Retained<CALayer>,
    field: Retained<NSTextField>,
    actions: BarActions,
    shown: RefCell<Shown>,
    mood: Cell<Mood>,
    offset: Cell<f64>,
    /// How high it was when last laid out.
    height: Cell<f64>,
    is_written_in: Cell<bool>,
}

impl Bar {
    /// `None` when there is no display.
    fn new(mtm: MainThreadMarker, offset: f64, actions: BarActions) -> Option<Self> {
        NSScreen::screens(mtm).firstObject()?;
        let panel = new_panel(mtm);
        let target = BarTarget::new(mtm);
        panel.setDelegate(Some(ProtocolObject::from_ref(&*target)));
        // SAFETY: the designated initialiser of a view, on a freshly allocated object.
        let view: Retained<BarView> = unsafe {
            msg_send![super(BarView::alloc(mtm).set_ivars(Cell::new(None))), initWithFrame: CGRect::default()]
        };
        view.setWantsLayer(true);
        panel.setContentView(Some(&view));
        let ground = view.layer()?;

        let plane = CAShapeLayer::new();
        plane.setFillColor(Some(&color(INK, 1.0)));
        plane.setStrokeColor(Some(&color(DEEP_RIM, 1.0)));
        plane.setLineWidth(1.0);
        ground.addSublayer(&plane);
        let progress = [(DEEP_RIM, 1.0), (LONG_FACET, 1.0)].map(|(fill, alpha)| {
            let line = CALayer::new();
            line.setBackgroundColor(Some(&color(fill, alpha)));
            ground.addSublayer(&line);
            line
        });
        let field_ground = CALayer::new();
        field_ground.setBackgroundColor(Some(&color(DEEP_RIM, 1.0)));
        ground.addSublayer(&field_ground);
        let wing_box = CALayer::new();
        let mut wing = CursorLayer::new();
        wing.centre_on(CGPoint::new(0.0, 0.0));
        wing_box.addSublayer(wing.layer());
        wing_box.setAffineTransform(CGAffineTransform {
            a: WING_SCALE,
            b: 0.0,
            c: 0.0,
            d: WING_SCALE,
            tx: 0.0,
            ty: 0.0,
        });
        ground.addSublayer(&wing_box);

        let button = |action: Sel, hint: &str| {
            let button = BarButton::new(mtm, &target, action, hint);
            view.addSubview(&button);
            button
        };
        let write = button(sel!(write:), "Write instead of speaking");
        let mute = button(sel!(mute:), "");
        let settings = button(sel!(settings:), "Settings");
        settings.set_sign("gearshape.fill", SHORT_FACET);
        let quit = button(sel!(quit:), "Quit OpenSkyDrive");
        quit.set_sign("xmark", SHORT_FACET);
        let stop = button(sel!(stop:), "Stop (Esc Esc)");
        stop.set_sign("stop.fill", EMBER);

        let label = |size: CGFloat, tint: (u8, u8, u8), alpha: CGFloat| {
            let label = NSTextField::wrappingLabelWithString(ns_string!(""), mtm);
            label.setSelectable(false);
            label.setFont(Some(&NSFont::systemFontOfSize(size)));
            label.setTextColor(Some(&ns_color(tint, alpha)));
            if let Some(cell) = label.cell() {
                cell.setTruncatesLastVisibleLine(true);
            }
            view.addSubview(&label);
            label
        };
        let word = label(SMALL_TEXT_SIZE, SHORT_FACET, 0.7);
        word.setAlignment(NSTextAlignment::Center);
        let task = label(SMALL_TEXT_SIZE, SHORT_FACET, 0.7);
        task.setMaximumNumberOfLines(1);
        task.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        let text = label(TEXT_SIZE, WHITE, 1.0);

        let field = NSTextField::textFieldWithString(ns_string!(""), mtm);
        field.setBordered(false);
        field.setDrawsBackground(false);
        field.setFocusRingType(NSFocusRingType::None);
        field.setFont(Some(&NSFont::systemFontOfSize(TEXT_SIZE)));
        field.setTextColor(Some(&ns_color(WHITE, 1.0)));
        field.setPlaceholderString(Some(&NSString::from_str(HINT)));
        field.setHidden(true);
        if let Some(cell) = field.cell() {
            cell.setSendsActionOnEndEditing(false);
            cell.setScrollable(true);
        }
        // SAFETY: the target lives as long as the bar, which holds both.
        unsafe {
            field.setTarget(Some(&target));
            field.setAction(Some(sel!(send:)));
            field.setDelegate(Some(ProtocolObject::from_ref(&*target)));
        }
        view.addSubview(&field);

        let bar = Self {
            panel,
            view,
            _target: target,
            plane,
            wing_box,
            wing: RefCell::new(wing),
            write,
            mute,
            settings,
            quit,
            stop,
            word,
            task,
            progress,
            text,
            field_ground,
            field,
            actions,
            shown: RefCell::default(),
            mood: Cell::new(Mood::Idle),
            offset: Cell::new(offset),
            height: Cell::new(0.0),
            is_written_in: Cell::new(false),
        };
        bar.show_microphone(false);
        Some(bar)
    }

    /// Shows this from now on.
    pub fn show(&self, shown: Shown) {
        let before = self.shown.replace(shown.clone());
        if before == shown {
            return;
        }
        if before.is_muted != shown.is_muted {
            self.show_microphone(shown.is_muted);
        }
        self.lay_out();
    }

    /// Shows with the wing what the assistant is doing.
    pub fn set_mood(&self, mood: Mood) {
        self.mood.set(mood);
        self.wing.borrow_mut().set_mood(mood);
        self.show_word();
    }

    /// Shows with the wing how loud the voice is, from 0 to 1.
    pub fn set_level(&self, level: f64) {
        self.wing.borrow_mut().set_level(level);
    }

    /// Lets clicks through to what is under the bar, or takes them again.
    pub fn let_through(&self, is_let_through: bool) {
        self.panel.setIgnoresMouseEvents(is_let_through);
    }

    /// Lets screen recordings and screen sharing see the bar, or hides it from them again.
    pub fn set_visible_in_recordings(&self, is_visible: bool) {
        let sharing = if is_visible { NSWindowSharingType::ReadOnly } else { NSWindowSharingType::None };
        self.panel.setSharingType(sharing);
    }

    /// Draws the bar as it is at this instant to a PNG file, on a dark background.
    ///
    /// # Errors
    /// Returns a description of the step that failed.
    pub fn snapshot_png(&self, path: &Path) -> Result<(), String> {
        self.view.displayIfNeeded();
        let layer = self.view.layer().ok_or("the bar is not drawn")?;
        // SAFETY: called on the main thread, where the layer tree is used; the copy is only
        // read, and dropped before this function returns.
        let shown = unsafe { layer.presentationLayer() };
        let bounds = layer.bounds();
        write_png(path, shown.as_deref().unwrap_or(&layer), bounds, self.panel.backingScaleFactor())
    }

    /// Opens the field to write in, and gives it the keyboard.
    pub fn start_writing(&self) {
        if self.is_written_in.replace(true) {
            return;
        }
        self.lay_out();
        self.panel.makeKeyAndOrderFront(None);
        self.panel.makeFirstResponder(Some(&self.field));
        (self.actions.on_writing)(true);
    }

    /// Closes the field. What is written in it stays there for the next time.
    fn give_up_writing(&self) {
        if self.stop_writing() {
            (self.actions.on_writing)(false);
        }
    }

    fn send_written(&self) {
        let text = self.field.stringValue().to_string();
        if text.trim().is_empty() || !self.stop_writing() {
            return;
        }
        self.field.setStringValue(ns_string!(""));
        (self.actions.on_written)(text.trim().to_owned());
    }

    /// Closes the field and gives the keyboard back. False when it was not open.
    fn stop_writing(&self) -> bool {
        if !self.is_written_in.replace(false) {
            return false;
        }
        self.panel.makeFirstResponder(None);
        self.lay_out();
        if self.panel.isKeyWindow() {
            // Only a window that leaves the screen gives the keyboard back to the app in front.
            self.panel.orderOut(None);
            self.panel.orderFrontRegardless();
        }
        true
    }

    /// Moves the bar along with the pointer.
    fn carry_to(&self, offset: f64) {
        self.offset.set(offset);
        let Some(display) = Display::main(self.panel.mtm()) else { return };
        let frame = self.panel.frame();
        let x = display.middle + offset - frame.size.width / 2.0;
        self.panel.setFrameOrigin(CGPoint::new(x, frame.origin.y));
    }

    /// The person let go of the bar.
    fn put_down(&self) {
        let Some(display) = Display::main(self.panel.mtm()) else { return };
        self.offset.set(bar::settle(self.offset.get(), display.frame.size.width, display.notch));
        self.lay_out();
        (self.actions.on_moved)(self.offset.get());
    }

    fn show_microphone(&self, is_muted: bool) {
        if is_muted {
            self.mute.set_sign("mic.slash.fill", EMBER);
            self.mute.set_hint("Turn the microphone on");
        } else {
            self.mute.set_sign("mic.fill", SHORT_FACET);
            self.mute.set_hint("Turn the microphone off");
        }
    }

    fn show_word(&self) {
        let word = match self.mood.get() {
            Mood::Idle | Mood::Listening if self.shown.borrow().is_muted => "Microphone off",
            Mood::Idle | Mood::Listening => "Listening",
            Mood::Thinking => "Thinking",
            Mood::Looking => "Looking",
            Mood::Acting => "Working",
            Mood::Speaking => "Speaking",
        };
        self.word.setStringValue(&NSString::from_str(word));
    }

    /// Puts everything in its place, on the main display as it is now.
    pub fn lay_out(&self) {
        let Some(display) = Display::main(self.panel.mtm()) else { return };
        let offset = bar::settle(self.offset.get(), display.frame.size.width, display.notch);
        let place = Place { row: display.row, notch: display.notch.filter(|_| offset == 0.0) };
        let shown = self.shown.borrow().clone();
        self.show_word();
        let words = shown.line.as_ref().map(|line| {
            let (tint, alpha) = match line {
                Line::Heard(_) => (SHORT_FACET, 1.0),
                Line::Doing(_) => (SHORT_FACET, 0.7),
                Line::Said(_) | Line::Written(_) => (WHITE, 0.96),
            };
            self.text.setTextColor(Some(&ns_color(tint, alpha)));
            self.text.setMaximumNumberOfLines(line.max_lines().cast_signed());
            self.text.setStringValue(&NSString::from_str(&line.text()));
            let room = CGSize::new(bar::text_width(place, shown.can_stop), CGFloat::MAX);
            self.text.sizeThatFits(room).height.ceil()
        });
        let plan = bar::plan(
            place,
            Contents {
                text_height: words,
                has_task: shown.task.is_some(),
                can_stop: shown.can_stop,
                is_written_in: self.is_written_in.get(),
            },
        );
        let x = display.middle + offset - plan.width / 2.0;
        let top = display.frame.origin.y + display.frame.size.height;
        let frame = CGRect::new(CGPoint::new(x, top - plan.height), CGSize::new(plan.width, plan.height));
        self.panel.setFrame_display(frame, true);
        self.view.setFrame(CGRect::new(CGPoint::new(0.0, 0.0), frame.size));
        self.place_parts(&plan, &shown);
        self.grow(plan.width, plan.height);
        crate::handle::note_bar_place((x, plan.width, plan.height));
    }

    fn place_parts(&self, plan: &Plan, shown: &Shown) {
        let height = plan.height;
        let put = |view: &NSView, area: Option<Area>| {
            view.setHidden(area.is_none());
            if let Some(area) = area {
                view.setFrame(rect(area, height));
            }
        };
        put(&self.write, Some(plan.wing));
        put(&self.mute, Some(plan.mute));
        put(&self.settings, Some(plan.settings));
        put(&self.quit, Some(plan.quit));
        put(&self.stop, plan.stop);
        let one_line = |label: &NSTextField, area: Area| {
            let high = label.sizeThatFits(CGSize::new(area.width, CGFloat::MAX)).height;
            Area { y: area.y + (area.height - high) / 2.0, height: high, ..area }
        };
        put(&self.word, plan.word.map(|area| one_line(&self.word, area)));
        if let Some(task) = &shown.task {
            self.task.setStringValue(&NSString::from_str(&task.text));
        }
        let progress = shown.task.as_ref().and_then(|task| task.done);
        let above = |area: Area| Area { height: area.height - PROGRESS * 2.0, ..area };
        put(&self.task, plan.task.map(|area| one_line(&self.task, above(area))));
        put(&self.text, plan.text);
        put(
            &self.field,
            plan.field.map(|area| {
                let inside = Area { x: area.x + 8.0, width: area.width - 16.0, ..area };
                one_line(&self.field, inside)
            }),
        );
        without_actions(|| {
            let wing = rect(plan.wing, height);
            self.wing_box.setPosition(CGPoint::new(
                wing.origin.x + wing.size.width / 2.0,
                wing.origin.y + wing.size.height / 2.0,
            ));
            self.field_ground.setHidden(plan.field.is_none());
            if let Some(area) = plan.field {
                self.field_ground.setFrame(rect(area, height));
            }
            for (line, share) in self.progress.iter().zip([Some(1.0), progress]) {
                let area = plan.task.filter(|_| progress.is_some()).zip(share);
                line.setHidden(area.is_none());
                if let Some((area, share)) = area {
                    let y = area.y + area.height - PROGRESS;
                    let width = area.width * share.clamp(0.0, 1.0);
                    line.setFrame(rect(Area { y, width, height: PROGRESS, ..area }, height));
                }
            }
        });
    }

    /// Draws the ground at its new size. It grows into it, unless the person wants no motion.
    fn grow(&self, width: f64, height: f64) {
        let before = self.height.replace(height);
        let path = ground(width, height, height);
        without_actions(|| self.plane.setPath(Some(&path)));
        let is_motion_reduced = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
        if before >= height || before == 0.0 || is_motion_reduced {
            return;
        }
        let from = ground(width, before, height);
        let animation = CABasicAnimation::animationWithKeyPath(Some(ns_string!("path")));
        let from: &AnyObject = from.as_ref();
        // SAFETY: `path` takes a path, which is what both ends of the animation are.
        unsafe { animation.setFromValue(Some(from)) };
        animation.setDuration(GROWING_SECONDS);
        self.plane.addAnimation_forKey(&animation, Some(ns_string!("path")));
    }
}

/// The main display, as far as the bar is concerned.
struct Display {
    frame: CGRect,
    /// The height of the menu bar.
    row: f64,
    notch: Option<f64>,
    /// The middle of the camera housing, or of the display.
    middle: f64,
}

impl Display {
    fn main(mtm: MainThreadMarker) -> Option<Self> {
        let screen = NSScreen::screens(mtm).firstObject()?;
        let (frame, usable) = (screen.frame(), screen.visibleFrame());
        let (left, right) = (screen.auxiliaryTopLeftArea(), screen.auxiliaryTopRightArea());
        let (from, to) = (left.origin.x + left.size.width, right.origin.x);
        let is_notched = left.size.width > 0.0 && right.size.width > 0.0 && to > from;
        let menu_bar = frame.origin.y + frame.size.height - usable.origin.y - usable.size.height;
        Some(Self {
            frame,
            row: menu_bar.max(screen.safeAreaInsets().top),
            notch: is_notched.then_some(to - from),
            middle: if is_notched {
                f64::midpoint(from, to)
            } else {
                frame.origin.x + frame.size.width / 2.0
            },
        })
    }
}

fn new_panel(mtm: MainThreadMarker) -> Retained<BarPanel> {
    // SAFETY: the designated initialiser of a window, on a freshly allocated object.
    let panel: Retained<BarPanel> = unsafe {
        msg_send![
            BarPanel::alloc(mtm),
            initWithContentRect: CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(1.0, 1.0)),
            styleMask: NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            backing: NSBackingStoreType::Buffered,
            defer: false,
        ]
    };
    // SAFETY: the panel is owned by `Retained`, so AppKit must not also release it on close.
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setFloatingPanel(true);
    panel.setBecomesKeyOnlyIfNeeded(true);
    panel.setHidesOnDeactivate(false);
    // Over the menu bar, and under the menus that open from it.
    panel.setLevel(NSStatusWindowLevel + 1);
    // Not in screen pictures: the model should see the real screen.
    panel.setSharingType(NSWindowSharingType::None);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setHasShadow(false);
    panel
}

/// `area` of a bar this high as AppKit has it, measured from the bottom.
fn rect(area: Area, height: f64) -> CGRect {
    CGRect::new(CGPoint::new(area.x, height - area.y - area.height), CGSize::new(area.width, area.height))
}

/// The outline of a bar of this size, hanging from the top of a window this high.
fn ground(width: f64, height: f64, window_height: f64) -> CFRetained<CGPath> {
    let path = CGMutablePath::new();
    for (index, (x, y)) in bar::outline(width, height).into_iter().enumerate() {
        let y = window_height - y;
        // SAFETY: `path` is valid, a null transform is allowed, and the corners are finite.
        unsafe {
            if index == 0 {
                CGMutablePath::move_to_point(Some(&path), std::ptr::null(), x, y);
            } else {
                CGMutablePath::add_line_to_point(Some(&path), std::ptr::null(), x, y);
            }
        }
    }
    CGMutablePath::close_subpath(Some(&path));
    // SAFETY: a mutable path is a path.
    unsafe { CFRetained::cast_unchecked(path) }
}

fn ns_color((red, green, blue): (u8, u8, u8), alpha: CGFloat) -> Retained<NSColor> {
    let channel = |value: u8| CGFloat::from(value) / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(channel(red), channel(green), channel(blue), alpha)
}
