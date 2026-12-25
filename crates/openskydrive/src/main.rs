//! OpenSkyDrive: voice-first computer control for macOS.

#[cfg(target_os = "macos")]
mod accounts;
#[cfg(target_os = "macos")]
mod app_events;
#[cfg(target_os = "macos")]
mod audio_check;
#[cfg(target_os = "macos")]
mod bar_demo;
#[cfg(target_os = "macos")]
mod bar_setting;
#[cfg(target_os = "macos")]
mod batch;
#[cfg(target_os = "macos")]
mod brain_dialog;
#[cfg(target_os = "macos")]
mod brains;
#[cfg(target_os = "macos")]
mod calculator;
#[cfg(target_os = "macos")]
mod chatgpt_account;
#[cfg(target_os = "macos")]
mod cursor_demo;
#[cfg(target_os = "macos")]
mod displays;
#[cfg(target_os = "macos")]
mod doctor;
#[cfg(target_os = "macos")]
mod documents;
mod env_file;
#[cfg(target_os = "macos")]
mod farewell;
#[cfg(target_os = "macos")]
mod file_search;
#[cfg(target_os = "macos")]
mod gate;
#[cfg(target_os = "macos")]
mod key_store;
#[cfg(target_os = "macos")]
mod live;
#[cfg(target_os = "macos")]
mod manner_setting;
#[cfg(target_os = "macos")]
mod memory_dialog;
#[cfg(target_os = "macos")]
mod names;
#[cfg(target_os = "macos")]
mod names_setting;
#[cfg(target_os = "macos")]
mod phone_dialog;
#[cfg(target_os = "macos")]
mod reply_setting;
mod risk;
#[cfg(target_os = "macos")]
mod runner;
#[cfg(target_os = "macos")]
mod session_lock;
#[cfg(target_os = "macos")]
mod session_log;
#[cfg(target_os = "macos")]
mod settings;
#[cfg(target_os = "macos")]
mod settings_demo;
#[cfg(target_os = "macos")]
mod settings_tool;
#[cfg(target_os = "macos")]
mod settings_window;
#[cfg(target_os = "macos")]
mod setup;
#[cfg(target_os = "macos")]
mod status_item;
#[cfg(target_os = "macos")]
mod switches;
mod task_words;
mod toolbox;
#[cfg(target_os = "macos")]
mod tutor_setting;
mod waiting;

#[cfg(target_os = "macos")]
use brains::Kind;
use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(name = "openskydrive", version, about)]
struct Cli {
    /// With no subcommand the app sets up what is missing and starts a session, which is
    /// what happens when it is opened from Finder.
    #[command(subcommand)]
    command: Option<CliCommand>,
    /// Set by `scripts/osd`: the directory relative paths in the arguments are resolved
    /// against. An app started through Launch Services runs in `/`.
    #[arg(long, global = true, hide = true)]
    working_dir: Option<std::path::PathBuf>,
    /// Set by `scripts/osd`: a token that lets the script find this exact process again.
    #[arg(long, global = true, hide = true)]
    launch_id: Option<String>,
    /// Set by `scripts/osd`: the repository's `.env` file, which may hold the API key.
    #[arg(long, global = true, hide = true)]
    env_file: Option<std::path::PathBuf>,
}

/// `path` as given when it is absolute, otherwise inside `base`.
fn resolve(base: Option<&std::path::Path>, path: &std::path::Path) -> std::path::PathBuf {
    match base {
        Some(base) if path.is_relative() => base.join(path),
        _ => path.to_path_buf(),
    }
}

/// Parses a number of seconds: finite and not negative.
fn parse_seconds(text: &str) -> Result<f64, String> {
    match text.parse::<f64>() {
        Ok(seconds) if seconds.is_finite() && seconds >= 0.0 => Ok(seconds),
        _ => Err("expected a number of seconds, zero or more".to_owned()),
    }
}

