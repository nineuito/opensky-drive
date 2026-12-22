//! Which files `open /PATH` may open: those that are only shown. Anything macOS would run or
//! install when it is opened is left to the person.

use std::path::{Path, PathBuf};

/// Endings of the files that are shown in an app, played or edited.
const SHOWN: [&str; 58] = [
    "pdf", "txt", "text", "md", "markdown", "rtf", "rtfd", "log", "csv", "tsv", "json", "yaml", "yml",
    "toml", "doc", "docx", "odt", "pages", "xls", "xlsx", "ods", "numbers", "ppt", "pptx", "odp", "key",
    "epub", "png", "jpg", "jpeg", "gif", "heic", "heif", "webp", "tif", "tiff", "bmp", "psd", "ai", "sketch",
    "fig", "mp4", "mov", "m4v", "mkv", "avi", "webm", "mp3", "m4a", "wav", "aac", "flac", "aiff", "drawio",
    "xmind", "srt", "vtt", "ics",
];

/// The file or folder `text` names, with its links followed, when it may be opened.
/// `is_package` tells whether a folder is shown as one file, as apps are.
///
/// # Errors
/// Returns a message for the model when there is no such file or it would do more than show.
pub fn openable(
    text: &str,
    home: Option<&Path>,
    is_package: impl Fn(&Path) -> bool,
) -> Result<PathBuf, String> {
    let path = match (text.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(text),
    };
    let real = path.canonicalize().map_err(|_| {
        "there is no such file or folder; it may have been moved or renamed, so look for it in Finder"
            .to_owned()
    })?;
    let is_shown = |path: &Path| {
        path.extension()
            .and_then(|ending| ending.to_str())
            .is_some_and(|ending| SHOWN.iter().any(|shown| shown.eq_ignore_ascii_case(ending)))
    };
    let is_plain_folder = real.is_dir() && !is_package(&real);
    if is_plain_folder || is_shown(&real) {
        return Ok(real);
    }
    Err("only folders, documents, pictures, sound and video are opened by path; if the person asked for this file, open its folder and let them decide".to_owned())
}

#[cfg(test)]
mod tests {
    use super::openable;
    use std::fs;
    use std::path::Path;

    fn is_app(path: &Path) -> bool {
        path.extension().is_some_and(|ending| ending == "app" || ending == "pages")
    }

    #[test]
    fn documents_and_folders_open_and_what_would_run_does_not() {
        let home = tempfile::tempdir().expect("a folder");
        let home = home.path().canonicalize().expect("its real path");
        for folder in ["Tool.app", "Лист.pages", "Договори"] {
            fs::create_dir(home.join(folder)).expect("a folder");
        }
        for file in ["Договір 1.PDF", "run.command", "script.py", "page.html", "no ending"] {
            fs::write(home.join(file), "").expect("a file");
        }
        std::os::unix::fs::symlink(home.join("run.command"), home.join("innocent.pdf")).expect("a link");
        let open = |name: &str| openable(&home.join(name).display().to_string(), None, is_app);
        for name in ["Договір 1.PDF", "Договори", "Лист.pages"] {
            assert_eq!(open(name), Ok(home.join(name)));
        }
        for name in ["Tool.app", "run.command", "script.py", "page.html", "no ending", "innocent.pdf"] {
            assert!(open(name).is_err_and(|reason| reason.contains("by path")), "{name}");
        }
        assert!(openable("/bin/sh", None, is_app).is_err());
        assert!(open("missing.pdf").is_err_and(|reason| reason.contains("no such file")));
        assert_eq!(openable("~/Договори", Some(&home), is_app), Ok(home.join("Договори")));
    }
}
