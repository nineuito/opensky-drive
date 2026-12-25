//! What happens when the app is opened with no arguments, the way a person opens an app:
//! anything still missing (what the model needs to answer, the permissions) is set up in a few
//! dialogs, then a session starts.

use crate::OpenOptions;
use crate::accounts::Accounts;
use crate::brain_dialog::{MANAGE_USAGE, sentence};
use crate::brains::{self, Kind};
use crate::doctor::{self, MicrophoneAccess};
use crate::key_store;
use crate::live::Failed;
use anyhow::Context;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSApplication, NSApplicationActivationOptions,
    NSApplicationActivationPolicy, NSEvent, NSEventModifierFlags, NSEventType, NSMenu, NSMenuItem,
    NSModalResponseStop, NSSecureTextField, NSWorkspace,
};
use objc2_foundation::{NSBundle, NSPoint, NSRect, NSSize, NSString, NSURL, ns_string};
use osd_engine::chatgpt::{Account, SignInError, USAGE_PAGE};
use osd_engine::key_check::{self, KeyCheck};
use osd_engine::provider::Provider;
use osd_engine::realtime::ApiKey;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

/// What the person chooses between when nothing can answer yet, or when they ask to choose.
const BRAINS_TEXT: &str = "OpenSkyDrive hears you and speaks on this Mac by itself. Your words and pictures of your screen go to the model that answers:\n\n•  GPT, as a part of your ChatGPT plan. You sign in with your browser.\n•  Claude, with your own Anthropic API key. Each answer costs a little.\n•  GPT, with your own OpenAI API key. Each answer costs more than Claude's.\n\nYou can change this at any time in the menu bar, under Brain.";
const WAITING_TEXT: &str = "On the page that has opened there, allow OpenSkyDrive to use your ChatGPT plan. Then this goes on by itself.";
/// The button that lets the person choose again after a session could not go on.
const CHOOSE_BRAIN: &str = "Choose Who Answers…";

/// How often the permissions are looked at while a dialog asks for one.
const PERMISSIONS_PERIOD: Duration = Duration::from_secs(2);

/// Said once, when setup is done.
const READY_TEXT: &str = "It is listening now: just say what you need. The bar at the top of the screen shows what it hears and does. In it, the wing opens a field to write in, the gear opens the settings and the cross closes the app. Saying \"goodbye\" closes it too.\n\nPress Escape twice at any time to stop what it is doing.";

/// A permission a session needs that is not granted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// The app may not control the mouse and keyboard or read other apps.
    Accessibility,
    /// The app may not take pictures of the screen.
    ScreenRecording,
    /// The microphone was refused. Not yet asked is fine: macOS asks on first use.
    Microphone,
}

impl Missing {
    /// What the permission is called on this Mac.
    fn name(self) -> String {
        match self {
            Self::Accessibility => doctor::accessibility_list_name(),
            Self::ScreenRecording => "Screen Recording".to_owned(),
            Self::Microphone => "Microphone".to_owned(),
        }
    }

    /// Where its switch is in System Settings.
    fn place(self) -> String {
        match self {
            Self::ScreenRecording => {
                "in the upper list under Privacy & Security > Screen & System Audio Recording".to_owned()
            }
            Self::Accessibility | Self::Microphone => format!("under Privacy & Security > {}", self.name()),
        }
    }

    /// The address that opens the permission's list in System Settings.
    fn settings_url(self) -> &'static str {
        match self {
            Self::Accessibility => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
            }
            Self::ScreenRecording => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
            }
            Self::Microphone => "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
        }
    }

    /// What the app needs it for.
    fn purpose(self) -> &'static str {
        match self {
            Self::Accessibility => "to move the pointer, type and read what apps show",
            Self::ScreenRecording => "to see what is on your screen",
            Self::Microphone => "to hear you",
        }
    }
}

/// The permissions the app has, read once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Readiness {
    /// Accessibility is granted and input can be posted.
    pub can_control: bool,
    /// Screen Recording is granted.
    pub can_capture: bool,
    /// The state of the Microphone permission.
    pub microphone: MicrophoneAccess,
}

impl Readiness {
    /// The permissions still to be granted, in the order they are asked for.
    pub fn missing_permissions(self) -> Vec<Missing> {
        let mut missing = Vec::new();
        if !self.can_control {
            missing.push(Missing::Accessibility);
        }
        if !self.can_capture {
            missing.push(Missing::ScreenRecording);
        }
        if self.microphone == MicrophoneAccess::Denied {
            missing.push(Missing::Microphone);
        }
        missing
    }
}

/// Why pasted text cannot be an API key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyProblem {
    /// Nothing was entered.
    Empty,
    /// It has spaces, line breaks or characters a key never has.
    BadCharacters,
    /// It does not start the way the company's keys do.
    WrongStart(Provider),
    /// It is too short or too long to be a key.
    BadLength,
}

