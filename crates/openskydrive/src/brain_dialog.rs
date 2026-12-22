//! The dialogs behind the menu's "Brain": using a ChatGPT plan, and what is in the way of it.

use crate::brains::CLAUDE_TITLE;
use crate::setup::{alert, choice_in_front, open_address};
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use objc2_foundation::NSTimer;
use osd_engine::chatgpt::USAGE_PAGE;
use osd_engine::local::Failure;
use std::cell::Cell;
use std::ptr::NonNull;

/// The button that opens the page on which the person sees and caps the use of their plan.
pub const MANAGE_USAGE: &str = "Manage Usage…";
const IN_USE_TEXT: &str = "GPT answers as a part of your plan and within its limits. ChatGPT's settings show how much OpenSkyDrive has used, and let you cap it.";
const USED_UP_TEXT: &str = "It may be only the part of it that OpenSkyDrive is allowed to use: ChatGPT's settings show that, and let you allow more. Claude answers with your own Anthropic API key instead, and each answer costs a little.";
/// The button of [`USED_UP_TEXT`] that has Claude answer.
const LEAVE_PLAN_BUTTON: isize = 1;

/// Shows a dialog from another thread, or later on this one.
pub fn show_soon(show: impl FnOnce(MainThreadMarker) + Send + 'static) {
    DispatchQueue::main().exec_async(move || {
        let show = Cell::new(Some(show));
        // The queue stands still until a block on it ends, and the overlay needs it while the
        // dialog is open. A timer is not on it.
        let block = RcBlock::new(move |_: NonNull<NSTimer>| {
            if let (Some(show), Some(mtm)) = (show.take(), MainThreadMarker::new()) {
                show(mtm);
            }
        });
        // SAFETY: called on the main thread, whose run loop then calls the block there, once.
        unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(0.0, false, &block) };
    });
}

/// Said once the person has signed in and a model of their plan answers.
pub fn show_plan_in_use(mtm: MainThreadMarker) {
    let dialog = alert(mtm, "You're using your ChatGPT plan", IN_USE_TEXT, &["Got it", MANAGE_USAGE]);
    if choice_in_front(mtm, &dialog) == 1 {
        open_address(USAGE_PAGE);
    }
}

/// Says that the person's plan is used up. True when they want to go on with Claude.
pub fn should_leave_plan(mtm: MainThreadMarker) -> bool {
    let instead = format!("Use {CLAUDE_TITLE}");
    let dialog =
        alert(mtm, "Your ChatGPT plan is used up for now", USED_UP_TEXT, &[MANAGE_USAGE, &instead, "OK"]);
    match choice_in_front(mtm, &dialog) {
        0 => {
            open_address(USAGE_PAGE);
            false
        }
        choice => choice == LEAVE_PLAN_BUTTON,
    }
}

/// Says why nobody is signed in.
pub fn show_sign_in_failure(mtm: MainThreadMarker, reason: &str) {
    choice_in_front(mtm, &alert(mtm, "You are not signed in to ChatGPT", &sentence(reason), &["OK"]));
}

/// Says why the model called `title` cannot answer, so that the one called `answering` goes on.
pub fn show_not_switched(mtm: MainThreadMarker, title: &str, failure: &Failure, answering: &str) {
    let text = format!("{}\n\n{answering} goes on answering.", sentence(&failure.to_string()));
    let title = format!("{title} cannot answer now");
    if *failure == Failure::PlanUsedUp {
        if choice_in_front(mtm, &alert(mtm, &title, &text, &[MANAGE_USAGE, "OK"])) == 0 {
            open_address(USAGE_PAGE);
        }
    } else {
        choice_in_front(mtm, &alert(mtm, &title, &text, &["OK"]));
    }
}

/// `reason` as a sentence: with a capital letter and a full stop.
pub fn sentence(reason: &str) -> String {
    let mut characters = reason.trim_end_matches('.').chars();
    let first = characters.next().map(char::to_uppercase).into_iter().flatten();
    first.chain(characters).chain(['.']).collect()
}

#[cfg(test)]
mod tests {
    use super::sentence;

    #[test]
    fn a_reason_is_shown_as_a_sentence() {
        assert_eq!(sentence("the plan is used up"), "The plan is used up.");
        assert_eq!(sentence("The API key was not accepted."), "The API key was not accepted.");
    }
}
