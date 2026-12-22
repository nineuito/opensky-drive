//! Says each text into a WAV file and prints how long it took:
//! `cargo run --release -p osd-speech --example speak -- MODELS_FOLDER STYLE OUTPUT_FOLDER TEXT...`

#[cfg(target_os = "macos")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use osd_speech::files;
    use osd_speech::language::Language;
    use osd_speech::pieces::pieces;
    use osd_speech::voice::{SAMPLE_RATE, Voice};
    use std::io::Write as _;
    use std::path::Path;
    use std::time::Instant;

    let mut arguments = std::env::args().skip(1);
    let folder = arguments.next().ok_or("give the models folder first")?;
    let style = arguments.next().ok_or("give the voice's style second")?;
    let output = arguments.next().ok_or("give the output folder third")?;
    let started = Instant::now();
    let voice = Voice::load(&Path::new(&folder).join(files::VOICE), &style)?;
    voice.speak("Готово.", Language::Ukrainian)?;
    let mut out = std::io::stdout().lock();
    writeln!(out, "loaded in {} ms", started.elapsed().as_millis())?;
    let mut language = Language::default();
    for (number, text) in arguments.enumerate() {
        let mut sound = Vec::new();
        let started = Instant::now();
        let mut first = None;
        for piece in pieces(&text) {
            language = Language::of(&piece, language);
            sound.extend(voice.speak(&piece, language)?);
            first.get_or_insert_with(|| started.elapsed().as_millis());
        }
        let path = Path::new(&output).join(format!("{style}-{:02}.wav", number + 1));
        std::fs::write(&path, wav(&sound, SAMPLE_RATE))?;
        writeln!(
            out,
            "{} ms to the first sound, {} ms in all\t{:.1} s\t{}\t{text}",
            first.unwrap_or_default(),
            started.elapsed().as_millis(),
            sound.len() as f32 / SAMPLE_RATE as f32,
            path.display()
        )?;
    }
    Ok(())
}

/// The samples as a 16-bit mono WAV file.
#[cfg(target_os = "macos")]
fn wav(sound: &[f32], rate: usize) -> Vec<u8> {
    let size = |bytes: usize| u32::try_from(bytes).unwrap_or(u32::MAX).to_le_bytes();
    let data: Vec<u8> =
        sound.iter().flat_map(|sample| ((sample.clamp(-1.0, 1.0) * 32_767.0) as i16).to_le_bytes()).collect();
    [
        b"RIFF".as_slice(),
        &size(36 + data.len()),
        b"WAVEfmt ",
        &size(16),
        &[1, 0, 1, 0],
        &size(rate),
        &size(rate * 2),
        &[2, 0, 16, 0],
        b"data",
        &size(data.len()),
        &data,
    ]
    .concat()
}

#[cfg(not(target_os = "macos"))]
fn main() {}
