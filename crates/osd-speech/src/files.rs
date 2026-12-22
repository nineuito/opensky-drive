//! The files of the models that hear and speak, and fetching the ones that are not on this Mac
//! yet. They come from Hugging Face in the state they were chosen in, and each is compared with
//! the checksum it had then.

use crate::SpeechError;
use sha2::{Digest, Sha256};
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::mem::MaybeUninit;
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The folder of the speech recogniser.
pub const RECOGNISER: &str = "parakeet-v3";
/// The folder of the voice detector.
pub const VOICE_DETECTOR: &str = "silero-v6";
/// The folder of the voice.
pub const VOICE: &str = "supertonic-3";

/// A model as it is published.
struct Source {
    repository: &'static str,
    commit: &'static str,
    /// The folder it is kept in.
    folder: &'static str,
    /// The checksum, the size and the path of each of its files, one to a line.
    files: &'static str,
}

const SOURCES: [Source; 3] = [
    Source {
        repository: "FluidInference/parakeet-tdt-0.6b-v3-coreml",
        commit: "7dd20fe6b1797d35f5e3307e8b1732d9a178edfe",
        folder: RECOGNISER,
        files: include_str!("../models/parakeet-v3.txt"),
    },
    Source {
        repository: "FluidInference/silero-vad-coreml",
        commit: "b419383c55c110e2c9271fa6ee0ea83d03c70d96",
        folder: VOICE_DETECTOR,
        files: include_str!("../models/silero-v6.txt"),
    },
    Source {
        repository: "FluidInference/supertonic-3-coreml",
        commit: "2b5b939dfa1bca362c5212dcafeb8aadde90b1bc",
        folder: VOICE,
        files: include_str!("../models/supertonic-3.txt"),
    },
];

/// How much is asked for at once. What was got of a file is kept, so a connection that breaks
/// costs no more than this.
const PIECE: u64 = 8 << 20;
/// How long a piece may take.
const PATIENCE: Duration = Duration::from_secs(120);
/// The pause before a piece that did not come is asked for again.
const PAUSE: Duration = Duration::from_secs(3);
/// This many failures without anything new in between are not going to pass.
const MOST_FAILURES: u32 = 20;
/// Space to leave on the disk: macOS also keeps a prepared copy of each model.
const SPARE: u64 = 500_000_000;

/// How much of what was missing is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// Bytes fetched so far.
    pub done: u64,
    /// Bytes to fetch in all.
    pub total: u64,
}

/// One file of a model.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ModelFile {
    address: String,
    /// Its place in the folder of all models.
    path: PathBuf,
    size: u64,
    checksum: String,
}

fn files_of(source: &Source) -> impl Iterator<Item = ModelFile> {
    source.files.lines().filter_map(|line| {
        let mut parts = line.splitn(3, ' ');
        let (checksum, size, path) = (parts.next()?, parts.next()?.parse().ok()?, parts.next()?);
        Some(ModelFile {
            address: format!("https://huggingface.co/{}/resolve/{}/{path}", source.repository, source.commit),
            path: Path::new(source.folder).join(path),
            size,
            checksum: checksum.to_owned(),
        })
    })
}

fn missing(folder: &Path) -> Vec<ModelFile> {
    let is_there = |file: &ModelFile| {
        fs::metadata(folder.join(&file.path)).is_ok_and(|found| found.is_file() && found.len() == file.size)
    };
    SOURCES.iter().flat_map(files_of).filter(|file| !is_there(file)).collect()
}

/// How many bytes are to be fetched before the models in `folder` are complete.
pub fn missing_bytes(folder: &Path) -> u64 {
    missing(folder).iter().map(|file| file.size).sum()
}

/// Fetches what `folder` lacks of the models. Nothing is asked for when they are complete. What
/// an earlier try got is kept and used.
///
/// # Errors
/// Returns an error when the disk is too full or the files do not come after many tries.
pub fn fetch(folder: &Path, on_progress: &mut dyn FnMut(Progress)) -> Result<(), SpeechError> {
    let files = missing(folder);
    if files.is_empty() {
        return Ok(());
    }
    let disk_error = |error: io::Error| SpeechError::Fetching(error.to_string());
    fs::create_dir_all(folder).map_err(disk_error)?;
    let needed = files.iter().map(|file| file.size).sum::<u64>() + SPARE;
    let free = free_space(folder).map_err(disk_error)?;
    if free < needed {
        return Err(SpeechError::NoRoom { needed: needed / 1_000_000, free: free / 1_000_000 });
    }
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(PATIENCE)).build().into();
    let get = |address: &str, range: Range<u64>| get(&agent, address, range);
    Fetcher { folder, get: &get, piece: PIECE, pause: PAUSE }.fetch(&files, on_progress)
}

