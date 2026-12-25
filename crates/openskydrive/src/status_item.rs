//! The menu-bar item: shows that a session is running and offers Stop, Quit, the settings and
//! switches for the assistant's cursor, for spoken replies and for asking before risky clicks, the
//! tutor mode, the model that answers, the memory and the way in from the phone. When a newer
//! version is known, a line in the menu says so.

use crate::brain_dialog::MANAGE_USAGE;
use crate::brains::Kind;
use crate::setup::open_address;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSControlStateValue, NSControlStateValueOff, NSControlStateValueOn, NSMenu, NSMenuDelegate, NSMenuItem,
    NSStatusBar, NSStatusBarButton, NSStatusItem, NSVariableStatusItemLength, NSWorkspace,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString, NSURL, ns_string};
use osd_engine::local::Language;
use osd_engine::manner::Manner;
use osd_engine::tutor_mode::TutorMode;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

/// Marks the menu line that tells of a newer version, so it can be found again.
const UPDATE_ITEM_TAG: isize = 1;
/// Marks the menu lines for the task.
const TASK_TOGGLE_TAG: isize = 2;
const TASK_STOP_TAG: isize = 3;
/// Marks the first line of the menu, which tells of the task while one is open.
const HEADER_TAG: isize = 4;
/// Mark the switches, whose ticks are brought up to date when the menu opens.
const REPLY_TAG: isize = 5;
const CURSOR_TAG: isize = 13;
const ASKS_FIRST_TAG: isize = 14;
const REMEMBER_TAG: isize = 1;
/// Marks the "Memory" line, whose submenu holds the switch.
const MEMORY_TAG: isize = 15;
/// The first line of the menu while no task is open.
const HEADER: &str = "OpenSkyDrive is listening";
/// Marks the menu line that shows the cost so far.
const COST_ITEM_TAG: isize = 6;
/// Marks the "Tutor" line, whose submenu holds one line per mode.
const TUTOR_TAG: isize = 7;
/// Marks the "Phone Remote" line, and the lines of its submenu.
const PHONE_TAG: isize = 8;
const PHONE_SWITCH_TAG: isize = 1;
const PHONE_LINK_TAGS: [isize; 2] = [2, 3];
/// Marks the "Brain" line, whose submenu is written anew each time the menu opens.
const BRAIN_TAG: isize = 9;
/// The tag of the first mode's line in the "Tutor" submenu; the others follow in menu order.
const FIRST_TUTOR_MODE_TAG: isize = 10;

/// The tag of `mode`'s line in the "Tutor" submenu.
pub fn tutor_tag(mode: TutorMode) -> isize {
    let index = TutorMode::ALL.iter().position(|each| *each == mode).unwrap_or_default();
    FIRST_TUTOR_MODE_TAG + isize::try_from(index).unwrap_or_default()
}

/// The mode a line of the "Tutor" submenu stands for, or `None` for any other tag.
pub fn tutor_mode_for_tag(tag: isize) -> Option<TutorMode> {
    TutorMode::ALL.into_iter().find(|mode| tutor_tag(*mode) == tag)
}

/// The menu line for the cost so far, such as
/// `Estimated API cost since start: $0.042 (prices of 2026-12)`.
pub fn cost_title(summary: &str) -> String {
    format!("Estimated API cost since start: {summary} (prices of {})", osd_engine::cost::PRICES_CHECKED)
}

/// What the menu shows of the task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskShown {
    /// No task, or it has ended: the task lines are hidden.
    None,
    /// A task runs: it can be paused or stopped.
    Running,
    /// A task is paused: it can be resumed or stopped.
    Paused,
}

/// The title of the line that pauses or resumes the task, if it is shown.
pub fn task_toggle_title(shown: TaskShown) -> Option<&'static str> {
    match shown {
        TaskShown::None => None,
        TaskShown::Running => Some("Pause Task"),
        TaskShown::Paused => Some("Resume Task"),
    }
}

