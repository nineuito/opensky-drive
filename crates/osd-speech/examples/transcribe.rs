//! Transcribes 16 kHz mono WAV files and prints how long each took, to measure the recogniser:
//! `cargo run --release -p osd-speech --example transcribe -- MODEL_FOLDER FILE...`

#[cfg(target_os = "macos")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::io::Write as _;
    let mut arguments = std::env::args().skip(1);
    let folder = arguments.next().ok_or("give the model folder first")?;
    let started = std::time::Instant::now();
    let recogniser = osd_speech::parakeet::Parakeet::load(folder.as_ref())?;
    let mut out = std::io::stdout().lock();
    writeln!(out, "loaded in {} ms", started.elapsed().as_millis())?;
    let mut is_first = true;
    for path in arguments {
        let samples = samples(&std::fs::read(&path)?);
        if std::mem::take(&mut is_first) {
            recogniser.transcribe(&samples)?;
        }
        let started = std::time::Instant::now();
        let transcript = recogniser.transcribe(&samples)?;
        let took = started.elapsed().as_millis();
        let seconds = samples.len() as f32 / osd_speech::parakeet::SAMPLE_RATE as f32;
        writeln!(out, "{took}\t{seconds:.1}\t{path}\t{}", transcript.text)?;
    }
    Ok(())
}

/// The samples of a 16-bit WAV file.
#[cfg(target_os = "macos")]
fn samples(file: &[u8]) -> Vec<f32> {
    let start = file.windows(4).position(|name| name == b"data").map_or(file.len(), |at| at + 8);
    file[start.min(file.len())..]
        .as_chunks()
        .0
        .iter()
        .map(|pair| f32::from(i16::from_le_bytes(*pair)) / 32_768.0)
        .collect()
}

#[cfg(not(target_os = "macos"))]
fn main() {}