#[derive(Debug, Subcommand)]
enum CliCommand {
    /// Report which macOS permissions are granted.
    Doctor {
        /// Ask macOS to show its permission prompts for anything missing.
        #[arg(long)]
        request: bool,
    },
    /// Print the frontmost app's interface as a text outline.
    Inspect,
    /// Take one picture of the screen and write it as a JPEG.
    Capture {
        /// Where to write the picture.
        path: std::path::PathBuf,
        /// Largest picture width in pixels.
        #[arg(long, default_value_t = 1280)]
        max_width: u32,
    },
    /// Start a live voice session with the model.
    Start(Box<StartOptions>),
    /// Ask again who answers and check the permissions, then start a session.
    Setup,
    /// Sign in to ChatGPT with your browser, so that a model of your plan can answer.
    SignIn,
    /// Sign out of ChatGPT and forget the sign-in.
    SignOut,
    /// Shows why a session opened from Finder ended; started by that session as it ends.
    #[command(hide = true)]
    FailureDialog {
        /// Why the session ended.
        #[arg(allow_hyphen_values = true)]
        reason: String,
        /// It was because the person's ChatGPT plan is used up for now.
        #[arg(long)]
        is_plan_used_up: bool,
        /// The arguments of the session.
        #[arg(last = true)]
        session: Vec<String>,
    },
    /// Prints the missing permissions; started by the app while it asks for one of them.
    #[command(hide = true)]
    ReportPermissions,
    /// What opening the app from Finder does, with the options of `start`.
    #[command(hide = true)]
    Open(Box<OpenOptions>),
    /// Play a short test sound and report how well echo cancellation works here.
    AudioCheck,
    /// Show which apps and folders of this Mac are heard in a phrase, as the model is told.
    Names {
        /// The phrase, as it was recognised.
        said: Vec<String>,
    },
    /// Show the bar at the top of the screen with each thing it can say.
    BarDemo {
        /// Also write one PNG of the bar per thing into this folder.
        #[arg(long)]
        snapshots: Option<std::path::PathBuf>,
        /// How far the middle of the bar is from the middle of the display, in points.
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        offset: f64,
        /// Also open the field to write in. It takes the keyboard while it is shown.
        #[arg(long)]
        write: bool,
    },
    /// Show the settings window with made-up choices. Nothing is kept.
    SettingsDemo {
        /// Draw the window to this PNG file and exit.
        #[arg(long)]
        snapshot: Option<std::path::PathBuf>,
    },
    /// Show the agent cursor in every mood. Nothing is clicked or typed.
    CursorDemo {
        /// Also write one PNG of the overlay per mood into this folder.
        #[arg(long)]
        snapshots: Option<std::path::PathBuf>,
        /// Play the longer tour of every motion and mood, each named on screen.
        #[arg(long, conflicts_with = "idle")]
        tour: bool,
        /// Record the tour as timed frames of the overlay alone (no screen content) in this
        /// folder, with a frame list for ffmpeg's concat demuxer.
        #[arg(long, requires = "tour", conflicts_with = "idle")]
        frames: Option<std::path::PathBuf>,
        /// Only hold the cursor at rest for this many seconds, for measuring its idle cost.
        #[arg(long, value_name = "SECONDS")]
        idle: Option<u64>,
    },
    /// Print the record of the latest live session.
    Logs {
        /// Print the file's path instead of its contents.
        #[arg(long)]
        path: bool,
        /// List every kept session file, newest first.
        #[arg(long)]
        list: bool,
    },
    /// Read commands from standard input, one per line, and carry them out.
    Run(RunOptions),
}

/// Options for opening the app the way a person does: set up what is missing, then start.
#[derive(Debug, clap::Args)]
struct OpenOptions {
    #[command(flatten)]
    start: StartOptions,
    /// Ask who answers even when that is settled, and for a new API key.
    #[arg(long, hide = true)]
    ask_for_key: bool,
    /// Ask who answers even when that is settled.
    #[arg(long, hide = true)]
    choose_brain: bool,
    /// Set when the app reopens itself during setup: the closing dialog is still owed.
    #[arg(long, hide = true)]
    after_setup: bool,
}