/// The menu line for a newer version.
pub fn update_title(version: &str) -> String {
    format!("Version {version} is available…")
}

/// A model the person can choose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelShown {
    /// What it is asked by, such as `claude-haiku-5-5`.
    pub name: String,
    /// What the person knows it as.
    pub title: String,
}

/// How it stands with the person's ChatGPT plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanShown {
    /// They are not signed in.
    SignedOut,
    /// They are signing in with their browser.
    SigningIn,
    /// They are signed in.
    SignedIn {
        /// The e-mail address of the account, if it has one.
        person: Option<String>,
        /// The models of the plan.
        models: Vec<ModelShown>,
    },
}

/// What the menu's "Brain" shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrainsShown {
    /// The models paid for with the Anthropic API key.
    pub claude: Vec<ModelShown>,
    /// Those paid for with the OpenAI API key.
    pub openai: Vec<ModelShown>,
    /// Those of the ChatGPT plan.
    pub plan: PlanShown,
    /// The name of the one that answers now.
    pub answering: String,
}

/// What the settings of the voice do.
pub struct VoiceActions {
    /// The voice and the language now; the model can change them too.
    pub manner: Box<dyn Fn() -> Manner>,
    /// Has it speak in the voice with this name.
    pub on_voice: Box<dyn Fn(&str)>,
    /// Has it answer in this language, or in the one the person speaks.
    pub on_language: Box<dyn Fn(Option<Language>)>,
    /// Lets the person hear the voice.
    pub on_sample: Box<dyn Fn()>,
}

/// What the lines of the menu's "Brain" do.
pub struct BrainActions {
    /// What there is to choose from; read each time the menu opens.
    pub shown: Box<dyn Fn() -> BrainsShown>,
    /// Has the model with this name answer.
    pub on_choose: Box<dyn Fn(&str)>,
    /// Has the person sign in to ChatGPT with their browser.
    pub on_sign_in: Box<dyn Fn()>,
    /// Gives up waiting for the browser.
    pub on_cancel_sign_in: Box<dyn Fn()>,
    /// Signs the person out of ChatGPT.
    pub on_sign_out: Box<dyn Fn()>,
}

/// What the lines of the menu's "Memory" do.
pub struct MemoryActions {
    /// Whether what happens is written down.
    pub is_on: Box<dyn Fn() -> bool>,
    /// Turns that on (true) or off.
    pub on_switch: Box<dyn Fn(bool)>,
    /// Shows what is remembered.
    pub on_show: Box<dyn Fn()>,
    /// Asks whether to forget everything, and does.
    pub on_forget: Box<dyn Fn()>,
}

/// What the lines of the menu's "Phone Remote" do.
pub struct PhoneActions {
    /// Whether the phone is let in; read each time the menu opens, since it may fail.
    pub is_on: Box<dyn Fn() -> bool>,
    /// Lets the phone in (true) or not any more.
    pub on_switch: Box<dyn Fn(bool)>,
    /// Shows the link that opens this Mac on the phone.
    pub on_show_link: Box<dyn Fn()>,
    /// Asks whether to make a new link, and does.
    pub on_new_link: Box<dyn Fn()>,
}