impl KeyProblem {
    /// What to tell the person.
    pub fn message(self) -> String {
        match self {
            Self::Empty => "Paste your key into the field first.".to_owned(),
            Self::BadCharacters => {
                "That has spaces or other characters a key never has. Copy the key again, on its own."
                    .to_owned()
            }
            Self::WrongStart(provider) => format!(
                "{} keys start with {}. Copy the whole key and paste it again.",
                provider.name(),
                provider.key_start()
            ),
            Self::BadLength => {
                "That is not the length of a key. Copy the whole key and paste it again.".to_owned()
            }
        }
    }
}

/// The key in `text` with the space around it removed, if it can be an API key of `provider`.
///
/// # Errors
/// Returns what is wrong with the text.
pub fn clean_api_key(provider: Provider, text: &str) -> Result<String, KeyProblem> {
    let key = text.trim();
    if key.is_empty() {
        return Err(KeyProblem::Empty);
    }
    if !key.chars().all(|character| character.is_ascii_graphic()) {
        return Err(KeyProblem::BadCharacters);
    }
    if !key.starts_with(provider.key_start()) {
        return Err(KeyProblem::WrongStart(provider));
    }
    if !(20..=512).contains(&key.len()) {
        return Err(KeyProblem::BadLength);
    }
    Ok(key.to_owned())
}

/// The title of the dialog that asks for `permission`.
fn permission_title(permission: Missing, is_still_off: bool) -> String {
    let name = permission.name();
    if is_still_off { format!("{name} is still off") } else { format!("Turn on {name}") }
}

/// The text of the dialog that asks for `permission`. The `later` ones are asked for after it.
fn permission_text(permission: Missing, later: &[Missing]) -> String {
    let mut text = format!(
        "OpenSkyDrive needs it {}.\n\nIn System Settings, turn on OpenSkyDrive {}. This then goes on by itself.",
        permission.purpose(),
        permission.place()
    );
    if !later.is_empty() {
        let names: Vec<String> = later.iter().map(|item| item.name()).collect();
        text.push_str(&format!("\n\nAfter that: {}.", names.join(", ")));
    }
    text
}

/// The `missing` permissions as a new process of this app reports them, one on each line.
fn permissions_report(missing: &[Missing]) -> String {
    missing.iter().map(|item| format!("{}\n", item.name())).collect()
}

/// The report of this process, for the copy of the app that started it.
pub fn own_permissions_report() -> String {
    permissions_report(&readiness().missing_permissions())
}

/// What the person chose in a dialog, by the order of its buttons.
pub(crate) fn choice(alert: &NSAlert) -> isize {
    alert.runModal() - NSAlertFirstButtonReturn
}

/// What the person chose in a dialog shown during a session, by the order of its buttons. This
/// app comes to the front for it, and then gives the front back to the app that had it: a session
/// types into the app in front, which must never be this one.
pub(crate) fn choice_in_front(mtm: MainThreadMarker, alert: &NSAlert) -> isize {
    let app = NSApplication::sharedApplication(mtm);
    let before = NSWorkspace::sharedWorkspace().frontmostApplication();
    #[expect(deprecated, reason = "`activate` alone does not bring an app without a Dock icon to the front")]
    app.activateIgnoringOtherApps(true);
    let choice = choice(alert);
    if let Some(before) = before {
        app.yieldActivationToApplication(&before);
        before.activateWithOptions(NSApplicationActivationOptions::empty());
    }
    choice
}

/// A dialog with the given buttons, the first of which Return chooses.
pub(crate) fn alert(mtm: MainThreadMarker, title: &str, text: &str, buttons: &[&str]) -> Retained<NSAlert> {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(text));
    for button in buttons {
        alert.addButtonWithTitle(&NSString::from_str(button));
    }
    alert
}

pub(crate) fn open_address(address: &str) {
    // What comes after the question mark can be meant for the browser alone.
    let place = address.split('?').next().unwrap_or_default();
    match NSURL::URLWithString(&NSString::from_str(address)) {
        Some(url) => {
            if !NSWorkspace::sharedWorkspace().openURL(&url) {
                tracing::warn!(place, "could not be opened");
            }
        }
        None => tracing::warn!(place, "is not an address"),
    }
}

