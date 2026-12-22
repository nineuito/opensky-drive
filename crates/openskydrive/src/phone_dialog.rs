//! The dialogs behind the menu's "Phone Remote": the link that opens this Mac on the phone, what
//! is in the way of it, and making a new one.

use crate::setup::{alert, choice_in_front};
use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSColor, NSImage, NSImageView, NSPasteboard, NSPasteboardTypeString, NSRectFill};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, ns_string};
use osd_remote::{QrCode, qr_code};

const LINK_TEXT: &str = "Point the phone's camera at the code, or open the link there. The phone needs Tailscale, signed in to the same account as this Mac.\n\nWhoever has the link and is in your Tailscale network can see and use this Mac: keep it to yourself. While you use it from the phone, the microphone here is off until a key is pressed or the mouse is clicked here.";
/// The button of [`LINK_TEXT`] that copies the link.
const COPY_BUTTON: isize = 1;
const RETRY_TEXT: &str = "While Phone Remote is on, it is tried again every half a minute.";
const RENEW_TEXT: &str =
    "The link you have now stops working on every phone it was opened on. Open the new one there.";
/// The button of [`RENEW_TEXT`] that goes ahead. Return and Escape choose the other one.
const RENEW_BUTTON: isize = 1;
/// How large a module of the code is drawn, in points.
const MODULE: f64 = 4.0;
/// The empty margin a camera needs around the code, in modules.
const MARGIN: usize = 4;

/// Shows the link, as a code for the phone's camera and to be copied.
pub fn show_link(mtm: MainThreadMarker, link: &str) {
    let dialog = alert(mtm, "Use this Mac from your phone", LINK_TEXT, &["Done", "Copy Link"]);
    if let Some(code) = qr_code(link) {
        dialog.setAccessoryView(Some(&code_view(mtm, code)));
    }
    if choice_in_front(mtm, &dialog) == COPY_BUTTON {
        let pasteboard = NSPasteboard::generalPasteboard();
        pasteboard.clearContents();
        // SAFETY: a constant string owned by AppKit for the life of the process.
        pasteboard.setString_forType(&NSString::from_str(link), unsafe { NSPasteboardTypeString });
    }
}

/// Says why the phone cannot reach this Mac, although it is let in.
pub fn show_trouble(mtm: MainThreadMarker, reason: &str) {
    let text = format!("{reason}\n\n{RETRY_TEXT}");
    choice_in_front(mtm, &alert(mtm, "The phone cannot reach this Mac yet", &text, &["OK"]));
}

/// Says why the phone cannot be let in.
pub fn show_failure(mtm: MainThreadMarker, reason: &str) {
    choice_in_front(mtm, &alert(mtm, "Phone Remote could not be turned on", reason, &["OK"]));
}

/// Asks the person whether the link should be replaced.
pub fn should_renew(mtm: MainThreadMarker) -> bool {
    let dialog = alert(mtm, "Make a new link?", RENEW_TEXT, &["Cancel", "Make New Link"]);
    choice_in_front(mtm, &dialog) == RENEW_BUTTON
}

/// A dialog gives a view the size it comes with.
fn code_view(mtm: MainThreadMarker, code: QrCode) -> Retained<NSImageView> {
    let image = picture(code);
    let view = NSImageView::imageViewWithImage(&image, mtm);
    view.setFrame(NSRect::new(NSPoint::ZERO, image.size()));
    view
}

fn picture(code: QrCode) -> Retained<NSImage> {
    let side = (code.size + 2 * MARGIN) as f64 * MODULE;
    let draw = RcBlock::new(move |whole: NSRect| {
        NSColor::whiteColor().setFill();
        NSRectFill(whole);
        NSColor::blackColor().setFill();
        for (x, y) in dark_modules(&code) {
            let corner = NSPoint::new((x + MARGIN) as f64 * MODULE, (y + MARGIN) as f64 * MODULE);
            NSRectFill(NSRect::new(corner, NSSize::new(MODULE, MODULE)));
        }
        true.into()
    });
    let image = NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(side, side), true, &draw);
    image.setAccessibilityDescription(Some(ns_string!("The link as a QR code")));
    image
}

/// The columns and rows of the dark modules, from the top left.
fn dark_modules(code: &QrCode) -> impl Iterator<Item = (usize, usize)> {
    let is_dark = code.modules.iter().enumerate().filter(|(_, is_dark)| **is_dark);
    is_dark.map(|(index, _)| (index % code.size, index / code.size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_modules_are_given_by_column_and_row() {
        let code = QrCode { size: 3, modules: [0, 1, 0, 0, 0, 1, 1, 0, 0].map(|dark| dark == 1).to_vec() };
        assert_eq!(dark_modules(&code).collect::<Vec<_>>(), [(1, 0), (2, 1), (0, 2)]);
    }
}
