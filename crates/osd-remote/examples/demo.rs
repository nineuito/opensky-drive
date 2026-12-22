//! Serves the phone's page with pictures from files in place of the screens, and an assistant
//! that only pretends, to work on the page: `cargo run -p osd-remote --example demo -- PICTURE.bmp...`
//!
//! Every picture is a display. `sips -s format bmp picture.png --out picture.bmp` makes one.
//! With `--tunnel` the page can also be opened on the person's other devices.

use osd_capture::{PixelLayout, Pixels, Region};
use osd_command::Command;
use osd_remote::{
    AccessKey, Desk, DisplayInfo, Entrance, Hub, PORT, Server, Speaker, State, View, close_tunnels, link,
};
use std::error::Error;
use std::io::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::sleep;
use std::time::Duration;

/// How long the pretended assistant takes for each step.
const STEP: Duration = Duration::from_millis(900);
/// How long to wait for the way in from the other devices.
const PATIENCE: Duration = Duration::from_secs(20);
/// The side of the mark a click leaves, in pixels of the file.
const MARK: usize = 24;

struct Picture {
    width: usize,
    height: usize,
    /// Blue, green, red and an unused byte for each pixel, from the top left.
    data: Vec<u8>,
}

impl Picture {
    /// Reads a BMP file with 24 or 32 bits a pixel.
    fn read(path: &str) -> Result<Self, Box<dyn Error>> {
        let file = std::fs::read(path)?;
        let number = |at: usize| -> Result<i32, Box<dyn Error>> {
            Ok(i32::from_le_bytes(file.get(at..at + 4).ok_or("the file is too short")?.try_into()?))
        };
        let (start, width, rows) = (number(10)? as usize, number(18)? as usize, number(22)?);
        let height = rows.unsigned_abs() as usize;
        let pixel_bytes = usize::from(u16::from_le_bytes([file[28], file[29]])) / 8;
        let row_bytes = (width * pixel_bytes).next_multiple_of(4);
        let mut data = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            // Rows stand from the bottom up unless the height is negative.
            let y = if rows > 0 { height - 1 - y } else { y };
            let row = &file[start + y * row_bytes..][..width * pixel_bytes];
            for pixel in row.chunks_exact(pixel_bytes) {
                data.extend([pixel[0], pixel[1], pixel[2], 255]);
            }
        }
        Ok(Self { width, height, data })
    }

    fn mark(&mut self, x: f64, y: f64) {
        let (left, top) = (x as usize, y as usize);
        for y in top..(top + MARK).min(self.height) {
            for x in left..(left + MARK).min(self.width) {
                self.data[(y * self.width + x) * 4..][..3].copy_from_slice(&[255, 123, 47]);
            }
        }
    }

    fn part(&self, region: Region, width: usize) -> Pixels {
        let (across, down) = (region.right - region.left, region.bottom - region.top);
        let width = width.min(across as usize);
        let height = (width as f64 * down / across).round() as usize;
        let mut data = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            for x in 0..width {
                let from_x = (region.left + x as f64 * across / width as f64) as usize;
                let from_y = (region.top + y as f64 * down / height as f64) as usize;
                let at = (from_y.min(self.height - 1) * self.width + from_x.min(self.width - 1)) * 4;
                data.extend(&self.data[at..at + 4]);
            }
        }
        Pixels { layout: PixelLayout { width, height, bytes_per_row: width * 4, bytes_per_pixel: 4 }, data }
    }
}

struct DemoDesk {
    pictures: Mutex<Vec<Picture>>,
    hub: Arc<Hub>,
    /// Goes up with every request and every stop, so an earlier one ends.
    turn: Arc<AtomicU64>,
}

impl Desk for DemoDesk {
    fn look(&self, view: &View) -> Result<Pixels, String> {
        let pictures = self.pictures.lock().unwrap_or_else(PoisonError::into_inner);
        let picture = pictures.get(view.display as usize - 1).ok_or("There is no such display.")?;
        let whole =
            Region { left: 0.0, top: 0.0, right: picture.width as f64, bottom: picture.height as f64 };
        Ok(picture.part(view.region.unwrap_or(whole), view.width as usize))
    }

    fn ask(&self, text: String) {
        let turn = self.turn.fetch_add(1, Ordering::SeqCst) + 1;
        let (hub, current) = (Arc::clone(&self.hub), Arc::clone(&self.turn));
        hub.say(Speaker::Person, &text);
        std::thread::spawn(move || {
            let reply = "Відкрив пошту. Останній лист від Марти: договір готовий, треба підпис до п'ятниці.";
            let steps = [State::Thinking, State::Acting, State::Acting, State::Speaking];
            for state in steps {
                if current.load(Ordering::SeqCst) != turn {
                    return;
                }
                hub.set_state(state);
                sleep(STEP);
            }
            for (end, _) in reply.match_indices(' ') {
                if current.load(Ordering::SeqCst) != turn {
                    return;
                }
                hub.set_reply(&reply[..end]);
                sleep(STEP / 12);
            }
            hub.say(Speaker::Assistant, reply);
            hub.set_state(State::Idle);
        });
    }

    fn stop(&self) {
        self.turn.fetch_add(1, Ordering::SeqCst);
        self.hub.say(Speaker::Assistant, "Зупинився.");
        self.hub.set_state(State::Idle);
    }

    fn act(&self, command: Command) -> Result<(), String> {
        let mut out = std::io::stdout().lock();
        writeln!(out, "{command:?}").map_err(|error| error.to_string())?;
        if let Command::Click { at: Some(at), .. } = command {
            let mut pictures = self.pictures.lock().unwrap_or_else(PoisonError::into_inner);
            let picture = pictures.get_mut(at.display() as usize - 1).ok_or("There is no such display.")?;
            picture.mark(at.in_picture().x, at.y);
        }
        Ok(())
    }

    fn on_watched(&self, is_watched: bool) {
        // Nothing depends on this line.
        let _ = writeln!(std::io::stdout(), "watched: {is_watched}");
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let (flags, files): (Vec<_>, Vec<_>) =
        std::env::args().skip(1).partition(|argument| argument.starts_with("--"));
    let pictures: Vec<Picture> = files.iter().map(|path| Picture::read(path)).collect::<Result<_, _>>()?;
    let hub = Arc::new(Hub::default());
    let displays = pictures.iter().zip(1..).map(|(picture, number)| DisplayInfo {
        number,
        name: if number == 1 { "MacBook".to_owned() } else { "iPad".to_owned() },
        width: picture.width as f64,
        height: picture.height as f64,
    });
    hub.set_displays(displays.collect());
    hub.set_state(State::Idle);
    let desk =
        DemoDesk { pictures: Mutex::new(pictures), hub: Arc::clone(&hub), turn: Arc::new(AtomicU64::new(0)) };
    let key = AccessKey::generate()?;
    let _server = Server::start(Arc::new(desk), hub, key.clone())?;
    writeln!(std::io::stdout(), "{}", link(&format!("http://localhost:{PORT}"), &key))?;
    let entrance = flags.iter().any(|flag| flag == "--tunnel").then(|| Entrance::open(PORT));
    if let Some(entrance) = &entrance {
        writeln!(std::io::stdout(), "{}", link(&entrance.address(PATIENCE)?, &key))?;
    }
    // Until the person presses Return.
    std::io::stdin().read_line(&mut String::new())?;
    close_tunnels();
    Ok(())
}