/// Gives the app an Edit menu. Without one, Command-V does nothing in a text field, because
/// the shortcut belongs to the menu item.
pub(crate) fn install_edit_menu(mtm: MainThreadMarker, app: &NSApplication) {
    let item = |title: &NSString, action, key: &NSString| {
        // SAFETY: a standard initialiser with a valid title, a selector of the first
        // responder (no target is set) and a key equivalent.
        unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), title, Some(action), key)
        }
    };
    let edit = NSMenu::new(mtm);
    edit.setTitle(ns_string!("Edit"));
    edit.addItem(&item(ns_string!("Cut"), sel!(cut:), ns_string!("x")));
    edit.addItem(&item(ns_string!("Copy"), sel!(copy:), ns_string!("c")));
    edit.addItem(&item(ns_string!("Paste"), sel!(paste:), ns_string!("v")));
    edit.addItem(&item(ns_string!("Select All"), sel!(selectAll:), ns_string!("a")));
    let edit_item = NSMenuItem::new(mtm);
    edit_item.setSubmenu(Some(&edit));

    let app_menu = NSMenu::new(mtm);
    let quit = item(ns_string!("Quit OpenSkyDrive"), sel!(terminate:), ns_string!("q"));
    quit.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
    app_menu.addItem(&quit);
    app_menu.addItem(&item(ns_string!("Close Window"), sel!(performClose:), ns_string!("w")));
    let app_item = NSMenuItem::new(mtm);
    app_item.setSubmenu(Some(&app_menu));

    let main = NSMenu::new(mtm);
    main.addItem(&app_item);
    main.addItem(&edit_item);
    app.setMainMenu(Some(&main));
}

/// Brings the app's dialogs to the front and gives them the keyboard.
fn come_forward(mtm: MainThreadMarker, app: &NSApplication) {
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    install_edit_menu(mtm, app);
    #[expect(deprecated, reason = "`activate` alone does not bring a just-started app to the front")]
    app.activateIgnoringOtherApps(true);
}

/// Gives the front back to the app the person was using. A session types into the frontmost
/// app, and that must never be this one. The menu goes too, so that a Command-Q pressed for
/// another app cannot end the session without releasing held keys.
fn step_back(app: &NSApplication) {
    app.setMainMenu(None);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.hide(None);
    app.deactivate();
}

/// Asks for the API key until the service accepts one, and stores it. `None` means that the
/// person chose `way_out`. `note` is shown under the explanation, for saying why the dialog is
/// back. `choose` shows the dialog and says which button was chosen.
fn ask_for_key(
    mtm: MainThreadMarker,
    provider: Provider,
    mut note: String,
    way_out: &str,
    choose: impl Fn(&NSAlert) -> isize,
) -> Option<ApiKey> {
    let company = provider.name();
    loop {
        let text = format!(
            "OpenSkyDrive talks to {company}'s model with your own API key. Paste it below. It is kept in your Mac's keychain and sent only to {company}.{note}"
        );
        let title = format!("Add your {company} API key");
        let dialog = alert(mtm, &title, &text, &["Save", "Get a Key…", way_out]);
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(320.0, 24.0));
        let field = NSSecureTextField::initWithFrame(NSSecureTextField::alloc(mtm), frame);
        field.setPlaceholderString(Some(&NSString::from_str(&format!("{}…", provider.key_start()))));
        dialog.setAccessoryView(Some(&field));
        dialog.window().setInitialFirstResponder(Some(&field));
        match choose(&dialog) {
            0 => match accept_key(provider, &field.stringValue().to_string()) {
                Ok(key) => return Some(key),
                Err(problem) => note = format!("\n\n{problem}"),
            },
            1 => open_address(provider.keys_page()),
            _ => return None,
        }
    }
}

/// Asks for the API key while a session goes on, and stores it. `None` means that the person
/// thought better of it.
pub(crate) fn ask_for_key_in_session(mtm: MainThreadMarker, provider: Provider) -> Option<ApiKey> {
    let app = NSApplication::sharedApplication(mtm);
    install_edit_menu(mtm, &app);
    let key = ask_for_key(mtm, provider, String::new(), "Cancel", |dialog| choice_in_front(mtm, dialog));
    // A Command-Q pressed for another app must not end the session.
    app.setMainMenu(None);
    key
}

/// Has the person choose who answers, until one of them can. Returns the model that then does,
/// or `None` when they quit. `note` says why they are asked, and `needs_new_key` that a key that
/// is there already is not enough.
fn ask_who_answers(
    mtm: MainThreadMarker,
    accounts: &Accounts,
    mut note: String,
    needs_new_key: bool,
) -> Option<String> {
    loop {
        let text = format!("{BRAINS_TEXT}{note}");
        let buttons = ["Continue with ChatGPT", "Use a Claude Key…", "Use an OpenAI Key…", "Quit"];
        note.clear();
        match choice(&alert(mtm, "Who should answer you?", &text, &buttons)) {
            0 => match sign_in(mtm, accounts.chatgpt()) {
                Ok(()) => return Some(brains::first_of_plan(&accounts.chatgpt().models())),
                Err(SignInError::GivenUp) => {}
                Err(error) => note = format!("\n\n{}", sentence(&error.to_string())),
            },
            chosen @ (1 | 2) => {
                let (model, provider) = if chosen == 1 {
                    (brains::CLAUDE, Provider::Anthropic)
                } else {
                    (brains::OF_KEY[0].0, Provider::OpenAi)
                };
                let obstacle = if needs_new_key { Some(String::new()) } else { obstacle(accounts, model) };
                if let Some(reason) = obstacle {
                    let Some(key) = ask_for_key(mtm, provider, reason, "Back", choice) else { continue };
                    accounts.use_key(provider, key);
                }
                return Some(model.to_owned());
            }
            _ => return None,
        }
    }
}

