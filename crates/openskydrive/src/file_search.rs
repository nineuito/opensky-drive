//! The `find_files` tool: finds files and folders by name through Spotlight and by how the name
//! sounds, so that the model has a path for `open` without going through Finder.

use crate::names::FOLDER;
use osd_engine::local::names::Names;
use osd_engine::protocol::ToolSpec;
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

/// The tool's name.
pub const TOOL_NAME: &str = "find_files";
/// How many paths are told of a search, and of what is in a folder.
const MOST_FOUND: usize = 12;
const MOST_LISTED: usize = 60;
/// How long Spotlight may search.
const PATIENCE: Duration = Duration::from_secs(4);
const POLL: Duration = Duration::from_millis(20);
/// Where iCloud Drive is in the home folder.
const CLOUD: &str = "Library/Mobile Documents";
/// Folders with what programs keep for themselves.
const OF_PROGRAMS: [&str; 6] = ["Library", "node_modules", "target", "dist", "build", "vendor"];

/// The tool, offered to the model like an added app's tool.
pub fn tool_spec() -> ToolSpec {
    ToolSpec {
        name: TOOL_NAME.to_owned(),
        description: "Finds files and folders on this Mac and gives their paths, for `open` or for a command in \
                      the terminal. Use it instead of looking through Finder whenever you need a path you have \
                      not been told. `name` is what the file is called, or a few words of it: try it in the \
                      other alphabet or in English when nothing is found. `folder`, such as `~/work`, is where \
                      to look; with a folder alone you get what is in it."
            .to_owned(),
        parameters: json!({
            "type": "object",
            "properties": {
                "name": { "type": "string" },
                "folder": { "type": "string" },
            },
            "additionalProperties": false,
        }),
    }
}

/// Answers a call of the tool.
pub fn answer(arguments: &str, names: &Names) -> String {
    let arguments: Value = serde_json::from_str(arguments).unwrap_or_default();
    let word = |key: &str| arguments[key].as_str().map(str::trim).filter(|text| !text.is_empty());
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from).filter(|home| home.is_absolute()) else {
        return "Not done: the home folder is unknown.".to_owned();
    };
    let folder = match word("folder").map(|folder| within(folder, &home)) {
        None => None,
        Some(folder) if folder.is_dir() => Some(folder),
        Some(folder) => return format!("There is no folder {}.", shown(&folder, &home)),
    };
    match (word("name"), folder) {
        (None, None) => "Give the `name` to look for, or a `folder` to list.".to_owned(),
        (None, Some(folder)) => listed(&folder, &home),
        (Some(name), folder) => {
            let folder = folder.unwrap_or_else(|| home.clone());
            let mut found = by_sound(name, names, &home);
            found.retain(|path| path.starts_with(&folder));
            for path in by_letters(name, &folder) {
                if !found.contains(&path) {
                    found.push(path);
                }
            }
            let lines: Vec<String> = found.iter().take(MOST_FOUND).map(|path| shown(path, &home)).collect();
            if lines.is_empty() {
                format!("Nothing is called \"{name}\" in {}.", shown(&folder, &home))
            } else {
                lines.join("\n")
            }
        }
    }
}

/// The path that `text` names, which may begin with `~`.
fn within(text: &str, home: &Path) -> PathBuf {
    match text.strip_prefix('~') {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => home.join(text),
    }
}

/// A path the way the model gives it to `open`. A folder ends in a slash.
fn shown(path: &Path, home: &Path) -> String {
    let end = if path.is_dir() { "/" } else { "" };
    match path.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~/".to_owned(),
        Ok(rest) => format!("~/{}{end}", rest.display()),
        Err(_) => format!("{}{end}", path.display()),
    }
}

/// What is in `folder`, the newest first.
fn listed(folder: &Path, home: &Path) -> String {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => return format!("{} cannot be read: {error}.", shown(folder, home)),
    };
    let mut paths: Vec<PathBuf> =
        entries.flatten().map(|entry| entry.path()).filter(|path| !is_hidden(path)).collect();
    newest_first(&mut paths);
    let left_out = paths.len().saturating_sub(MOST_LISTED);
    let name = |path: &PathBuf| {
        let end = if path.is_dir() { "/" } else { "" };
        format!("{}{end}", path.file_name().unwrap_or_default().to_string_lossy())
    };
    let mut lines: Vec<String> = paths.iter().take(MOST_LISTED).map(name).collect();
    if lines.is_empty() {
        return format!("{} is empty.", shown(folder, home));
    }
    if left_out > 0 {
        lines.push(format!("and {left_out} older ones"));
    }
    format!("In {}, the newest first:\n{}", shown(folder, home), lines.join("\n"))
}

/// The folders whose names sound like `name`.
fn by_sound(name: &str, names: &Names, home: &Path) -> Vec<PathBuf> {
    let meant = names.heard_in(name).into_iter().flat_map(|found| found.meant);
    meant.filter_map(|named| named.what.strip_prefix(FOLDER)).map(|path| within(path, home)).collect()
}