/// What the commands of the menu, and those of the settings window, do.
pub struct Actions {
    /// Opens the settings window.
    pub on_settings: Box<dyn Fn()>,
    /// The voice; `None` with a realtime model, which brings its own.
    pub voice: Option<VoiceActions>,
    /// The names the person wrote down for the assistant to know, one per line.
    pub names: Box<dyn Fn() -> String>,
    /// Keeps the names as they are written now.
    pub on_names: Box<dyn Fn(String)>,
    /// Whether the assistant's cursor is shown; the menu item's tick follows it.
    pub is_cursor_shown: Cell<bool>,
    /// Shows or hides the assistant's cursor.
    pub on_cursor_shown: Box<dyn Fn(bool)>,
    /// Whether replies are spoken (ticked) or written; read each time the menu opens, since
    /// the model can also switch it.
    pub is_reply_spoken: Box<dyn Fn() -> bool>,
    /// Turns spoken replies on (true) or off, so they are written instead.
    pub on_reply_spoken: Box<dyn Fn(bool)>,
    /// False when the session has no sound (`--no-audio`): replies are always written, and
    /// the switch is shown greyed out.
    pub can_speak: bool,
    /// The tutor mode now; read each time the menu opens, since the model can also change it.
    pub tutor_mode: Box<dyn Fn() -> TutorMode>,
    /// Sets the tutor mode the person picked.
    pub on_tutor_mode: Box<dyn Fn(TutorMode)>,
    /// False when the session has no board or no lesson planner: the "Tutor" line is shown
    /// greyed out.
    pub can_tutor: bool,
    /// Whether a click that pays, buys, sends or deletes waits for the person to allow it.
    pub asks_first: Box<dyn Fn() -> bool>,
    /// Turns that on (true) or off.
    pub on_asks_first: Box<dyn Fn(bool)>,
    /// The models that can answer; `None` with a realtime model, which leaves the line out.
    pub brains: Option<BrainActions>,
    /// The memory; `None` when the session has none (`--no-memory`), which leaves its line out.
    pub memory: Option<MemoryActions>,
    /// The way in from the phone.
    pub phone: PhoneActions,
    /// Stop what the assistant is saying and doing; the session goes on.
    pub on_stop: Box<dyn Fn()>,
    /// End the session and the app.
    pub on_quit: Rc<dyn Fn()>,
    /// Pause a running task, or resume a paused one, as the menu showed it when it opened.
    pub on_task_toggle: Box<dyn Fn(TaskShown)>,
    /// How the task stood when the menu last opened. Clicking the menu is itself the person's
    /// input, which may change the task before the choice arrives.
    pub task_shown_at_open: Cell<TaskShown>,
    /// Stop the task.
    pub on_task_stop: Box<dyn Fn()>,
    /// Told when the menu opens (true) and closes (false): a click that opened it is not the
    /// person taking over a task.
    pub on_menu_shown: Box<dyn Fn(bool)>,
    /// The task's line, read each time the menu opens; `None` while no task is open.
    pub task_line: Box<dyn Fn() -> Option<String>>,
    /// How the task stands, read each time the menu opens.
    pub task_shown: Box<dyn Fn() -> TaskShown>,
    /// The newer version, once it is known. Filled in from another thread; the menu reads
    /// it each time it opens.
    pub newer_version: Arc<OnceLock<String>>,
    /// The cost of the API use so far, for the menu, such as `$0.042`.
    pub cost: Box<dyn Fn() -> String>,
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements, and this class adds no `Drop`
    // logic beyond dropping its Rust fields. It is created and used on the main thread only.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OpenSkyDriveMenuTarget"]
    #[ivars = Rc<Actions>]
    struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(stop:))]
        fn stop(&self, _sender: Option<&AnyObject>) {
            (self.ivars().on_stop)();
        }

        #[unsafe(method(openSettings:))]
        fn open_settings(&self, _sender: Option<&AnyObject>) {
            (self.ivars().on_settings)();
        }

        // The ticks are set again each time the menu opens.
        #[unsafe(method(toggleCursor:))]
        fn toggle_cursor(&self, _sender: Option<&AnyObject>) {
            let actions = self.ivars();
            let is_shown = !actions.is_cursor_shown.get();
            actions.is_cursor_shown.set(is_shown);
            (actions.on_cursor_shown)(is_shown);
        }

        #[unsafe(method(toggleReplySpoken:))]
        fn toggle_reply_spoken(&self, _sender: Option<&AnyObject>) {
            let actions = self.ivars();
            (actions.on_reply_spoken)(!(actions.is_reply_spoken)());
        }

        #[unsafe(method(toggleAsksFirst:))]
        fn toggle_asks_first(&self, _sender: Option<&AnyObject>) {
            let actions = self.ivars();
            (actions.on_asks_first)(!(actions.asks_first)());
        }

        #[unsafe(method(chooseBrain:))]
        fn choose_brain(&self, sender: Option<&AnyObject>) {
            let Some(brains) = &self.ivars().brains else { return };
            let item = sender.and_then(|sender| sender.downcast_ref::<NSMenuItem>());
            let name = item.and_then(|item| item.representedObject());
            if let Some(name) = name.and_then(|name| name.downcast::<NSString>().ok()) {
                (brains.on_choose)(&name.to_string());
            }
        }

        #[unsafe(method(signIn:))]
        fn sign_in(&self, _sender: Option<&AnyObject>) {
            if let Some(brains) = &self.ivars().brains {
                (brains.on_sign_in)();
            }
        }

        #[unsafe(method(cancelSignIn:))]
        fn cancel_sign_in(&self, _sender: Option<&AnyObject>) {
            if let Some(brains) = &self.ivars().brains {
                (brains.on_cancel_sign_in)();
            }
        }

        #[unsafe(method(signOut:))]
        fn sign_out(&self, _sender: Option<&AnyObject>) {
            if let Some(brains) = &self.ivars().brains {
                (brains.on_sign_out)();
            }
        }

        #[unsafe(method(manageUsage:))]
        fn manage_usage(&self, _sender: Option<&AnyObject>) {
            open_address(osd_engine::chatgpt::USAGE_PAGE);
        }

        #[unsafe(method(toggleMemory:))]
        fn toggle_memory(&self, _sender: Option<&AnyObject>) {
            if let Some(memory) = &self.ivars().memory {
                (memory.on_switch)(!(memory.is_on)());
            }
        }

        #[unsafe(method(showMemory:))]
        fn show_memory(&self, _sender: Option<&AnyObject>) {
            if let Some(memory) = &self.ivars().memory {
                (memory.on_show)();
            }
        }

        #[unsafe(method(forgetEverything:))]
        fn forget_everything(&self, _sender: Option<&AnyObject>) {
            if let Some(memory) = &self.ivars().memory {
                (memory.on_forget)();
            }
        }

        #[unsafe(method(togglePhone:))]
        fn toggle_phone(&self, _sender: Option<&AnyObject>) {
            let phone = &self.ivars().phone;
            (phone.on_switch)(!(phone.is_on)());
        }

        #[unsafe(method(showPhoneLink:))]
        fn show_phone_link(&self, _sender: Option<&AnyObject>) {
            (self.ivars().phone.on_show_link)();
        }

        #[unsafe(method(renewPhoneLink:))]
        fn renew_phone_link(&self, _sender: Option<&AnyObject>) {
            (self.ivars().phone.on_new_link)();
        }

        #[unsafe(method(chooseTutorMode:))]
        fn choose_tutor_mode(&self, sender: Option<&AnyObject>) {
            let Some(item) = sender.and_then(|sender| sender.downcast_ref::<NSMenuItem>()) else { return };
            let Some(mode) = tutor_mode_for_tag(item.tag()) else { return };
            (self.ivars().on_tutor_mode)(mode);
        }

        #[unsafe(method(toggleTask:))]
        fn toggle_task(&self, _sender: Option<&AnyObject>) {
            let actions = self.ivars();
            (actions.on_task_toggle)(actions.task_shown_at_open.get());
        }

        #[unsafe(method(stopTask:))]
        fn stop_task(&self, _sender: Option<&AnyObject>) {
            (self.ivars().on_task_stop)();
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            (self.ivars().on_quit)();
        }

        #[unsafe(method(openReleases:))]
        fn open_releases(&self, _sender: Option<&AnyObject>) {
            let page = NSURL::URLWithString(&NSString::from_str(osd_engine::update::RELEASES_PAGE));
            if let Some(page) = page {
                NSWorkspace::sharedWorkspace().openURL(&page);
            }
        }
    }

    unsafe impl NSObjectProtocol for MenuTarget {}

    unsafe impl NSMenuDelegate for MenuTarget {
        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, _menu: &NSMenu) {
            (self.ivars().on_menu_shown)(true);
        }

        #[unsafe(method(menuDidClose:))]
        fn menu_did_close(&self, _menu: &NSMenu) {
            (self.ivars().on_menu_shown)(false);
        }

        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            if let Some(header) = menu.itemWithTag(HEADER_TAG) {
                let line = (self.ivars().task_line)();
                header.setTitle(&NSString::from_str(line.as_deref().unwrap_or(HEADER)));
            }
            for (tag, is_on) in [
                (REPLY_TAG, (self.ivars().is_reply_spoken)()),
                (CURSOR_TAG, self.ivars().is_cursor_shown.get()),
                (ASKS_FIRST_TAG, (self.ivars().asks_first)()),
            ] {
                if let Some(item) = menu.itemWithTag(tag) {
                    item.setState(tick(is_on));
                }
            }
            if let Some(memory) = &self.ivars().memory
                && let Some(submenu) = menu.itemWithTag(MEMORY_TAG).and_then(|item| item.submenu())
                && let Some(switch) = submenu.itemWithTag(REMEMBER_TAG)
            {
                switch.setState(tick((memory.is_on)()));
            }
            if let Some(submenu) = menu.itemWithTag(TUTOR_TAG).and_then(|item| item.submenu()) {
                tick_tutor_mode(&submenu, (self.ivars().tutor_mode)());
            }
            if let Some(brains) = &self.ivars().brains
                && let Some(submenu) = menu.itemWithTag(BRAIN_TAG).and_then(|item| item.submenu())
            {
                write_brains(&submenu, &(brains.shown)(), self);
            }
            if let Some(submenu) = menu.itemWithTag(PHONE_TAG).and_then(|item| item.submenu()) {
                show_phone_switch(&submenu, (self.ivars().phone.is_on)());
            }
            let shown = (self.ivars().task_shown)();
            self.ivars().task_shown_at_open.set(shown);
            let title = task_toggle_title(shown);
            if let Some(item) = menu.itemWithTag(TASK_TOGGLE_TAG) {
                item.setTitle(&NSString::from_str(title.unwrap_or_default()));
                item.setHidden(title.is_none());
            }
            if let Some(item) = menu.itemWithTag(TASK_STOP_TAG) {
                item.setHidden(title.is_none());
            }
            if let Some(item) = menu.itemWithTag(COST_ITEM_TAG) {
                item.setTitle(&NSString::from_str(&cost_title(&(self.ivars().cost)())));
                item.setToolTip(Some(ns_string!(
                    "An estimate from the tokens each answer reports and the service's list prices, not the bill."
                )));
            }
            let Some(version) = self.ivars().newer_version.get() else { return };
            if let Some(item) = menu.itemWithTag(UPDATE_ITEM_TAG) {
                item.setTitle(&NSString::from_str(&update_title(version)));
                item.setHidden(false);
            }
        }
    }
);