/// Options for the `start` subcommand.
#[derive(Debug, clap::Args)]
struct StartOptions {
    /// The model to talk to this time, instead of the one chosen in the menu bar under Brain: a
    /// Claude model such as `claude-haiku-5-5`, a GPT model that your OpenAI API key pays for, such
    /// as `openai/gpt-6.1-terra`, or one of your ChatGPT plan such as `gpt-6-luna`, for which this
    /// Mac hears and speaks, or one of the OpenAI Realtime API, such as `gpt-realtime-2.1`, which
    /// does both by itself.
    #[arg(long)]
    model: Option<String>,
    /// How much a Claude or GPT model thinks before it answers. More is slower [default: low].
    #[arg(long, value_parser = ["none", "low", "medium", "high", "xhigh", "max"])]
    effort: Option<String>,
    /// The voice: `F1` to `F5` or `M1` to `M5` for a Claude or GPT model, one of the service's
    /// own, such as `cedar`, for a realtime one [default: F1 or marin].
    #[arg(long)]
    voice: Option<String>,
    /// Largest width in pixels of the pictures sent to the model.
    #[arg(long, default_value_t = 1280)]
    picture_width: u32,
    /// Keychain service that holds the API key, used when ANTHROPIC_API_KEY (OPENAI_API_KEY
    /// for an OpenAI model) is not set.
    #[arg(long)]
    keychain_service: Option<String>,
    /// Keychain account that holds the API key.
    #[arg(long)]
    keychain_account: Option<String>,
    /// Send this text as the first request instead of waiting for speech.
    #[arg(long)]
    say: Option<String>,
    /// Do not open the microphone or the speaker.
    #[arg(long)]
    no_audio: bool,
    /// Seconds between checks for a changed screen while nothing is running. When the screen
    /// has changed, the model gets a new picture. 0 turns this off.
    #[arg(long, default_value_t = 3.0, value_parser = parse_seconds)]
    watch_seconds: f64,
    /// Minutes after which a realtime session is renewed. The service ends sessions at 60
    /// minutes; renewing earlier keeps the conversation going, with the recent exchange
    /// carried over.
    #[arg(long, default_value_t = 55.0, value_parser = parse_seconds)]
    session_minutes: f64,
    /// Do not write a log of this session.
    #[arg(long)]
    no_log: bool,
    /// Let screen recordings and screen sharing see the drawings, for making a video. The
    /// assistant's own pictures still leave them out. Use the packaged app (`scripts/osd`).
    #[arg(long)]
    record: bool,
    /// The vision model that `find` asks for exact positions of things a realtime model cannot
    /// aim at by itself. An empty name turns `find` off. Claude and GPT models aim by themselves
    /// [default for a realtime model: gpt-6-luna].
    #[arg(long)]
    locator_model: Option<String>,
    /// The text model `explain` asks to plan a lesson, from the same company. A fast one keeps
    /// the wait short: the board shows step 1 within a few seconds. An empty name turns
    /// `explain` off [default: claude-haiku-5-5 or gpt-6-luna].
    #[arg(long)]
    lesson_model: Option<String>,
    /// The reasoning effort asked of the lesson model; `default` sends none and leaves it to
    /// the model [default: low or none].
    #[arg(long, value_parser = ["default", "none", "low", "medium", "high", "xhigh"])]
    lesson_effort: Option<String>,
    /// Do not show the assistant's cursor, the wing that moves where it acts and shows whether
    /// it is listening, thinking or speaking. It can be turned back on from the menu bar.
    #[arg(long)]
    no_cursor: bool,
    /// Ask GitHub at start whether the original OpenSkyDrive has a newer release, and say so in
    /// the menu. Installing that one replaces this version and what it adds.
    #[arg(long)]
    update_check: bool,
    /// Do not keep the journal of what was asked, opened and in front. It stays on this Mac, and
    /// lets the assistant find things from hours and days before.
    #[arg(long)]
    no_memory: bool,
    /// Sleep until the wake phrase is heard. While asleep the microphone is heard only on
    /// this Mac and nothing is sent; it sleeps again after a quiet spell or "go to sleep".
    /// Needs the Speech Recognition permission and Dictation turned on (System Settings >
    /// Keyboard).
    #[arg(long)]
    wake_word: bool,
    /// The phrase that wakes it with --wake-word: two to four words.
    #[arg(long, default_value = "hey sky", requires = "wake_word")]
    wake_phrase: String,
    /// With --wake-word, holding the right Option key on its own also wakes it. Off by
    /// default: right Option is AltGr on many keyboards.
    #[arg(long, requires = "wake_word")]
    talk_key: bool,
    /// Do not use echo cancellation. The microphone is then muted while the assistant speaks.
    #[arg(long)]
    no_echo_cancellation: bool,
    /// A JSON file naming MCP servers to start, such as a Playwright browser, and which of
    /// their tools the model may use (its full path). Off unless given; see
    /// `examples/mcp-playwright.json` in the repository.
    #[arg(long)]
    mcp_config: Option<std::path::PathBuf>,
    /// Do not offer the chess tool, which asks a local Stockfish for moves when one is
    /// installed (`brew install stockfish`); the model then chooses chess moves itself.
    #[arg(long)]
    no_chess_engine: bool,
    /// Also let the chess tool help, for this session, in games against a person who knows
    /// and agreed, such as a friend on a stream; never rated, arena or tournament games, or
    /// strangers. Lichess and chess.com forbid engine help against people in any game,
    /// casual ones included, so an account can still be closed for it.
    #[arg(long, conflicts_with = "no_chess_engine")]
    chess_engine_everywhere: bool,
    /// Exit once the model finishes a reply without asking to act.
    #[arg(long)]
    exit_when_idle: bool,
    /// Seconds to keep the overlay on screen before exiting with --exit-when-idle.
    #[arg(long, default_value_t = 2.0, value_parser = parse_seconds)]
    linger: f64,
}