/// Has the person sign in to ChatGPT with their browser, unless they are. Shows that this is
/// waited for, and lets them give it up.
fn sign_in(mtm: MainThreadMarker, account: &Account) -> Result<(), SignInError> {
    if account.is_signed_in() {
        return Ok(());
    }
    let is_waiting = Arc::new(AtomicBool::new(true));
    let (done, outcome) = mpsc::channel();
    let (account, is_wanted) = (account.clone(), Arc::clone(&is_waiting));
    std::thread::spawn(move || {
        let open = |address: &str| {
            let address = address.to_owned();
            DispatchQueue::main().exec_async(move || open_address(&address));
        };
        // Whoever waits for this does so until it is said.
        let _ = done.send(account.sign_in(open, || is_wanted.load(Ordering::SeqCst)));
        DispatchQueue::main().exec_async(move || {
            if is_wanted.load(Ordering::SeqCst) {
                close_dialog();
            }
        });
    });
    choice(&alert(mtm, "Waiting for your browser", WAITING_TEXT, &["Cancel"]));
    is_waiting.store(false, Ordering::SeqCst);
    outcome.recv().unwrap_or(Err(SignInError::GivenUp))
}

/// Closes the dialog that is open, as if none of its buttons had been chosen.
fn close_dialog() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    app.stopModalWithCode(NSModalResponseStop);
    // The dialog looks up only when something happens.
    let event =
        NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
            NSEventType::ApplicationDefined,
            NSPoint::ZERO,
            NSEventModifierFlags::empty(),
            0.0,
            0,
            None,
            0,
            0,
            0,
        );
    if let Some(event) = event {
        app.postEvent_atStart(&event, true);
    }
}

/// What stands in the way of `model` answering, for the person; empty when it is only that
/// nothing was set up yet. `None` when nothing does, as far as can be told without asking it.
fn obstacle(accounts: &Accounts, model: &str) -> Option<String> {
    let Some(provider) = Kind::of(model).key_provider() else {
        return (!accounts.chatgpt().is_signed_in()).then(String::new);
    };
    let Ok(key) = accounts.key(provider) else { return Some(String::new()) };
    let is_refused = |key: &ApiKey| key_check::check(provider, key) == KeyCheck::Refused;
    // A stored key the service now refuses would end the session without a word.
    if !is_refused(&key) {
        return None;
    }
    // The `.env` file comes first, but a key pasted into the app since can be the newer one.
    match key_store::load(provider).map(|text| ApiKey::new(&text)).filter(|pasted| !is_refused(pasted)) {
        Some(pasted) => {
            accounts.use_key(provider, pasted);
            None
        }
        None => Some(format!("\n\n{}", key_refused(provider))),
    }
}

/// Said when the service refuses a key.
fn key_refused(provider: Provider) -> String {
    format!(
        "{} refused that key. Check that it is copied whole and has not been revoked, then paste it again.",
        provider.name()
    )
}

/// Checks pasted text with the service and stores it as the app's key.
fn accept_key(provider: Provider, text: &str) -> Result<ApiKey, String> {
    let text = clean_api_key(provider, text).map_err(KeyProblem::message)?;
    let key = ApiKey::new(&text);
    match key_check::check(provider, &key) {
        KeyCheck::Refused => return Err(key_refused(provider)),
        // No answer is not a refusal: the key is kept, and a session will tell.
        KeyCheck::Unknown(reason) => tracing::warn!(reason, "the key could not be checked"),
        KeyCheck::Accepted => {}
    }
    key_store::store(provider, &text)
        .map_err(|error| format!("The keychain refused to store the key: {error}"))?;
    Ok(key)
}

/// The arguments for the copy started after a permission was granted: the ones this copy was given,
/// so the start options are kept, marked as coming back from setup. A request to choose who answers or to ask
/// for the key again is dropped: that was just done. Global options before `open`, such as the
/// ones `scripts/osd` adds, are kept with it.
pub fn reopen_arguments(given: &[String]) -> Vec<String> {
    opening_arguments(given, "--after-setup")
}

/// The arguments for opening the app again to choose who answers, after a session that was given
/// these.
fn choosing_arguments(given: &[String]) -> Vec<String> {
    opening_arguments(given, "--choose-brain")
}