impl MenuTarget {
    fn new(mtm: MainThreadMarker, actions: Rc<Actions>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(actions);
        // SAFETY: the designated initialiser of the superclass, called once on a freshly
        // allocated object whose fields are set.
        unsafe { msg_send![super(this), init] }
    }
}

/// The installed menu-bar item. It disappears when this is dropped.
pub struct StatusItem {
    item: Retained<NSStatusItem>,
    // Menu items do not retain their target, so it is kept alive here.
    _target: Retained<MenuTarget>,
}

impl Drop for StatusItem {
    fn drop(&mut self) {
        BUTTON.take();
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}

thread_local! {
    /// What is seen of the item in the menu bar. Only on the main thread.
    static BUTTON: RefCell<Option<Retained<NSStatusBarButton>>> = const { RefCell::new(None) };
}

/// Says in the menu bar whether the Mac is being used from the phone, which turns its
/// microphone off. From any thread.
pub fn show_phone_use(is_on_phone: bool) {
    DispatchQueue::main().exec_async(move || {
        BUTTON.with_borrow(|button| {
            if let Some(button) = button {
                button.setTitle(title(is_on_phone));
            }
        });
    });
}

/// What the item says in the menu bar.
fn title(is_on_phone: bool) -> &'static NSString {
    if is_on_phone { ns_string!("◉ OSD on phone") } else { ns_string!("◉ OSD") }
}