#[cfg(target_os = "macos")]
impl StartOptions {
    /// The model that answers first.
    fn model(&self) -> &str {
        self.model.as_deref().unwrap_or(brains::CLAUDE)
    }

    /// What that model is.
    fn kind(&self) -> Kind {
        Kind::of(self.model())
    }

    /// The voice: the one asked for, or the usual one of the model's kind.
    fn voice(&self) -> &str {
        self.voice.as_deref().unwrap_or_else(|| self.kind().voice())
    }

    /// The model `find` asks, empty when things are not found by description.
    fn locator_model(&self) -> &str {
        self.locator_model.as_deref().map_or_else(|| self.kind().locator_model(), str::trim)
    }

    /// The model that plans lessons, empty when there are none.
    fn lesson_model(&self) -> &str {
        self.lesson_model.as_deref().map_or_else(|| self.kind().lesson_model(), str::trim)
    }

    /// How much the lesson model thinks; `None` leaves that to the model.
    fn lesson_effort(&self) -> Option<&str> {
        let effort = self.lesson_effort.as_deref().unwrap_or_else(|| self.kind().lesson_effort());
        Some(effort).filter(|effort| *effort != "default")
    }

    /// As these are, with the model the person chose in an earlier session unless they name one.
    fn with_chosen_model(mut self) -> Self {
        self.model = self.model.or_else(brains::load);
        self
    }
}

/// Options for the `run` subcommand.
#[derive(Debug, clap::Args)]
struct RunOptions {
    /// Draw annotations and the agent cursor, but post no mouse or keyboard input.
    #[arg(long)]
    no_input: bool,
    /// Width in pixels of the picture the coordinates refer to. Defaults to the display width
    /// in points, so one unit is one point.
    #[arg(long)]
    picture_width: Option<f64>,
    /// Seconds to keep the overlay on screen after the last command.
    #[arg(long, default_value_t = 2.0, value_parser = parse_seconds)]
    linger: f64,
    /// Write a PNG of the overlay to this path after the last command.
    #[arg(long)]
    snapshot: Option<std::path::PathBuf>,
}

