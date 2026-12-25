//! The `settings-demo` subcommand: shows the settings window with made-up choices, without a
//! session. Nothing that is chosen in it is kept.

use crate::brains::{CLAUDE, CLAUDE_TITLE, OF_KEY};
use crate::settings_window;
use crate::status_item::{
    Actions, BrainActions, BrainsShown, MemoryActions, ModelShown, PhoneActions, PlanShown, TaskShown,
    VoiceActions,
};
use anyhow::Context;
use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSBitmapImageFileType, NSView};
use objc2_foundation::{NSDictionary, NSTimer};
use osd_engine::local::Language;
use osd_engine::manner::Manner;
use osd_engine::tutor_mode::TutorMode;
use std::cell::Cell;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

/// How long the window has to be drawn before its picture is taken.
const DRAWING_SECONDS: f64 = 1.5;

/// Shows the window until the app is closed. With `snapshot`, draws it to that PNG file instead,
/// and exits.
///
/// # Errors
/// Returns an error when not on the main thread.
pub fn run(snapshot: Option<PathBuf>) -> anyhow::Result<()> {
    let mtm = MainThreadMarker::new().context("the settings must be started on the main thread")?;
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    settings_window::install(mtm, Rc::new(made_up_actions()));
    settings_window::show();
    let _timer = snapshot.map(|path| exit_with_picture(mtm, path));
    app.run();
    Ok(())
}

fn exit_with_picture(mtm: MainThreadMarker, path: PathBuf) -> Retained<NSTimer> {
    let block = RcBlock::new(move |_: NonNull<NSTimer>| {
        let window = NSApplication::sharedApplication(mtm).windows().firstObject();
        // The frame around the content holds the title bar.
        let content = window.and_then(|window| window.contentView());
        // SAFETY: read on the main thread, and kept alive by the returned `Retained`.
        let frame = content.and_then(|view| unsafe { view.superview() });
        let picture = frame.and_then(|frame| png_of(&frame));
        let is_written = picture.is_some_and(|picture| std::fs::write(&path, picture).is_ok());
        std::process::exit(i32::from(!is_written));
    });
    // SAFETY: called on the main thread, whose run loop then calls the block there, once.
    unsafe { NSTimer::scheduledTimerWithTimeInterval_repeats_block(DRAWING_SECONDS, false, &block) }
}

fn png_of(view: &NSView) -> Option<Vec<u8>> {
    let bitmap = view.bitmapImageRepForCachingDisplayInRect(view.bounds())?;
    view.cacheDisplayInRect_toBitmapImageRep(view.bounds(), &bitmap);
    // SAFETY: no properties are given, so none can have the wrong type.
    let png = unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }?;
    Some(png.to_vec())
}

fn made_up_actions() -> Actions {
    let model = |name: &str, title: &str| ModelShown { name: name.to_owned(), title: title.to_owned() };
    Actions {
        on_settings: Box::new(|| {}),
        voice: Some(VoiceActions {
            manner: Box::new(|| Manner { chosen: None, spoken: Language::Russian, voice: "F1".to_owned() }),
            on_voice: Box::new(|voice| eprintln!("voice {voice}")),
            on_language: Box::new(|language| eprintln!("language {language:?}")),
            on_sample: Box::new(|| eprintln!("sample")),
        }),
        names: Box::new(|| "Aurora\nNightingale API\n".to_owned()),
        on_names: Box::new(|names| eprintln!("names {names:?}")),
        is_cursor_shown: Cell::new(false),
        on_cursor_shown: Box::new(|is_shown| eprintln!("cursor {is_shown}")),
        is_reply_spoken: Box::new(|| true),
        on_reply_spoken: Box::new(|is_spoken| eprintln!("spoken {is_spoken}")),
        can_speak: true,
        tutor_mode: Box::new(TutorMode::default),
        on_tutor_mode: Box::new(|mode| eprintln!("lessons {mode:?}")),
        can_tutor: true,
        asks_first: Box::new(|| true),
        on_asks_first: Box::new(|is_on| eprintln!("asks first {is_on}")),
        brains: Some(BrainActions {
            shown: Box::new(move || BrainsShown {
                claude: vec![model(CLAUDE, CLAUDE_TITLE)],
                openai: OF_KEY.map(|(name, title)| model(name, title)).to_vec(),
                plan: PlanShown::SignedOut,
                answering: CLAUDE.to_owned(),
            }),
            on_choose: Box::new(|name| eprintln!("model {name}")),
            on_sign_in: Box::new(|| eprintln!("sign in")),
            on_cancel_sign_in: Box::new(|| {}),
            on_sign_out: Box::new(|| {}),
        }),
        memory: Some(MemoryActions {
            is_on: Box::new(|| true),
            on_switch: Box::new(|is_on| eprintln!("memory {is_on}")),
            on_show: Box::new(|| eprintln!("show memory")),
            on_forget: Box::new(|| eprintln!("forget")),
        }),
        phone: PhoneActions {
            is_on: Box::new(|| false),
            on_switch: Box::new(|is_on| eprintln!("phone {is_on}")),
            on_show_link: Box::new(|| {}),
            on_new_link: Box::new(|| {}),
        },
        on_stop: Box::new(|| {}),
        on_quit: Rc::new(|| std::process::exit(0)),
        on_task_toggle: Box::new(|_| {}),
        task_shown_at_open: Cell::new(TaskShown::None),
        on_task_stop: Box::new(|| {}),
        on_menu_shown: Box::new(|_| {}),
        task_line: Box::new(|| None),
        task_shown: Box::new(|| TaskShown::None),
        newer_version: Arc::new(OnceLock::new()),
        cost: Box::new(|| "$0.042".to_owned()),
    }
}
