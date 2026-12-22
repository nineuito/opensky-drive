//! What on this Mac has a name the person may say: its apps, its folders, and what they wrote down
//! in the settings. The recogniser writes such names down by ear, so when something said sounds
//! like one of them, the model is told what it probably is.

use crate::names_setting;
use osd_engine::local::names::{Named, Names};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How old the names may be before they are read again.
const FRESH: Duration = Duration::from_secs(300);
/// The most names told of one phrase.
const MOST_TOLD: usize = 3;
/// How deep below the home folder folders are looked for.
const DEPTH: usize = 3;
/// The most folders that are listened for.
const MOST_FOLDERS: usize = 800;
/// Folders in the home folder that are known by their names, but not looked into: the system asks
/// the person before an app may read some of them, and the others hold no projects.
const CLOSED: [&str; 9] =
    ["Applications", "Desktop", "Documents", "Downloads", "Library", "Movies", "Music", "Pictures", "Public"];
/// What a folder has in it when it is a project: the folders inside are its parts, not names.
const SIGNS_OF_A_PROJECT: [&str; 6] =
    [".git", "package.json", "Cargo.toml", "pyproject.toml", "go.mod", "composer.json"];

/// What the model is told that a folder is, before its path.
pub const FOLDER: &str = "the folder ";

/// The names on this Mac. They are read in the background, and again once they are old.
#[derive(Default)]
pub struct KnownNames {
    names: Mutex<Arc<Names>>,
    read_at: Mutex<Option<Instant>>,
}

impl KnownNames {
    /// Reads the names in the background.
    pub fn read(self: &Arc<Self>) {
        *lock(&self.read_at) = Some(Instant::now());
        let this = Arc::clone(self);
        std::thread::spawn(move || {
            let names = Arc::new(Names::new(on_this_mac()));
            *lock(&this.names) = names;
        });
    }

    /// The names as they were read last.
    pub fn names(self: &Arc<Self>) -> Arc<Names> {
        if lock(&self.read_at).is_none_or(|read_at| read_at.elapsed() > FRESH) {
            self.read();
        }
        Arc::clone(&lock(&self.names))
    }
}

/// The value is whole even if a thread stopped while it held the lock.
fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the model is told about the names in `said`, if any are heard there.
pub fn note(names: &Names, said: &str) -> Option<String> {
    let heard = names.heard_in(said).into_iter().filter_map(|found| {
        // The model knows an app by its own name.
        let is_news = |named: &&Named| named.what != app(found.said);
        let meant: Vec<&str> =
            found.meant.iter().copied().filter(is_news).map(|named| named.what.as_str()).collect();
        (!meant.is_empty()).then(|| format!("\"{}\" may be {}", found.said, meant.join(" or ")))
    });
    let told: Vec<String> = heard.take(MOST_TOLD).collect();
    (!told.is_empty()).then(|| format!("By its sound, {}.", told.join("; ")))
}

/// Everything on this Mac that has a name.
pub fn on_this_mac() -> Vec<Named> {
    let home = std::env::var_os("HOME").map(PathBuf::from).filter(|home| home.is_absolute());
    let own = names_setting::load();
    let own = own.lines().map(str::trim).filter(|name| !name.is_empty());
    let mut names: Vec<Named> =
        own.map(|name| Named { name: name.to_owned(), what: format!("the name \"{name}\"") }).collect();
    names.extend(apps(home.as_deref()));
    names.extend(home.iter().flat_map(|home| folders(home)));
    names
}

fn app(name: &str) -> String {
    format!("the app {name}")
}

/// The apps that can be opened by name. Those that come with the Mac are left out: the model knows
/// them, and many are called by ordinary words, such as Screenshot.
fn apps(home: Option<&Path>) -> Vec<Named> {
    let mut names: Vec<String> = crate::batch::app_folders(home)
        .iter()
        .filter(|folder| !folder.starts_with("/System"))
        .filter_map(|folder| std::fs::read_dir(folder).ok())
        .flat_map(|entries| entries.flatten())
        .filter_map(|entry| Some(entry.file_name().to_str()?.strip_suffix(".app")?.to_owned()))
        .collect();
    names.sort();
    names.dedup();
    names
        .iter()
        .flat_map(|name| {
            let named = |spoken: String| Named { name: spoken, what: app(name) };
            std::iter::once(named(name.clone())).chain(short_name(name).map(named))
        })
        .collect()
}