#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_writer(std::io::stderr).init();
    let cli = Cli::parse();
    // Paths are resolved by hand and the process stays in `/`. Moving the whole process into
    // the caller's folder would make every system library that asks for the current folder
    // wait on a privacy prompt when that folder is protected (Documents, Desktop, ...).
    let base = cli.working_dir.as_deref();
    let env_file = cli.env_file.map(|path| resolve(base, &path)).or_else(env_file::of_this_build);
    let env_file = env_file.as_deref();
    let Some(command) = cli.command else {
        return setup::launch(default_open_options(), env_file);
    };
    match command {
        CliCommand::Setup => {
            setup::launch(OpenOptions { ask_for_key: true, ..default_open_options() }, env_file)
        }
        CliCommand::ReportPermissions => {
            print_stdout(&setup::own_permissions_report());
            Ok(())
        }
        CliCommand::Open(options) => setup::launch(*options, env_file),
        CliCommand::SignIn => chatgpt_account::run_sign_in(),
        CliCommand::SignOut => chatgpt_account::run_sign_out(),
        CliCommand::FailureDialog { reason, is_plan_used_up, session } => {
            setup::show_failure_dialog(&reason, is_plan_used_up, &session)
        }
        CliCommand::Doctor { request } => {
            let accounts = accounts::Accounts::new(&default_open_options().start, env_file);
            doctor::report(request, &accounts)
        }
        CliCommand::Inspect => {
            print_stdout(&runner::inspect_text(&runner::desktop_geometry()?)?);
            Ok(())
        }
        CliCommand::Capture { path, max_width } => capture_once(&resolve(base, &path), max_width),
        CliCommand::Start(options) => {
            let options = options.with_chosen_model();
            let accounts = accounts::Accounts::new(&options, env_file);
            live::run(options, accounts.into())
        }
        CliCommand::Logs { path, list } => show_logs(path, list),
        CliCommand::AudioCheck => audio_check::run(),
        CliCommand::Names { said } => {
            let names = osd_engine::local::names::Names::new(names::on_this_mac());
            let note = names::note(&names, &said.join(" "));
            print_stdout(&format!("{}\n", note.as_deref().unwrap_or("No names are heard.")));
            Ok(())
        }
        CliCommand::BarDemo { snapshots, offset, write } => {
            bar_demo::run(snapshots.map(|folder| resolve(base, &folder)), offset, write)
        }
        CliCommand::SettingsDemo { snapshot } => {
            settings_demo::run(snapshot.map(|file| resolve(base, &file)))
        }
        CliCommand::CursorDemo { snapshots, tour, frames, idle } => {
            cursor_demo::run(cursor_demo::DemoOptions {
                snapshots: snapshots.map(|folder| resolve(base, &folder)),
                is_tour: tour,
                frames: frames.map(|folder| resolve(base, &folder)),
                idle_seconds: idle,
            })
        }
        CliCommand::Run(mut options) => {
            options.snapshot = options.snapshot.map(|path| resolve(base, &path));
            runner::run(options)
        }
    }
}

/// The options of opening the app with nothing said.
#[cfg(target_os = "macos")]
fn default_open_options() -> OpenOptions {
    #[derive(Parser)]
    struct Defaults {
        #[command(flatten)]
        options: OpenOptions,
    }
    Defaults::parse_from(["openskydrive"]).options
}

/// Writes `text` to standard output. A closed pipe is not an error worth reporting.
#[cfg(target_os = "macos")]
fn print_stdout(text: &str) {
    use std::io::Write;
    let _ = std::io::stdout().lock().write_all(text.as_bytes());
}

/// Prints the latest session's record, its path, or the list of kept records.
#[cfg(target_os = "macos")]
fn show_logs(path_only: bool, list: bool) -> anyhow::Result<()> {
    use anyhow::Context;
    let directory = session_log::directory().context("the home folder is unknown")?;
    let names = session_log::session_files(&directory);
    if list {
        let paths: Vec<String> =
            names.iter().map(|name| directory.join(name).display().to_string()).collect();
        print_stdout(&(paths.join("\n") + "\n"));
        return Ok(());
    }
    let latest = directory.join(names.first().context("no session has been recorded yet")?);
    if path_only {
        print_stdout(&format!("{}\n", latest.display()));
        return Ok(());
    }
    let text =
        std::fs::read_to_string(&latest).with_context(|| format!("could not read {}", latest.display()))?;
    print_stdout(&text);
    Ok(())
}

