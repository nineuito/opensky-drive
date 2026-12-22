//! Fetches the models that hear and speak into a folder, as the app does when it first starts:
//! `cargo run -p osd-speech --example fetch -- MODELS_FOLDER`

#[cfg(target_os = "macos")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use osd_speech::files::{Progress, fetch, missing_bytes};
    use std::io::Write as _;
    use std::path::PathBuf;
    use std::time::Instant;

    let folder = PathBuf::from(std::env::args().nth(1).ok_or("give the models folder")?);
    let mut out = std::io::stdout();
    writeln!(out, "{} bytes are missing", missing_bytes(&folder))?;
    let started = Instant::now();
    let mut failure = Ok(());
    let mut tell = |Progress { done, total }| {
        let seconds = started.elapsed().as_secs_f64();
        if let Err(error) = writeln!(out, "{seconds:.1} s: {done} of {total} bytes") {
            failure = Err(error);
        }
    };
    fetch(&folder, &mut tell)?;
    Ok(failure?)
}

#[cfg(not(target_os = "macos"))]
fn main() {}
