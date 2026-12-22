//! The dialogs behind the menu's "Memory": what the assistant remembers, and forgetting it.

use crate::setup::{alert, choice_in_front};
use objc2::MainThreadMarker;
use objc2_app_kit::NSTextView;
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

const SHOWN_TEXT: &str = "Say \"remember that...\" or \"forget that...\" to change what it knows. Everything you asked for and opened is in a journal behind this, kept for half a year.";
const FORGET_TEXT: &str = "What it knows about you, what was done and the whole journal are erased, and the conversation begins anew. This cannot be undone. The logs of sessions in ~/Library/Logs/OpenSkyDrive stay.";
/// The button of [`FORGET_TEXT`] that goes ahead. Return and Escape choose the other one.
const FORGET_BUTTON: isize = 1;
const TEXT_SIZE: NSSize = NSSize::new(560.0, 380.0);

/// Shows what is remembered until the person closes it.
pub fn show(mtm: MainThreadMarker, text: &str) {
    let dialog = alert(mtm, "What OpenSkyDrive remembers", SHOWN_TEXT, &["Done"]);
    let scroll = NSTextView::scrollableTextView(mtm);
    scroll.setFrame(NSRect::new(NSPoint::ZERO, TEXT_SIZE));
    if let Some(view) = scroll.documentView().and_then(|view| view.downcast::<NSTextView>().ok()) {
        view.setString(&NSString::from_str(if text.is_empty() { "Nothing yet." } else { text }));
        view.setEditable(false);
    }
    dialog.setAccessoryView(Some(&scroll));
    choice_in_front(mtm, &dialog);
}

/// Asks the person whether everything should be forgotten.
pub fn should_forget(mtm: MainThreadMarker) -> bool {
    let dialog = alert(mtm, "Forget everything?", FORGET_TEXT, &["Cancel", "Forget Everything"]);
    if let Some(button) = dialog.buttons().iter().nth(FORGET_BUTTON.unsigned_abs()) {
        button.setHasDestructiveAction(true);
    }
    choice_in_front(mtm, &dialog) == FORGET_BUTTON
}