/// Takes one picture of the screen and writes it to `path`.
#[cfg(target_os = "macos")]
fn capture_once(path: &std::path::Path, max_width: u32) -> anyhow::Result<()> {
    use anyhow::Context;
    let frame =
        osd_capture::macos::ScreenCapturer::new(max_width, batch::is_hidden_from_pictures)?.capture()?;
    std::fs::write(path, &frame.jpeg).with_context(|| format!("could not write {}", path.display()))?;
    tracing::info!(width = frame.width, height = frame.height, bytes = frame.jpeg.len(), "picture written");
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn main() -> anyhow::Result<()> {
    let _ = Cli::parse();
    anyhow::bail!("OpenSkyDrive only runs on macOS")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_are_resolved_against_the_callers_folder() {
        use std::path::{Path, PathBuf};
        let base = Path::new("/work");
        assert_eq!(resolve(Some(base), Path::new("a/b.jpg")), PathBuf::from("/work/a/b.jpg"));
        assert_eq!(resolve(Some(base), Path::new("/tmp/b.jpg")), PathBuf::from("/tmp/b.jpg"));
        assert_eq!(resolve(None, Path::new("b.jpg")), PathBuf::from("b.jpg"));
    }

    #[test]
    fn seconds_must_be_finite_and_not_negative() {
        assert_eq!(parse_seconds("2.5"), Ok(2.5));
        assert_eq!(parse_seconds("0"), Ok(0.0));
        for bad in ["nan", "inf", "-1", "soon", ""] {
            assert!(parse_seconds(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_relative_path_with_parent_steps_is_joined_unchanged() {
        use std::path::{Path, PathBuf};
        assert_eq!(resolve(Some(Path::new("/work")), Path::new("../x.jpg")), PathBuf::from("/work/../x.jpg"));
    }

    #[test]
    fn an_empty_relative_path_resolves_to_the_base_folder() {
        use std::path::{Path, PathBuf};
        assert_eq!(resolve(Some(Path::new("/work")), Path::new("")), PathBuf::from("/work/"));
        assert_eq!(resolve(None, Path::new("")), PathBuf::from(""));
    }

    #[test]
    fn an_absolute_path_ignores_an_empty_or_relative_base() {
        use std::path::{Path, PathBuf};
        assert_eq!(resolve(Some(Path::new("")), Path::new("/tmp/a")), PathBuf::from("/tmp/a"));
        assert_eq!(resolve(Some(Path::new("rel")), Path::new("a")), PathBuf::from("rel/a"));
    }

    #[test]
    fn seconds_accept_signs_exponents_and_negative_zero() {
        assert_eq!(parse_seconds("+3"), Ok(3.0));
        assert_eq!(parse_seconds("1e2"), Ok(100.0));
        assert_eq!(parse_seconds(".5"), Ok(0.5));
        assert_eq!(parse_seconds("-0"), Ok(-0.0));
    }

    #[test]
    fn seconds_reject_whitespace_infinity_and_overflowing_numbers() {
        for bad in [" 3", "3 ", "Infinity", "-inf", "NaN", "1e999", "-1e-9", "1,5", "0x10", "3s"] {
            assert!(parse_seconds(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn seconds_accept_the_largest_finite_number() {
        assert_eq!(parse_seconds("1.7976931348623157e308"), Ok(f64::MAX));
    }

    #[test]
    fn the_seconds_error_message_says_what_is_expected() {
        assert_eq!(parse_seconds("x"), Err("expected a number of seconds, zero or more".to_owned()));
    }

    fn parse_cli(arguments: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("openskydrive").chain(arguments.iter().copied()))
    }

    #[test]
    fn start_shows_the_cursor_unless_told_not_to() {
        let Ok(Cli { command: Some(CliCommand::Start(options)), .. }) = parse_cli(&["start"]) else {
            panic!("start should parse");
        };
        assert!(!options.no_cursor);
        let Ok(Cli { command: Some(CliCommand::Start(options)), .. }) = parse_cli(&["start", "--no-cursor"])
        else {
            panic!("start --no-cursor should parse");
        };
        assert!(options.no_cursor);
    }

    #[test]
    fn no_subcommand_is_allowed_and_means_open_like_an_app() {
        assert!(matches!(parse_cli(&[]), Ok(Cli { command: None, .. })));
        assert!(matches!(parse_cli(&["setup"]), Ok(Cli { command: Some(CliCommand::Setup), .. })));
    }

    #[test]
    fn global_flags_work_with_no_subcommand() {
        let parsed = parse_cli(&["--working-dir", "/work", "--launch-id", "abc"]);
        let Ok(Cli { command: None, working_dir, launch_id, .. }) = parsed else {
            panic!("global flags alone should parse");
        };
        assert_eq!(working_dir.as_deref(), Some(std::path::Path::new("/work")));
        assert_eq!(launch_id.as_deref(), Some("abc"));
    }

    #[test]
    fn an_unknown_subcommand_is_still_an_error() {
        assert!(parse_cli(&["bogus"]).is_err());
        assert!(parse_cli(&["setup", "extra"]).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_default_start_options_match_a_bare_start() {
        let Ok(Cli { command: Some(CliCommand::Start(start)), .. }) = parse_cli(&["start"]) else {
            panic!("start should parse");
        };
        let options = default_open_options();
        assert_eq!(format!("{:?}", options.start), format!("{start:?}"));
        assert!(!options.ask_for_key && !options.choose_brain && !options.after_setup);
    }

    #[test]
    fn start_looks_for_a_newer_version_only_when_told_to() {
        let Ok(Cli { command: Some(CliCommand::Start(options)), .. }) = parse_cli(&["start"]) else {
            panic!("start should parse");
        };
        assert!(!options.update_check);
        let Ok(Cli { command: Some(CliCommand::Start(options)), .. }) =
            parse_cli(&["start", "--update-check"])
        else {
            panic!("start --update-check should parse");
        };
        assert!(options.update_check);
    }

    #[test]
    fn the_wake_word_is_off_unless_asked_for() {
        let Ok(Cli { command: Some(CliCommand::Start(options)), .. }) = parse_cli(&["start"]) else {
            panic!("start should parse");
        };
        assert!(!options.wake_word);
        assert_eq!(options.wake_phrase, "hey sky");
        let parsed = parse_cli(&["start", "--wake-word", "--wake-phrase", "hello computer"]);
        let Ok(Cli { command: Some(CliCommand::Start(options)), .. }) = parsed else {
            panic!("--wake-word with a phrase should parse");
        };
        assert!(options.wake_word);
        assert_eq!(options.wake_phrase, "hello computer");
    }

    #[test]
    fn the_talk_key_is_off_unless_asked_for_and_needs_the_wake_word() {
        let Ok(Cli { command: Some(CliCommand::Start(options)), .. }) = parse_cli(&["start", "--wake-word"])
        else {
            panic!("--wake-word should parse");
        };
        assert!(!options.talk_key);
        let Ok(Cli { command: Some(CliCommand::Start(options)), .. }) =
            parse_cli(&["start", "--wake-word", "--talk-key"])
        else {
            panic!("--talk-key with --wake-word should parse");
        };
        assert!(options.talk_key);
        assert!(parse_cli(&["start", "--talk-key"]).is_err());
    }

    #[test]
    fn the_failure_dialog_takes_its_reason_as_one_argument_and_the_session_after_it() {
        let Ok(Cli { command: Some(CliCommand::FailureDialog { reason, is_plan_used_up, session }), .. }) =
            parse_cli(&["failure-dialog", "the service closed the connection"])
        else {
            panic!("failure-dialog should parse");
        };
        assert_eq!(reason, "the service closed the connection");
        assert!(!is_plan_used_up && session.is_empty());
        assert!(parse_cli(&["failure-dialog"]).is_err());
        // A reason that looks like an option is still the reason.
        let given = ["failure-dialog", "--odd reason", "--is-plan-used-up", "--", "open", "--voice", "M1"];
        let Ok(Cli { command: Some(CliCommand::FailureDialog { reason, is_plan_used_up, session }), .. }) =
            parse_cli(&given)
        else {
            panic!("a session after -- should parse");
        };
        assert_eq!(reason, "--odd reason");
        assert!(is_plan_used_up);
        assert_eq!(session, ["open", "--voice", "M1"]);
    }

    #[test]
    fn the_app_can_ask_a_new_process_for_the_permissions() {
        let parsed = parse_cli(&["report-permissions"]);
        assert!(matches!(parsed, Ok(Cli { command: Some(CliCommand::ReportPermissions), .. })));
    }

    #[test]
    fn a_wake_phrase_without_the_wake_word_is_an_error() {
        assert!(parse_cli(&["start", "--wake-phrase", "hello computer"]).is_err());
    }

    #[test]
    fn an_empty_wake_phrase_parses_and_is_left_for_the_run_to_refuse() {
        let parsed = parse_cli(&["start", "--wake-word", "--wake-phrase", ""]);
        let Ok(Cli { command: Some(CliCommand::Start(options)), .. }) = parsed else {
            panic!("an empty phrase should parse");
        };
        assert_eq!(options.wake_phrase, "");
    }

    #[test]
    fn a_very_long_wake_phrase_parses_unchanged() {
        let phrase = "word ".repeat(10_000);
        let parsed = parse_cli(&["start", "--wake-word", "--wake-phrase", &phrase]);
        let Ok(Cli { command: Some(CliCommand::Start(options)), .. }) = parsed else {
            panic!("a long phrase should parse");
        };
        assert_eq!(options.wake_phrase, phrase);
    }

    #[test]
    fn the_wake_word_with_no_audio_parses_and_is_left_for_the_run_to_refuse() {
        let parsed = parse_cli(&["start", "--wake-word", "--no-audio"]);
        let Ok(Cli { command: Some(CliCommand::Start(options)), .. }) = parsed else {
            panic!("the flags should parse");
        };
        assert!(options.wake_word && options.no_audio);
    }

    #[test]
    fn the_wake_phrase_may_come_before_the_wake_word_and_use_an_equals_sign() {
        let parsed = parse_cli(&["start", "--wake-phrase=hello computer", "--wake-word"]);
        let Ok(Cli { command: Some(CliCommand::Start(options)), .. }) = parsed else {
            panic!("order should not matter");
        };
        assert_eq!(options.wake_phrase, "hello computer");
    }

    #[test]
    fn the_wake_word_flag_takes_no_value_and_the_phrase_needs_one() {
        assert!(parse_cli(&["start", "--wake-word=yes"]).is_err());
        assert!(parse_cli(&["start", "--wake-word", "--wake-phrase"]).is_err());
    }

    #[test]
    fn the_update_check_flag_takes_no_value() {
        assert!(parse_cli(&["start", "--update-check=yes"]).is_err());
        assert!(parse_cli(&["start", "--update-check", "yes"]).is_err());
    }

    #[test]
    fn the_cursor_flag_takes_no_value() {
        assert!(parse_cli(&["start", "--no-cursor=yes"]).is_err());
    }

    #[test]
    fn cursor_demo_parses_with_and_without_a_snapshot_folder() {
        assert!(matches!(
            parse_cli(&["cursor-demo"]),
            Ok(Cli { command: Some(CliCommand::CursorDemo { snapshots: None, tour: false, .. }), .. })
        ));
        let parsed = parse_cli(&["cursor-demo", "--snapshots", "out/pngs"]);
        assert!(matches!(
            parsed,
            Ok(Cli { command: Some(CliCommand::CursorDemo { snapshots: Some(ref folder), .. }), .. })
                if folder == std::path::Path::new("out/pngs")
        ));
    }

    #[test]
    fn cursor_demo_needs_a_folder_after_snapshots_and_rejects_unknown_flags() {
        assert!(parse_cli(&["cursor-demo", "--snapshots"]).is_err());
        assert!(parse_cli(&["cursor-demo", "--no-cursor"]).is_err());
    }

    #[test]
    fn cursor_demo_takes_a_tour_with_frames_or_an_idle_time() {
        assert!(matches!(
            parse_cli(&["cursor-demo", "--tour", "--frames", "out/frames"]),
            Ok(Cli {
                command: Some(CliCommand::CursorDemo { tour: true, frames: Some(_), idle: None, .. }),
                ..
            })
        ));
        assert!(matches!(
            parse_cli(&["cursor-demo", "--idle", "30"]),
            Ok(Cli { command: Some(CliCommand::CursorDemo { tour: false, idle: Some(30), .. }), .. })
        ));
        // Frames are only recorded on the tour, and a tour is not an idle wait.
        assert!(parse_cli(&["cursor-demo", "--frames", "out"]).is_err());
        assert!(parse_cli(&["cursor-demo", "--tour", "--idle", "5"]).is_err());
        assert!(parse_cli(&["cursor-demo", "--idle", "soon"]).is_err());
    }

    #[test]
    fn cursor_demo_idle_accepts_zero_and_rejects_negative_or_missing_values() {
        assert!(matches!(
            parse_cli(&["cursor-demo", "--idle", "0"]),
            Ok(Cli { command: Some(CliCommand::CursorDemo { idle: Some(0), tour: false, .. }), .. })
        ));
        assert!(parse_cli(&["cursor-demo", "--idle", "-5"]).is_err());
        assert!(parse_cli(&["cursor-demo", "--idle"]).is_err());
        assert!(parse_cli(&["cursor-demo", "--idle", "1.5"]).is_err());
    }

    #[test]
    fn cursor_demo_snapshots_and_tour_can_be_combined() {
        assert!(matches!(
            parse_cli(&["cursor-demo", "--snapshots", "out/pngs", "--tour"]),
            Ok(Cli {
                command: Some(CliCommand::CursorDemo {
                    snapshots: Some(_),
                    tour: true,
                    frames: None,
                    idle: None
                }),
                ..
            })
        ));
    }

    #[test]
    fn cursor_demo_frames_needs_a_value_and_a_tour() {
        assert!(parse_cli(&["cursor-demo", "--tour", "--frames"]).is_err());
        assert!(parse_cli(&["cursor-demo", "--frames"]).is_err());
        assert!(parse_cli(&["cursor-demo", "--frames", "out", "--idle", "3"]).is_err());
    }
}