/// The bytes at `address` within `range`.
fn get(agent: &ureq::Agent, address: &str, range: Range<u64>) -> Result<Vec<u8>, String> {
    let mut answer = agent
        .get(address)
        .header("User-Agent", "openskydrive")
        .header("Range", format!("bytes={}-{}", range.start, range.end - 1))
        .call()
        .map_err(|error| error.to_string())?;
    let is_part = answer.status().as_u16() == 206;
    let length = range.end - range.start;
    let bytes = answer.body_mut().with_config().limit(length + 1).read_to_vec();
    let bytes = bytes.map_err(|error| error.to_string())?;
    // A small file may come whole although a range was asked for.
    if bytes.len() as u64 != length || !(is_part || range.start == 0) {
        return Err("the service sent something else than it was asked for".to_owned());
    }
    Ok(bytes)
}

/// Bytes free on the disk `folder` is on.
fn free_space(folder: &Path) -> io::Result<u64> {
    let path = CString::new(folder.as_os_str().as_bytes())?;
    let mut disk = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` ends with a null byte and `disk` has room for what is written there.
    if unsafe { libc::statvfs(path.as_ptr(), disk.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call succeeded, so it filled in all of it.
    let disk = unsafe { disk.assume_init() };
    Ok(u64::from(disk.f_bavail) * disk.f_frsize)
}

/// Why a file is not there yet.
#[derive(Debug)]
enum Trouble {
    /// It may come at the next try.
    Passing(String),
    /// It cannot be kept.
    Disk(io::Error),
}

impl From<io::Error> for Trouble {
    fn from(error: io::Error) -> Self {
        Self::Disk(error)
    }
}

/// Gets a range of the bytes at an address, or says why not.
type Get<'a> = &'a dyn Fn(&str, Range<u64>) -> Result<Vec<u8>, String>;

struct Fetcher<'a> {
    folder: &'a Path,
    get: Get<'a>,
    piece: u64,
    pause: Duration,
}

impl Fetcher<'_> {
    fn fetch(&self, files: &[ModelFile], on_progress: &mut dyn FnMut(Progress)) -> Result<(), SpeechError> {
        let total = files.iter().map(|file| file.size).sum();
        let (mut settled, mut furthest, mut failures) = (0, 0, 0);
        for file in files {
            loop {
                let before = furthest;
                let fetched = self.fetch_one(file, &mut |have| {
                    furthest = furthest.max(settled + have);
                    on_progress(Progress { done: settled + have, total });
                });
                let reason = match fetched {
                    Ok(()) => break,
                    Err(Trouble::Passing(reason)) => reason,
                    Err(Trouble::Disk(error)) => return Err(SpeechError::Fetching(error.to_string())),
                };
                failures = if furthest > before { 1 } else { failures + 1 };
                tracing::warn!(reason, file = %file.path.display(), "a piece of a speech model did not come");
                if failures >= MOST_FAILURES {
                    return Err(SpeechError::Fetching(reason));
                }
                std::thread::sleep(self.pause);
            }
            settled += file.size;
        }
        Ok(())
    }

    /// Fetches one file next to its place and moves it there once it is whole. `on_have` is told
    /// how much of it there is.
    fn fetch_one(&self, file: &ModelFile, on_have: &mut dyn FnMut(u64)) -> Result<(), Trouble> {
        let place = self.folder.join(&file.path);
        let part = place.with_added_extension("part");
        if let Some(parent) = place.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut output = OpenOptions::new().create(true).read(true).append(true).open(&part)?;
        let mut checksum = Sha256::new();
        let mut have = take_in(&mut output, &mut checksum)?;
        on_have(have);
        while have < file.size {
            let range = have..(have + self.piece).min(file.size);
            let bytes = (self.get)(&file.address, range).map_err(Trouble::Passing)?;
            output.write_all(&bytes)?;
            checksum.update(&bytes);
            have += bytes.len() as u64;
            on_have(have);
        }
        let checksum: String = checksum.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
        if checksum != file.checksum {
            fs::remove_file(&part)?;
            return Err(Trouble::Passing("it arrived damaged".to_owned()));
        }
        output.sync_all()?;
        fs::rename(&part, &place)?;
        Ok(())
    }
}

/// Adds what `file` holds to the checksum, and gives its length.
fn take_in(file: &mut File, checksum: &mut Sha256) -> io::Result<u64> {
    let mut buffer = vec![0; 1 << 20];
    let mut length = 0;
    loop {
        match file.read(&mut buffer)? {
            0 => return Ok(length),
            count => {
                checksum.update(&buffer[..count]);
                length += count as u64;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    const PIECE: u64 = 4;

    fn file(path: &str, content: &[u8]) -> ModelFile {
        ModelFile {
            address: path.to_owned(),
            path: PathBuf::from(path),
            size: content.len() as u64,
            checksum: Sha256::digest(content).iter().map(|byte| format!("{byte:02x}")).collect(),
        }
    }

    fn fetch(folder: &Path, files: &[ModelFile], get: Get) -> (Result<(), SpeechError>, Vec<u64>) {
        let mut told = Vec::new();
        let fetcher = Fetcher { folder, get, piece: PIECE, pause: Duration::ZERO };
        let result = fetcher.fetch(files, &mut |progress| told.push(progress.done));
        (result, told)
    }

    fn part_of(content: &[u8], range: Range<u64>) -> Vec<u8> {
        content[range.start as usize..range.end as usize].to_vec()
    }

    #[test]
    fn every_file_named_in_the_lists_has_a_checksum_a_size_and_an_address() {
        let files: Vec<ModelFile> = SOURCES.iter().flat_map(files_of).collect();
        let lines: usize = SOURCES.iter().map(|source| source.files.lines().count()).sum();
        assert_eq!((files.len(), lines), (53, 53));
        assert_eq!(files.iter().map(|file| file.size).sum::<u64>(), 771_705_518);
        assert!(files.iter().all(|file| file.checksum.len() == 64));
        assert_eq!(
            files[19].address,
            "https://huggingface.co/FluidInference/parakeet-tdt-0.6b-v3-coreml/resolve/7dd20fe6b1797d35f5e3307e8b1732d9a178edfe/parakeet_vocab.json"
        );
        assert_eq!(files[19].path, Path::new("parakeet-v3/parakeet_vocab.json"));
    }

    #[test]
    fn a_broken_connection_costs_only_the_piece_that_did_not_come() {
        let folder = tempfile::tempdir().expect("a folder");
        let (first, second) = (b"0123456789".as_slice(), b"abc".as_slice());
        let files = [file("a/model.bin", first), file("b.json", second)];
        let asked = RefCell::new(Vec::new());
        let get = |address: &str, range: Range<u64>| {
            asked.borrow_mut().push((address.to_owned(), range.start));
            if asked.borrow().len() == 2 {
                return Err("the connection broke".to_owned());
            }
            Ok(part_of(if address == "b.json" { second } else { first }, range))
        };
        let (result, told) = fetch(folder.path(), &files, &get);
        assert_eq!(result, Ok(()));
        let asked = asked.into_inner();
        let asked: Vec<(&str, u64)> = asked.iter().map(|(address, at)| (address.as_str(), *at)).collect();
        assert_eq!(
            asked,
            [("a/model.bin", 0), ("a/model.bin", 4), ("a/model.bin", 4), ("a/model.bin", 8), ("b.json", 0)]
        );
        assert_eq!(told, [0, 4, 4, 8, 10, 10, 13]);
        assert_eq!(fs::read(folder.path().join("a/model.bin")).expect("a file"), first);
        assert_eq!(fs::read(folder.path().join("b.json")).expect("a file"), second);
        assert_eq!(fs::read_dir(folder.path().join("a")).expect("a folder").count(), 1, "no part is left");
    }

    #[test]
    fn what_an_earlier_launch_got_is_used() {
        let folder = tempfile::tempdir().expect("a folder");
        fs::write(folder.path().join("model.bin.part"), b"01234").expect("written");
        let content = b"0123456789";
        let starts = RefCell::new(Vec::new());
        let get = |_: &str, range: Range<u64>| {
            starts.borrow_mut().push(range.start);
            Ok(part_of(content, range))
        };
        assert_eq!(fetch(folder.path(), &[file("model.bin", content)], &get).0, Ok(()));
        assert_eq!(starts.into_inner(), [5, 9]);
        assert_eq!(fs::read(folder.path().join("model.bin")).expect("a file"), content);
    }

    #[test]
    fn a_damaged_file_is_fetched_again_from_its_beginning_and_never_put_in_place() {
        let folder = tempfile::tempdir().expect("a folder");
        let content = b"0123456789";
        let is_damaged = Cell::new(true);
        let get = |_: &str, range: Range<u64>| {
            let mut bytes = part_of(content, range.clone());
            if range.end == content.len() as u64 && is_damaged.replace(false) {
                assert!(!folder.path().join("model.bin").exists());
                bytes[0] = b'x';
            }
            Ok(bytes)
        };
        assert_eq!(fetch(folder.path(), &[file("model.bin", content)], &get).0, Ok(()));
        assert_eq!(fs::read(folder.path().join("model.bin")).expect("a file"), content);
    }

    #[test]
    fn it_is_given_up_when_nothing_more_comes() {
        let folder = tempfile::tempdir().expect("a folder");
        let tries = Cell::new(0);
        let get = |_: &str, range: Range<u64>| {
            tries.set(tries.get() + 1);
            if range.start == 0 { Ok(b"0123".to_vec()) } else { Err("no route to host".to_owned()) }
        };
        let (result, _) = fetch(folder.path(), &[file("model.bin", b"0123456789")], &get);
        assert_eq!(result, Err(SpeechError::Fetching("no route to host".to_owned())));
        assert_eq!(tries.get(), MOST_FAILURES + 1, "the first piece came");
    }

    #[test]
    fn the_disk_has_some_space() {
        assert!(free_space(Path::new("/")).expect("a number") > 0);
        assert!(free_space(Path::new("/no such folder")).is_err());
    }
}