/// Puts the item in the menu bar.
pub fn install(mtm: MainThreadMarker, actions: Rc<Actions>) -> StatusItem {
    let target = MenuTarget::new(mtm, actions);
    let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    if let Some(button) = item.button(mtm) {
        button.setTitle(title(false));
        BUTTON.set(Some(button));
    }
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    let header = menu_item(mtm, &NSString::from_str(HEADER), None, &target);
    header.setEnabled(false);
    header.setTag(HEADER_TAG);
    menu.addItem(&header);
    // Filled in each time the menu opens; see `menu_needs_update`.
    let cost = menu_item(mtm, &NSString::from_str(&cost_title(&(target.ivars().cost)())), None, &target);
    cost.setTag(COST_ITEM_TAG);
    cost.setEnabled(false);
    menu.addItem(&cost);
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    menu.addItem(&menu_item(mtm, ns_string!("Stop (Esc Esc)"), Some(sel!(stop:)), &target));
    // Hidden until a task is open; see `menu_needs_update`.
    let task_toggle = menu_item(mtm, ns_string!("Pause Task"), Some(sel!(toggleTask:)), &target);
    task_toggle.setTag(TASK_TOGGLE_TAG);
    task_toggle.setHidden(true);
    menu.addItem(&task_toggle);
    let task_stop = menu_item(mtm, ns_string!("Stop Task"), Some(sel!(stopTask:)), &target);
    task_stop.setTag(TASK_STOP_TAG);
    task_stop.setHidden(true);
    menu.addItem(&task_stop);
    let cursor = menu_item(mtm, ns_string!("Show Cursor"), Some(sel!(toggleCursor:)), &target);
    cursor.setTag(CURSOR_TAG);
    menu.addItem(&cursor);
    let reply = menu_item(mtm, ns_string!("Speak Replies"), Some(sel!(toggleReplySpoken:)), &target);
    reply.setTag(REPLY_TAG);
    reply.setEnabled(target.ivars().can_speak);
    menu.addItem(&reply);
    let asks_first =
        menu_item(mtm, ns_string!("Ask Before Risky Clicks"), Some(sel!(toggleAsksFirst:)), &target);
    asks_first.setTag(ASKS_FIRST_TAG);
    menu.addItem(&asks_first);
    let tutor = menu_item(mtm, ns_string!("Tutor"), None, &target);
    tutor.setTag(TUTOR_TAG);
    tutor.setEnabled(target.ivars().can_tutor);
    let modes = NSMenu::new(mtm);
    modes.setAutoenablesItems(false);
    for mode in TutorMode::ALL {
        let line = menu_item(mtm, &NSString::from_str(mode.title()), Some(sel!(chooseTutorMode:)), &target);
        line.setTag(tutor_tag(mode));
        modes.addItem(&line);
    }
    tick_tutor_mode(&modes, (target.ivars().tutor_mode)());
    tutor.setSubmenu(Some(&modes));
    menu.addItem(&tutor);
    if target.ivars().brains.is_some() {
        // Its submenu is written each time the menu opens; see `menu_needs_update`.
        let lines = NSMenu::new(mtm);
        lines.setAutoenablesItems(false);
        let brain = menu_item(mtm, ns_string!("Brain"), None, &target);
        brain.setTag(BRAIN_TAG);
        brain.setSubmenu(Some(&lines));
        menu.addItem(&brain);
    }
    if target.ivars().memory.is_some() {
        let lines = NSMenu::new(mtm);
        lines.setAutoenablesItems(false);
        let switch = menu_item(mtm, ns_string!("Remember What I Do"), Some(sel!(toggleMemory:)), &target);
        switch.setTag(REMEMBER_TAG);
        lines.addItem(&switch);
        lines.addItem(&menu_item(mtm, ns_string!("Show Memory…"), Some(sel!(showMemory:)), &target));
        lines.addItem(&menu_item(
            mtm,
            ns_string!("Forget Everything…"),
            Some(sel!(forgetEverything:)),
            &target,
        ));
        let line = menu_item(mtm, ns_string!("Memory"), None, &target);
        line.setTag(MEMORY_TAG);
        line.setSubmenu(Some(&lines));
        menu.addItem(&line);
    }
    let lines = NSMenu::new(mtm);
    lines.setAutoenablesItems(false);
    let [show_link, new_link] = PHONE_LINK_TAGS;
    for (tag, title, action) in [
        (PHONE_SWITCH_TAG, ns_string!("Let My Phone In"), sel!(togglePhone:)),
        (show_link, ns_string!("Show Link…"), sel!(showPhoneLink:)),
        (new_link, ns_string!("New Link…"), sel!(renewPhoneLink:)),
    ] {
        let line = menu_item(mtm, title, Some(action), &target);
        line.setTag(tag);
        lines.addItem(&line);
    }
    let phone = menu_item(mtm, ns_string!("Phone Remote"), None, &target);
    phone.setTag(PHONE_TAG);
    phone.setSubmenu(Some(&lines));
    menu.addItem(&phone);
    // Hidden until a newer version is known; see `menu_needs_update`.
    let update = menu_item(mtm, ns_string!(""), Some(sel!(openReleases:)), &target);
    update.setTag(UPDATE_ITEM_TAG);
    update.setHidden(true);
    menu.addItem(&update);
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    menu.addItem(&menu_item(mtm, ns_string!("Settings…"), Some(sel!(openSettings:)), &target));
    menu.addItem(&menu_item(mtm, ns_string!("Quit OpenSkyDrive"), Some(sel!(quit:)), &target));
    // The menu does not retain its delegate; `StatusItem` keeps the target alive.
    menu.setDelegate(Some(ProtocolObject::from_ref(&*target)));
    item.setMenu(Some(&menu));
    StatusItem { item, _target: target }
}