fn opening_arguments(given: &[String], flag: &str) -> Vec<String> {
    // Finder can pass a process serial number on older systems.
    let is_kept = |argument: &&String| {
        let is_done = ["--ask-for-key", "--choose-brain", "--after-setup", "setup"];
        !is_done.contains(&argument.as_str()) && !argument.starts_with("-psn_")
    };
    let mut arguments: Vec<String> = given.iter().filter(is_kept).cloned().collect();
    if !arguments.iter().any(|argument| argument == "open") {
        arguments.push("open".to_owned());
    }
    arguments.push(flag.to_owned());
    arguments
}

/// Starts a new copy of this app and ends this one. macOS goes on giving a running process the
/// answers about its permissions that it gave before.
fn reopen() -> ! {
    let given: Vec<String> = std::env::args().skip(1).collect();
    open_again(reopen_arguments(&given))
}

/// Starts a new copy of this app with `arguments` and ends this one.
fn open_again(arguments: Vec<String>) -> ! {
    let path = NSBundle::mainBundle().bundlePath().to_string();
    let opened = std::process::Command::new("/usr/bin/open")
        .args(["-n", "-a", &path, "--args"])
        .args(arguments)
        .spawn();
    if let Err(error) = opened {
        tracing::error!(%error, "could not reopen the app");
    }
    std::process::exit(0)
}

fn readiness() -> Readiness {
    Readiness {
        can_control: osd_input::macos::is_accessibility_trusted() && osd_input::macos::can_post_events(),
        can_capture: doctor::can_capture_screen(),
        microphone: doctor::microphone_access(),
    }
}

/// Whether just the `missing` permissions are missing still. macOS goes on giving a running
/// process the answers it gave before, so a new one is asked.
fn is_unchanged(missing: &[Missing]) -> std::io::Result<bool> {
    let asked = std::process::Command::new(std::env::current_exe()?).arg("report-permissions").output()?;
    if !asked.status.success() {
        return Err(std::io::Error::other(asked.status.to_string()));
    }
    Ok(asked.stdout == permissions_report(missing).as_bytes())
}

/// Closes the dialog that is open once other permissions than `missing` are missing, unless the
/// flag it returns is cleared before.
fn close_dialog_on_change(missing: &[Missing]) -> Arc<AtomicBool> {
    let is_open = Arc::new(AtomicBool::new(true));
    let (missing, is_wanted) = (missing.to_vec(), Arc::clone(&is_open));
    std::thread::spawn(move || {
        while is_wanted.load(Ordering::SeqCst) {
            std::thread::sleep(PERMISSIONS_PERIOD);
            match is_unchanged(&missing) {
                Ok(true) => {}
                Ok(false) => {
                    DispatchQueue::main().exec_async(move || {
                        if is_wanted.load(Ordering::SeqCst) {
                            close_dialog();
                        }
                    });
                    return;
                }
                Err(error) => {
                    tracing::warn!(%error, "the permissions could not be watched");
                    return;
                }
            }
        }
    });
    is_open
}

/// Asks for the first missing permission and starts the app anew when it is granted, which then
/// asks for the next one. `true` means that none is missing, `false` that the person quit.
/// `is_under_way` says that the person has come here from the permission before.
fn ask_for_permissions(mtm: MainThreadMarker, is_under_way: bool) -> bool {
    let missing = readiness().missing_permissions();
    let Some((&first, later)) = missing.split_first() else { return true };
    if first == Missing::ScreenRecording {
        // Adds the app to the list. For Accessibility the check alone does that.
        doctor::request_screen_recording();
    }
    if is_under_way {
        open_address(first.settings_url());
    }
    let mut is_still_off = false;
    loop {
        let dialog = alert(
            mtm,
            &permission_title(first, is_still_off),
            &permission_text(first, later),
            &["Open System Settings", "Check Again", "Quit"],
        );
        let is_open = close_dialog_on_change(&missing);
        let chosen = choice(&dialog);
        is_open.store(false, Ordering::SeqCst);
        match chosen {
            0 => open_address(first.settings_url()),
            1 if is_unchanged(&missing).unwrap_or(false) => {
                is_still_off = true;
                open_address(first.settings_url());
            }
            2 => return false,
            _ => reopen(),
        }
    }
}

