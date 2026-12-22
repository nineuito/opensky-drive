//! The `bar-demo` subcommand: shows the bar at the top of the screen with each thing it can say,
//! without a session. It is the quick way to see what the bar looks like after changing it.

use anyhow::Context;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use osd_overlay::bar::{Line, Shown, TaskLine};
use osd_overlay::{BarActions, Mood, OverlayHandle};
use std::path::PathBuf;
use std::time::Duration;

/// How long each picture stays.
const PICTURE_TIME: Duration = Duration::from_millis(1600);

/// Shows the demo and exits. With `snapshots`, each picture is also drawn to a PNG file there. The
/// bar hangs `offset` points from the middle of the display. With `is_written_in`, it also opens
/// the field, which takes the keyboard.
///
/// # Errors
/// Returns an error when not on the main thread, when there is no screen, or when the folder
/// cannot be made.
pub fn run(snapshots: Option<PathBuf>, offset: f64, is_written_in: bool) -> anyhow::Result<()> {
    if let Some(folder) = &snapshots {
        std::fs::create_dir_all(folder).with_context(|| format!("could not make {}", folder.display()))?;
    }
    let mtm = MainThreadMarker::new().context("the bar must be started on the main thread")?;
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let overlay = osd_overlay::install(mtm, 1.0).context("there is no screen to draw on")?;
    let actions = BarActions {
        on_mute: Box::new(|is_muted| eprintln!("microphone {}", if is_muted { "off" } else { "on" })),
        on_settings: Box::new(|| eprintln!("settings")),
        on_quit: Box::new(|| std::process::exit(0)),
        on_stop: Box::new(|| eprintln!("stop")),
        on_writing: Box::new(|is_writing| eprintln!("writing: {is_writing}")),
        on_written: Box::new(|text| eprintln!("written: {text}")),
        on_touched: Box::new(|| {}),
        on_moved: Box::new(|offset| eprintln!("moved to {offset}")),
    };
    anyhow::ensure!(osd_overlay::install_bar(mtm, offset, actions), "there is no screen for the bar");
    std::thread::spawn(move || {
        play(overlay, snapshots, is_written_in);
        std::process::exit(0);
    });
    app.run();
    Ok(())
}

fn play(overlay: OverlayHandle, snapshots: Option<PathBuf>, is_written_in: bool) {
    let task =
        |done| TaskLine { text: "Find a course · step 2 of 4 · 0:41 · Esc Esc stops".to_owned(), done };
    let pictures = [
        ("rest", Mood::Idle, Shown::default()),
        ("listening", Mood::Listening, Shown::default()),
        (
            "heard",
            Mood::Thinking,
            Shown {
                line: Some(Line::Heard("Открой сафари и найди погоду в Киеве.".to_owned())),
                can_stop: true,
                ..Shown::default()
            },
        ),
        (
            "doing",
            Mood::Acting,
            Shown {
                line: Some(Line::Doing("Opening Safari".to_owned())),
                can_stop: true,
                ..Shown::default()
            },
        ),
        (
            "said",
            Mood::Speaking,
            Shown {
                line: Some(Line::Said(
                    "Сегодня в Киеве минус два, облачно, к вечеру обещают небольшой снег.".to_owned(),
                )),
                can_stop: true,
                ..Shown::default()
            },
        ),
        (
            "task",
            Mood::Acting,
            Shown {
                task: Some(task(Some(0.4))),
                line: Some(Line::Doing("Scrolling".to_owned())),
                can_stop: true,
                ..Shown::default()
            },
        ),
        (
            "written",
            Mood::Idle,
            Shown {
                line: Some(Line::Written(
                    "Сторінка відкрита. Замовлення оформлене на суму чотириста двадцять гривень, доставка \
                     завтра з десятої до дванадцятої, номер замовлення прийде у повідомленні."
                        .to_owned(),
                )),
                ..Shown::default()
            },
        ),
        ("muted", Mood::Idle, Shown { is_muted: true, ..Shown::default() }),
    ];
    let snapshot = |name: &str| {
        let Some(folder) = &snapshots else { return };
        if let Err(error) = overlay.snapshot_bar_png(folder.join(format!("{name}.png"))) {
            eprintln!("{name}: {error}");
        }
    };
    for (name, mood, shown) in pictures {
        overlay.set_mood(mood);
        overlay.set_level(if matches!(mood, Mood::Listening | Mood::Speaking) { 0.6 } else { 0.0 });
        overlay.show_in_bar(shown);
        std::thread::sleep(PICTURE_TIME);
        snapshot(name);
    }
    if is_written_in {
        overlay.show_in_bar(Shown::default());
        overlay.write_in_bar();
        std::thread::sleep(PICTURE_TIME);
        snapshot("writing");
    }
}