/// Ticks `mode`'s line in the "Tutor" submenu and unticks the others.
fn tick_tutor_mode(submenu: &NSMenu, mode: TutorMode) {
    for each in TutorMode::ALL {
        if let Some(line) = submenu.itemWithTag(tutor_tag(each)) {
            line.setState(tick(each == mode));
        }
    }
}

/// Writes the "Brain" submenu anew.
fn write_brains(submenu: &NSMenu, shown: &BrainsShown, target: &MenuTarget) {
    let mtm = target.mtm();
    submenu.removeAllItems();
    let add = |title: &str, action: Option<objc2::runtime::Sel>| {
        let line = menu_item(mtm, &NSString::from_str(title), action, target);
        line.setEnabled(action.is_some());
        submenu.addItem(&line);
        line
    };
    let add_model = |model: &ModelShown| {
        let line = add(&model.title, Some(sel!(chooseBrain:)));
        line.setState(tick(model.name == shown.answering));
        // SAFETY: any object can be represented; `choose_brain` reads it back as a string.
        unsafe { line.setRepresentedObject(Some(&NSString::from_str(&model.name))) };
    };
    let add_separator = || submenu.addItem(&NSMenuItem::separatorItem(mtm));
    shown.claude.iter().chain(&shown.openai).for_each(add_model);
    add_separator();
    match &shown.plan {
        PlanShown::SignedOut => {
            add("Continue with ChatGPT", Some(sel!(signIn:)));
        }
        PlanShown::SigningIn => {
            add("Waiting for Your Browser…", None);
            add("Cancel Sign-In", Some(sel!(cancelSignIn:)));
        }
        PlanShown::SignedIn { person, models } => {
            let is_in_use = Kind::of(&shown.answering) == Kind::ChatGpt;
            models.iter().for_each(add_model);
            add_separator();
            add(&plan_title(person.as_deref(), is_in_use), None);
            add(MANAGE_USAGE, Some(sel!(manageUsage:)));
            let sign_out = add("Sign Out of ChatGPT", Some(sel!(signOut:)));
            sign_out.setEnabled(!is_in_use);
            if is_in_use {
                sign_out.setToolTip(Some(ns_string!("Choose another brain first.")));
            }
        }
    }
}