/// Sets up what is missing, then runs a session until the person quits.
///
/// The app comes to the front only while it has something to ask. When everything is in
/// place it stays behind the app the person is using, which is where the session will act.
///
/// # Errors
/// Returns an error when the app is not on the main thread. A session that cannot start is
/// shown to the person in a dialog and is not an error here.
pub fn launch(options: OpenOptions, env_file: Option<&Path>) -> anyhow::Result<()> {
    let mtm = MainThreadMarker::new().context("the app must be started on the main thread")?;
    let app = NSApplication::sharedApplication(mtm);
    let mut start = options.start.with_chosen_model();
    let accounts = Arc::new(Accounts::new(&start, env_file));
    let mut has_asked = options.after_setup;

    let obstacle = if options.ask_for_key || options.choose_brain {
        Some(String::new())
    } else {
        obstacle(&accounts, start.model())
    };
    if let Some(note) = obstacle {
        has_asked = true;
        come_forward(mtm, &app);
        if start.kind() == Kind::Realtime {
            let Some(key) = ask_for_key(mtm, Provider::OpenAi, note, "Quit", choice) else {
                return Ok(());
            };
            accounts.use_key(Provider::OpenAi, key);
        } else {
            let Some(model) = ask_who_answers(mtm, &accounts, note, options.ask_for_key) else {
                return Ok(());
            };
            if let Err(error) = brains::save(&model) {
                tracing::warn!(%error, "the choice of the model could not be saved");
            }
            start.model = Some(model);
        }
    }
    if !readiness().missing_permissions().is_empty() {
        has_asked = true;
        come_forward(mtm, &app);
        if !ask_for_permissions(mtm, options.after_setup) {
            return Ok(());
        }
    }
    if has_asked {
        come_forward(mtm, &app);
        alert(mtm, "OpenSkyDrive is ready", READY_TEXT, &["Start"]).runModal();
    }
    step_back(&app);

    crate::live::show_failures_with(show_session_failure);
    if let Err(error) = crate::live::run(start, accounts) {
        tracing::error!(error = format!("{error:#}"), "the session could not start");
        come_forward(mtm, &app);
        alert(mtm, "OpenSkyDrive could not start", &format!("{error:#}"), &["Quit"]).runModal();
    }
    Ok(())
}

/// What the person reads when a running session ends with a failure.
pub fn failure_text(reason: &str, is_plan_used_up: bool) -> String {
    let advice = if is_plan_used_up {
        "Allow OpenSkyDrive more of your plan, wait until it is renewed, or choose another model."
    } else {
        "Check the internet connection and whether the chosen model may be used, then open OpenSkyDrive again."
    };
    let reason = reason.trim_end_matches('.');
    format!("The session ended: {reason}.\n\n{advice} The log is in ~/Library/Logs/OpenSkyDrive.")
}

/// Has a separate copy of this app show why the session ended. The failing process then
/// ends at once, as it would from a terminal, so nothing keeps listening or acting behind
/// the dialog. The reason goes as an argument: no shell is involved.
fn show_session_failure(failed: &Failed) {
    let started = std::env::current_exe().and_then(|app| {
        let mut dialog = std::process::Command::new(app);
        dialog.args(["failure-dialog", &failed.reason]);
        if failed.is_plan_used_up {
            dialog.arg("--is-plan-used-up");
        }
        dialog.arg("--").args(std::env::args().skip(1)).spawn()
    });
    if let Err(error) = started {
        tracing::error!(%error, "could not show why the session ended");
    }
}