/// What an app with a long name is called: "VS Code" for Visual Studio Code.
fn short_name(name: &str) -> Option<String> {
    let words: Vec<&str> = name.split_whitespace().collect();
    let (last, first) = words.split_last().filter(|(_, first)| first.len() >= 2)?;
    let initials: String = first.iter().filter_map(|word| word.chars().next()).collect();
    Some(format!("{} {last}", initials.to_uppercase()))
}

/// The folders of the person that may be asked for by name.
fn folders(home: &Path) -> Vec<Named> {
    let Ok(disk) = home.metadata().map(|about| about.dev()) else { return Vec::new() };
    let mut names = Vec::new();
    // Level by level, so that the ones nearest to the home folder are not left out.
    let mut level = vec![home.to_owned()];
    for depth in 0..DEPTH {
        let mut next = Vec::new();
        for folder in &level {
            for (name, path) in folders_in(folder, disk) {
                if names.len() >= MOST_FOLDERS {
                    return names;
                }
                let shown = path.strip_prefix(home).unwrap_or(&path).display().to_string();
                let is_closed = depth == 0 && CLOSED.contains(&name.as_str());
                names.push(Named { name, what: format!("{FOLDER}~/{shown}") });
                if !is_closed && !is_project(&path) {
                    next.push(path);
                }
            }
        }
        level = next;
    }
    names
}

/// The folders in `folder` that are on the same disk: a network disk may be slow to answer, and
/// the system asks the person before an app may read it.
fn folders_in(folder: &Path, disk: u64) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut folders: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok().filter(|name| !name.starts_with('.'))?;
            let about = entry.metadata().ok()?;
            (about.is_dir() && about.dev() == disk && name != "node_modules").then(|| (name, entry.path()))
        })
        .collect();
    folders.sort();
    folders
}

fn is_project(folder: &Path) -> bool {
    SIGNS_OF_A_PROJECT.iter().any(|sign| folder.join(sign).exists())
}

#[cfg(test)]
mod tests {
    use super::{Named, Names, folders, note, short_name};
    use std::fs;

    fn named(name: &str, what: &str) -> Named {
        Named { name: name.to_owned(), what: what.to_owned() }
    }

    #[test]
    fn the_model_is_told_what_a_name_may_be() {
        let names = Names::new(vec![
            named("Safari", "the app Safari"),
            named("aurora-landing", "the folder ~/work/aurora-landing"),
            named("aurora-api", "the folder ~/work/aurora-api"),
        ]);
        assert_eq!(
            note(&names, "Открой аврора лендинг в сафари").as_deref(),
            Some(
                "By its sound, \"аврора лендинг\" may be the folder ~/work/aurora-landing; \"сафари\" may be the app Safari."
            )
        );
        assert_eq!(
            note(&names, "зайди в аврору").as_deref(),
            Some(
                "By its sound, \"аврору\" may be the folder ~/work/aurora-api or the folder ~/work/aurora-landing."
            )
        );
        assert_eq!(note(&names, "Котра година?"), None);
        assert_eq!(note(&names, "Open Safari"), None, "nothing new");
    }

    #[test]
    fn a_long_name_of_an_app_has_a_short_one() {
        assert_eq!(short_name("Visual Studio Code").as_deref(), Some("VS Code"));
        assert_eq!(short_name("Google Chrome"), None);
        assert_eq!(short_name("Safari"), None);
    }

    #[test]
    fn folders_are_found_but_not_the_parts_of_projects_nor_what_is_guarded() {
        let home = tempfile::tempdir().expect("a folder");
        for folder in [
            "work/aurora/src",
            "work/clients/nightingale",
            "work/aurora/.git",
            "Documents/secret",
            ".hidden/inside",
        ] {
            fs::create_dir_all(home.path().join(folder)).expect("a folder");
        }
        fs::write(home.path().join("work/notes.txt"), "").expect("a file");
        let found: Vec<String> = folders(home.path()).into_iter().map(|named| named.what).collect();
        assert_eq!(
            found,
            [
                "the folder ~/Documents",
                "the folder ~/work",
                "the folder ~/work/aurora",
                "the folder ~/work/clients",
                "the folder ~/work/clients/nightingale",
            ]
        );
    }
}
