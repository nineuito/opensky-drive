//! Plays 16 kHz mono WAV files to the listener as a microphone would, in real time, and prints
//! how long after the last sound of each its words came. With `--at-once` the files are played
//! as fast as they can be heard, and only the words are printed, to judge accuracy:
//! `cargo run --release -p osd-speech --example listen -- MODELS_FOLDER [--at-once] FILE...`

#[cfg(target_os = "macos")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use osd_speech::listener::{Heard, Listener, Models};
    use std::io::Write as _;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    /// Samples in 20 ms of the microphone's sound.
    const CHUNK: usize = 480;
    const CHUNK_TIME: Duration = Duration::from_millis(20);
    /// With `--at-once`, a file is over when nothing was heard for this long after a turn.
    const QUIET: Duration = Duration::from_millis(1_500);
    /// The longest a turn is waited for.
    const TURN: Duration = Duration::from_secs(15);

    let mut arguments = std::env::args().skip(1).peekable();
    let folder = arguments.next().ok_or("give the models folder first")?;
    let is_at_once = arguments.next_if(|argument| argument == "--at-once").is_some();
    let (sender, heard) = mpsc::channel();
    let started = Instant::now();
    let listener = Listener::start(Models::inside(folder.as_ref()), move |event| {
        // The receiver lives as long as `main`.
        let _ = sender.send((Instant::now(), event));
    })?;
    let mut out = std::io::stdout().lock();
    writeln!(out, "loaded in {} ms", started.elapsed().as_millis())?;
    for path in arguments {
        let sound = microphone_sound(&std::fs::read(&path)?);
        let last_sound = sound.iter().rposition(|sample| sample.unsigned_abs() > 600).unwrap_or(0);
        let started = Instant::now();
        let mut next = started;
        for chunk in sound.chunks(CHUNK).chain(std::iter::repeat_n([0; CHUNK].as_slice(), 100)) {
            if !is_at_once {
                next += CHUNK_TIME;
                std::thread::sleep(next.saturating_duration_since(Instant::now()));
            }
            listener.hear(chunk.to_vec());
        }
        if is_at_once {
            let mut said = Vec::new();
            let mut wait = TURN;
            while let Ok((_, event)) = heard.recv_timeout(wait) {
                wait = match event {
                    Heard::Started | Heard::Paused { .. } | Heard::Resumed => TURN,
                    Heard::Ended { words } => {
                        said.push(words);
                        QUIET
                    }
                };
            }
            let seconds = sound.len() as f64 / 24_000.0;
            writeln!(out, "0\t{seconds:.1}\t{path}\t{}", said.join(" "))?;
            continue;
        }
        let ended = started + Duration::from_secs_f64(last_sound as f64 / 24_000.0);
        while let Ok((at, event)) = heard.try_recv() {
            match event {
                Heard::Started => writeln!(out, "{path}\tstarted")?,
                Heard::Paused { words } => {
                    let delay = at.saturating_duration_since(ended).as_millis();
                    writeln!(out, "{path}\t{delay} ms after the last sound, a pause\t{words}")?;
                }
                Heard::Resumed => writeln!(out, "{path}\twent on")?,
                Heard::Ended { words } => {
                    let delay = at.saturating_duration_since(ended).as_millis();
                    writeln!(out, "{path}\t{delay} ms after the last sound\t{words}")?;
                }
            }
        }
    }
    Ok(())
}

/// A 16-bit 16 kHz WAV file as the microphone's 24 kHz: each pair of samples becomes three.
#[cfg(target_os = "macos")]
fn microphone_sound(file: &[u8]) -> Vec<i16> {
    let start = file.windows(4).position(|name| name == b"data").map_or(file.len(), |at| at + 8);
    let samples: Vec<f32> = file[start.min(file.len())..]
        .as_chunks()
        .0
        .iter()
        .map(|pair| f32::from(i16::from_le_bytes(*pair)))
        .collect();
    (0..samples.len() * 3 / 2)
        .map(|at| {
            let position = at as f32 * 2.0 / 3.0;
            let index = position as usize;
            let next = samples.get(index + 1).copied().unwrap_or(0.0);
            (samples[index] + (next - samples[index]) * position.fract()) as i16
        })
        .collect()
}

#[cfg(not(target_os = "macos"))]
fn main() {}