/// Shows why a session ended, until the person clicks Quit or goes on to choose who answers.
/// Run by the copy that [`show_session_failure`] starts, with the arguments of the session.
///
/// # Errors
/// Returns an error when not on the main thread.
pub fn show_failure_dialog(reason: &str, is_plan_used_up: bool, session: &[String]) -> anyhow::Result<()> {
    let mtm = MainThreadMarker::new().context("the dialog must be shown on the main thread")?;
    let app = NSApplication::sharedApplication(mtm);
    come_forward(mtm, &app);
    let buttons: &[_] =
        if is_plan_used_up { &[MANAGE_USAGE, CHOOSE_BRAIN, "Quit"] } else { &["Quit", CHOOSE_BRAIN] };
    let dialog = alert(mtm, "OpenSkyDrive stopped", &failure_text(reason, is_plan_used_up), buttons);
    let chosen = usize::try_from(choice(&dialog)).ok().and_then(|index| buttons.get(index));
    match chosen.copied() {
        Some(MANAGE_USAGE) => open_address(USAGE_PAGE),
        Some(CHOOSE_BRAIN) => open_again(choosing_arguments(session)),
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(arguments: &[&str]) -> Vec<String> {
        arguments.iter().map(|argument| (*argument).to_owned()).collect()
    }

    #[test]
    fn reopen_keeps_the_start_options() {
        let given =
            strings(&["open", "--keychain-service", "com.example.key", "--voice", "cedar", "--no-cursor"]);
        assert_eq!(
            reopen_arguments(&given),
            strings(&[
                "open",
                "--keychain-service",
                "com.example.key",
                "--voice",
                "cedar",
                "--no-cursor",
                "--after-setup"
            ])
        );
    }

    #[test]
    fn reopen_from_a_bare_launch_or_setup_opens_with_defaults() {
        assert_eq!(reopen_arguments(&[]), strings(&["open", "--after-setup"]));
        assert_eq!(reopen_arguments(&strings(&["setup"])), strings(&["open", "--after-setup"]));
        assert_eq!(reopen_arguments(&strings(&["-psn_0_12345"])), strings(&["open", "--after-setup"]));
        let from_script = strings(&["--env-file", "/project/.env"]);
        let reopened = strings(&["--env-file", "/project/.env", "open", "--after-setup"]);
        assert_eq!(reopen_arguments(&from_script), reopened, "the key in the file is found again");
        assert_eq!(reopen_arguments(&[from_script, strings(&["setup"])].concat()), reopened);
    }

    #[test]
    fn reopen_keeps_the_options_scripts_osd_puts_before_open() {
        let given = strings(&["--working-dir", "/p", "--launch-id", "abc", "open", "--voice", "cedar"]);
        assert_eq!(
            reopen_arguments(&given),
            strings(&[
                "--working-dir",
                "/p",
                "--launch-id",
                "abc",
                "open",
                "--voice",
                "cedar",
                "--after-setup"
            ])
        );
    }

    #[test]
    fn reopen_marks_once_and_does_not_ask_again() {
        let given = strings(&["open", "--ask-for-key", "--choose-brain", "--after-setup", "--model", "m"]);
        assert_eq!(reopen_arguments(&given), strings(&["open", "--model", "m", "--after-setup"]));
    }

    #[test]
    fn choosing_who_answers_opens_the_app_with_the_options_of_the_session() {
        let given = strings(&["--env-file", "/project/.env", "open", "--after-setup", "--voice", "M1"]);
        let choosing = strings(&["--env-file", "/project/.env", "open", "--voice", "M1", "--choose-brain"]);
        assert_eq!(choosing_arguments(&given), choosing);
        assert_eq!(choosing_arguments(&[]), strings(&["open", "--choose-brain"]));
    }

    #[test]
    fn the_failure_text_names_the_reason_and_the_log() {
        let text = failure_text("the service closed the connection", false);
        assert!(text.contains("the service closed the connection."));
        assert!(text.contains("Logs/OpenSkyDrive"));
        assert!(failure_text("the plan is used up", true).contains("more of your plan"));
    }

    const READY: Readiness =
        Readiness { can_control: true, can_capture: true, microphone: MicrophoneAccess::Granted };

    #[test]
    fn nothing_is_missing_when_everything_is_granted() {
        assert!(READY.missing_permissions().is_empty());
    }

    #[test]
    fn a_microphone_not_asked_yet_is_not_missing() {
        let state = Readiness { microphone: MicrophoneAccess::NotAsked, ..READY };
        assert!(state.missing_permissions().is_empty());
    }

    #[test]
    fn missing_permissions_come_in_the_order_they_are_asked_for() {
        let state =
            Readiness { can_control: false, can_capture: false, microphone: MicrophoneAccess::Denied };
        assert_eq!(
            state.missing_permissions(),
            [Missing::Accessibility, Missing::ScreenRecording, Missing::Microphone]
        );
    }

    #[test]
    fn a_key_is_trimmed_and_accepted() {
        let key = "sk-test-1234567890abcdefghij";
        assert_eq!(clean_api_key(Provider::OpenAi, &format!("  {key}\n")), Ok(key.to_owned()));
    }

    #[test]
    fn the_key_has_to_be_from_the_company_whose_model_was_chosen() {
        let (claude, other) = ("sk-ant-test-1234567890abcdefghij", "sk-test-1234567890abcdefghij");
        assert_eq!(clean_api_key(Provider::Anthropic, claude), Ok(claude.to_owned()));
        let problem = KeyProblem::WrongStart(Provider::Anthropic);
        assert_eq!(clean_api_key(Provider::Anthropic, other), Err(problem));
        assert!(problem.message().starts_with("Anthropic keys start with sk-ant-."));
    }

    #[test]
    fn text_that_cannot_be_a_key_is_refused_with_the_reason() {
        assert_eq!(clean_api_key(Provider::OpenAi, "   "), Err(KeyProblem::Empty));
        assert_eq!(
            clean_api_key(Provider::OpenAi, "sk-test 1234567890abcdefghij"),
            Err(KeyProblem::BadCharacters)
        );
        assert_eq!(
            clean_api_key(Provider::OpenAi, "sk-test-1234567890abcdéfghij"),
            Err(KeyProblem::BadCharacters)
        );
        assert_eq!(
            clean_api_key(Provider::OpenAi, "pk-test-1234567890abcdefghij"),
            Err(KeyProblem::WrongStart(Provider::OpenAi))
        );
        assert_eq!(clean_api_key(Provider::OpenAi, "sk-short"), Err(KeyProblem::BadLength));
        assert_eq!(
            clean_api_key(Provider::OpenAi, &format!("sk-{}", "a".repeat(600))),
            Err(KeyProblem::BadLength)
        );
    }

    #[test]
    fn a_permission_is_asked_for_by_its_name_and_told_apart_when_it_is_still_off() {
        assert_eq!(permission_title(Missing::Microphone, false), "Turn on Microphone");
        assert_eq!(permission_title(Missing::ScreenRecording, true), "Screen Recording is still off");
    }

    #[test]
    fn the_text_says_where_the_switch_is_and_what_is_asked_for_later() {
        let text = permission_text(Missing::Accessibility, &[Missing::ScreenRecording, Missing::Microphone]);
        let list = doctor::accessibility_list_name();
        assert!(text.contains(&format!("turn on OpenSkyDrive under Privacy & Security > {list}.")));
        assert!(text.ends_with("After that: Screen Recording, Microphone."));
        let text = permission_text(Missing::ScreenRecording, &[]);
        assert!(
            text.contains("in the upper list under Privacy & Security > Screen & System Audio Recording.")
        );
        assert!(text.ends_with("goes on by itself."));
    }

    #[test]
    fn the_report_changes_with_every_permission_that_is_granted() {
        let all = [Missing::Accessibility, Missing::ScreenRecording, Missing::Microphone];
        assert!(permissions_report(&all).ends_with("\nScreen Recording\nMicrophone\n"));
        assert_eq!(permissions_report(&all[1..2]), "Screen Recording\n");
        assert_eq!(permissions_report(&[]), "");
    }

    #[test]
    fn key_length_is_accepted_from_20_to_512_bytes_and_refused_outside() {
        let key_of = |length: usize| format!("sk-{}", "a".repeat(length - 3));
        assert_eq!(clean_api_key(Provider::OpenAi, &key_of(19)), Err(KeyProblem::BadLength));
        assert_eq!(clean_api_key(Provider::OpenAi, &key_of(20)), Ok(key_of(20)));
        assert_eq!(clean_api_key(Provider::OpenAi, &key_of(512)), Ok(key_of(512)));
        assert_eq!(clean_api_key(Provider::OpenAi, &key_of(513)), Err(KeyProblem::BadLength));
    }

    #[test]
    fn a_key_that_is_only_the_prefix_is_too_short() {
        assert_eq!(clean_api_key(Provider::OpenAi, "sk-"), Err(KeyProblem::BadLength));
    }

    #[test]
    fn tabs_and_line_breaks_inside_a_key_are_refused_but_around_it_are_trimmed() {
        assert_eq!(
            clean_api_key(Provider::OpenAi, "sk-test-1234567\n890abcdefghij"),
            Err(KeyProblem::BadCharacters)
        );
        assert_eq!(
            clean_api_key(Provider::OpenAi, "sk-test-1234567\t890abcdefghij"),
            Err(KeyProblem::BadCharacters)
        );
        assert_eq!(
            clean_api_key(Provider::OpenAi, "sk-test-1234567\r\n890abcdefghij"),
            Err(KeyProblem::BadCharacters)
        );
        let key = "sk-test-1234567890abcdefghij";
        assert_eq!(clean_api_key(Provider::OpenAi, &format!("\t\r\n {key} \t\r\n")), Ok(key.to_owned()));
    }

    #[test]
    fn characters_are_checked_before_the_prefix_and_the_length() {
        assert_eq!(clean_api_key(Provider::OpenAi, "é"), Err(KeyProblem::BadCharacters));
        assert_eq!(clean_api_key(Provider::OpenAi, "pk test"), Err(KeyProblem::BadCharacters));
        assert_eq!(clean_api_key(Provider::OpenAi, "sk-é"), Err(KeyProblem::BadCharacters));
        assert_eq!(
            clean_api_key(Provider::OpenAi, "SK-test-1234567890abcdefghij"),
            Err(KeyProblem::WrongStart(Provider::OpenAi))
        );
    }

    #[test]
    fn every_key_problem_has_a_message_ending_in_a_period() {
        for problem in [
            KeyProblem::Empty,
            KeyProblem::BadCharacters,
            KeyProblem::WrongStart(Provider::OpenAi),
            KeyProblem::BadLength,
        ] {
            let message = problem.message();
            assert!(!message.is_empty(), "{problem:?}");
            assert!(message.ends_with('.'), "{problem:?}");
        }
    }

    #[test]
    fn each_denied_permission_alone_is_reported_alone() {
        let only = |can_control, can_capture, microphone| {
            Readiness { can_control, can_capture, microphone }.missing_permissions()
        };
        assert_eq!(only(false, true, MicrophoneAccess::Granted), [Missing::Accessibility]);
        assert_eq!(only(true, false, MicrophoneAccess::Granted), [Missing::ScreenRecording]);
        assert_eq!(only(true, true, MicrophoneAccess::Denied), [Missing::Microphone]);
    }

    #[test]
    fn every_permission_opens_its_own_list() {
        for item in [Missing::Accessibility, Missing::ScreenRecording, Missing::Microphone] {
            assert!(item.settings_url().starts_with("x-apple.systempreferences:"), "{item:?}");
            assert!(permission_text(item, &[]).contains(&item.place()), "{item:?}");
        }
    }
}