/// The line that says whose ChatGPT plan there is, and whether it `is_in_use`.
pub fn plan_title(person: Option<&str>, is_in_use: bool) -> String {
    let title = if is_in_use { "Using ChatGPT plan" } else { "Signed in to ChatGPT" };
    person.map_or_else(|| title.to_owned(), |person| format!("{title} ({person})"))
}

/// Ticks the switch in the "Phone Remote" submenu, and offers the link while the phone is let in.
fn show_phone_switch(submenu: &NSMenu, is_on: bool) {
    if let Some(switch) = submenu.itemWithTag(PHONE_SWITCH_TAG) {
        switch.setState(tick(is_on));
    }
    for line in PHONE_LINK_TAGS.into_iter().filter_map(|tag| submenu.itemWithTag(tag)) {
        line.setEnabled(is_on);
    }
}

/// The tick beside a menu item that is switched on.
fn tick(is_on: bool) -> NSControlStateValue {
    if is_on { NSControlStateValueOn } else { NSControlStateValueOff }
}

fn menu_item(
    mtm: MainThreadMarker,
    title: &NSString,
    action: Option<objc2::runtime::Sel>,
    target: &MenuTarget,
) -> Retained<NSMenuItem> {
    // SAFETY: a standard initialiser with a valid title and an empty key equivalent; the
    // target implements the selectors passed here and outlives the menu (see `StatusItem`).
    unsafe {
        let item = NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            title,
            action,
            ns_string!(""),
        );
        item.setTarget(Some(target));
        item
    }
}