/// The files and folders in `folder` with all the words of `name` in theirs, the newest first.
fn by_letters(name: &str, folder: &Path) -> Vec<PathBuf> {
    let Some(query) = query(name) else { return Vec::new() };
    let mut found: Vec<PathBuf> = spotlight(&query, folder)
        .lines()
        .map(PathBuf::from)
        .filter(|path| path.strip_prefix(folder).is_ok_and(|inside| !is_of_programs(inside)))
        .collect();
    newest_first(&mut found);
    found
}

/// What Spotlight is asked: every word has to be in the name. Only letters and numbers get into
/// it, so nothing in `name` can change what is asked.
fn query(name: &str) -> Option<String> {
    let words = name.split(|letter: char| !letter.is_alphanumeric()).filter(|word| !word.is_empty());
    let conditions: Vec<String> = words.map(|word| format!("kMDItemFSName == \"*{word}*\"cd")).collect();
    (!conditions.is_empty()).then(|| conditions.join(" && "))
}

/// The paths Spotlight finds for `query` in `folder`; what it has found in time when it is slow.
fn spotlight(query: &str, folder: &Path) -> String {
    let started = Command::new("/usr/bin/mdfind")
        .arg("-onlyin")
        .arg(folder)
        .arg(query)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let mut search = match started {
        Ok(search) => search,
        Err(error) => {
            tracing::warn!(%error, "Spotlight could not be asked");
            return String::new();
        }
    };
    let output = search.stdout.take();
    // Read on a thread of its own: a search with many results waits until they are taken.
    let reader = std::thread::spawn(move || {
        output.map(std::io::read_to_string).and_then(Result::ok).unwrap_or_default()
    });
    let deadline = Instant::now() + PATIENCE;
    while matches!(search.try_wait(), Ok(None)) {
        if Instant::now() >= deadline {
            tracing::warn!("Spotlight took too long");
            // It may have ended by itself just now.
            let _ = search.kill();
        }
        std::thread::sleep(POLL);
    }
    reader.join().unwrap_or_default()
}

fn is_hidden(path: &Path) -> bool {
    path.file_name().is_none_or(|name| name.to_string_lossy().starts_with('.'))
}

/// Whether a path inside a folder leads to what programs keep for themselves.
fn is_of_programs(inside: &Path) -> bool {
    inside.strip_prefix(CLOUD).unwrap_or(inside).components().any(|part| match part {
        Component::Normal(name) => {
            let name = name.to_string_lossy();
            name.starts_with('.') || OF_PROGRAMS.contains(&name.as_ref())
        }
        _ => false,
    })
}

fn newest_first(paths: &mut [PathBuf]) {
    let changed =
        |path: &PathBuf| path.metadata().and_then(|about| about.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
    paths.sort_by_cached_key(|path| std::cmp::Reverse(changed(path)));
}

#[cfg(test)]
mod tests {
    use super::{is_of_programs, listed, query, shown, within};
    use std::fs;
    use std::path::Path;

    #[test]
    fn only_words_get_into_the_question_for_spotlight() {
        assert_eq!(
            query("offer 2.pdf").as_deref(),
            Some(
                "kMDItemFSName == \"*offer*\"cd && kMDItemFSName == \"*2*\"cd && kMDItemFSName == \"*pdf*\"cd"
            )
        );
        assert_eq!(
            query("x\" || kMDItemFSName == \"*").as_deref().map(|text| text.matches('"').count()),
            Some(4)
        );
        assert_eq!(query(" - "), None);
    }

    #[test]
    fn paths_are_shown_the_way_they_can_be_opened() {
        let home = tempfile::tempdir().expect("a folder");
        fs::create_dir_all(home.path().join("work/aurora")).expect("a folder");
        fs::write(home.path().join("work/offer.pdf"), "").expect("a file");
        let work = within("~/work", home.path());
        assert_eq!(shown(&work, home.path()), "~/work/");
        assert_eq!(shown(&work.join("offer.pdf"), home.path()), "~/work/offer.pdf");
        assert_eq!(shown(Path::new("/nowhere"), home.path()), "/nowhere");
        let list = listed(&work, home.path());
        assert!(list.starts_with("In ~/work/, the newest first:\n"), "{list}");
        assert!(list.contains("\naurora/") && list.contains("\noffer.pdf"), "{list}");
        assert_eq!(listed(&work.join("aurora"), home.path()), "~/work/aurora/ is empty.");
    }

    #[test]
    fn what_programs_keep_for_themselves_is_left_out() {
        for path in ["app/node_modules/x/readme.md", "Library/Caches/x", "app/.git/config"] {
            assert!(is_of_programs(Path::new(path)), "{path}");
        }
        for path in ["work/aurora/readme.md", "Library/Mobile Documents/com~apple~CloudDocs/offer.pdf"] {
            assert!(!is_of_programs(Path::new(path)), "{path}");
        }
    }
}