#[cfg(test)]
mod tests {
    use super::{
        TaskShown, TutorMode, cost_title, plan_title, task_toggle_title, tutor_mode_for_tag, tutor_tag,
        update_title,
    };

    #[test]
    fn each_tutor_mode_has_its_own_tag_and_reads_back() {
        let tags: Vec<isize> = TutorMode::ALL.into_iter().map(tutor_tag).collect();
        assert_eq!(tags, [10, 11, 12]);
        for mode in TutorMode::ALL {
            assert_eq!(tutor_mode_for_tag(tutor_tag(mode)), Some(mode));
            assert_eq!(TutorMode::from_word(mode.title()), Some(mode));
        }
        // The other lines' tags are never taken for a mode.
        for tag in [0, 1, 2, 3, 4, 5, 6, 7, 9, 13, 14, 15, -1, -10, 100, isize::MIN, isize::MAX] {
            assert_eq!(tutor_mode_for_tag(tag), None, "{tag}");
        }
    }

    #[test]
    fn the_cost_line_shows_the_summary_and_when_the_prices_are_from() {
        assert_eq!(cost_title("$0.042"), "Estimated API cost since start: $0.042 (prices of 2026-12)");
    }

    #[test]
    fn the_plan_line_says_whose_plan_it_is_and_whether_it_is_used() {
        assert_eq!(plan_title(None, true), "Using ChatGPT plan");
        assert_eq!(plan_title(Some("me@example.org"), false), "Signed in to ChatGPT (me@example.org)");
    }

    #[test]
    fn the_task_line_says_what_it_will_do() {
        assert_eq!(task_toggle_title(TaskShown::None), None);
        assert_eq!(task_toggle_title(TaskShown::Running), Some("Pause Task"));
        assert_eq!(task_toggle_title(TaskShown::Paused), Some("Resume Task"));
    }

    #[test]
    fn the_update_line_names_the_version() {
        assert_eq!(update_title("0.2.0"), "Version 0.2.0 is available…");
    }
}
