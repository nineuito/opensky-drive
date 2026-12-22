//! The way from the person's phone to the server: Tailscale, a private network of the person's
//! own devices. Nobody else can reach the address, and what passes is encrypted from one device
//! to the other.

use serde::Deserialize;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Where the installers of Tailscale put its command.
const PLACES: [&str; 3] = [
    "/usr/local/bin/tailscale",
    "/opt/homebrew/bin/tailscale",
    "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
];

/// How long Tailscale's command may take. It answers at once unless something is wrong with it.
const PATIENCE: Duration = Duration::from_secs(10);
/// The pause between two looks at whether it has answered.
const POLL: Duration = Duration::from_millis(10);

/// The tunnels that are open, one entry for each time one was opened. Held while Tailscale is
/// told of a change, so that opening and closing never overtake each other.
static OPEN: Mutex<Vec<Tunnel>> = Mutex::new(Vec::new());

fn open_tunnels() -> MutexGuard<'static, Vec<Tunnel>> {
    OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Closes every tunnel that is still open. For an app about to exit: Tailscale would keep them,
/// even when the Mac is started anew.
pub fn close_tunnels() {
    let mut open = open_tunnels();
    open.dedup();
    for tunnel in open.drain(..) {
        tunnel.turn_off();
    }
}

/// Why there is no way in from outside.
#[derive(Debug, thiserror::Error)]
pub enum TunnelError {
    /// Tailscale is not on this Mac.
    #[error("Tailscale is not installed. Get it from tailscale.com/download, on this Mac and on the phone.")]
    NotInstalled,
    /// It is installed but not connected.
    #[error("Tailscale is not connected. Open it on this Mac and sign in.")]
    NotConnected,
    /// The person's other devices cannot find this one by its name.
    #[error("Your devices do not know this Mac by name. Turn on MagicDNS at login.tailscale.com, under DNS.")]
    NoName,
    /// Its answer was not understood, or it refused.
    #[error("Tailscale could not pass the page on: {0}")]
    Refused(String),
    /// It took too long.
    #[error("Tailscale does not answer. Quit it on this Mac and open it again.")]
    NoAnswer,
    /// The command could not be run.
    #[error("Tailscale could not be run: {0}")]
    Io(#[from] std::io::Error),
}

/// A port of this Mac, open to the person's other devices until it is closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tunnel {
    command: PathBuf,
    port: u16,
    way: Way,
}

/// How the page is reached.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Way {
    is_secure: bool,
    host: String,
}

impl Way {
    /// The flag that names the port to open.
    fn flag(&self, port: u16) -> String {
        format!("--{}={port}", if self.is_secure { "https" } else { "http" })
    }
}

impl Tunnel {
    /// Lets the person's devices reach `port` of this Mac.
    ///
    /// # Errors
    /// Returns an error when Tailscale is missing, not connected, or refuses.
    pub fn open(port: u16) -> Result<Self, TunnelError> {
        let command = PLACES.iter().map(PathBuf::from).find(|place| place.is_file());
        let command = command.ok_or(TunnelError::NotInstalled)?;
        let way = way(&run(&command, ["status", "--json", "--peers=false"], PATIENCE)?)?;
        let tunnel = Self { command, port, way };
        let mut open = open_tunnels();
        let page = format!("http://127.0.0.1:{port}");
        run(&tunnel.command, ["serve", "--bg", "--yes", &tunnel.way.flag(port), &page], PATIENCE)?;
        open.push(tunnel.clone());
        Ok(tunnel)
    }

    /// The address of the page on the person's devices.
    pub fn address(&self) -> String {
        let scheme = if self.way.is_secure { "https" } else { "http" };
        format!("{scheme}://{}:{}", self.way.host, self.port)
    }

    /// Closes it again, unless the same one was opened once more since.
    pub fn close(self) {
        let mut open = open_tunnels();
        if let Some(index) = open.iter().position(|open| *open == self) {
            open.swap_remove(index);
        }
        if !open.contains(&self) {
            self.turn_off();
        }
    }

    fn turn_off(&self) {
        let arguments = ["serve", "--yes", &self.way.flag(self.port), "off"];
        if let Err(error) = run(&self.command, arguments, PATIENCE) {
            tracing::warn!(%error, "the way in from the phone could not be closed");
        }
    }

    /// One that is not really open.
    #[cfg(test)]
    pub(crate) fn example() -> Self {
        let way = Way { is_secure: true, host: "mac.tail1234.ts.net".to_owned() };
        Self { command: PathBuf::from("/usr/bin/true"), port: 443, way }
    }
}

/// Runs Tailscale's command and gives what it printed.
fn run<const N: usize>(
    command: &Path,
    arguments: [&str; N],
    patience: Duration,
) -> Result<String, TunnelError> {
    let mut child = Command::new(command)
        .args(arguments.map(OsStr::new))
        // The app itself answers to this command too, and shows its window without this.
        .env("TAILSCALE_BE_CLI", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let deadline = Instant::now() + patience;
    while child.try_wait()?.is_none() {
        if Instant::now() >= deadline {
            child.kill()?;
            child.wait()?;
            return Err(TunnelError::NoAnswer);
        }
        std::thread::sleep(POLL);
    }
    let output = child.wait_with_output()?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    Err(TunnelError::Refused(said.trim().to_owned()))
}

/// The part of `tailscale status --json` that is needed here.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Status {
    backend_state: String,
    #[serde(rename = "Self")]
    this: Option<Device>,
    /// The names there are certificates for; none until the person allows them.
    cert_domains: Option<Vec<String>>,
    current_tailnet: Option<Network>,
}

#[derive(Debug, Deserialize)]
struct Network {
    /// Whether the other devices find this one by its name.
    #[serde(rename = "MagicDNSEnabled", default)]
    has_names: bool,
}

#[derive(Debug, Deserialize)]
struct Device {
    #[serde(rename = "DNSName")]
    name: String,
}

/// How this Mac is reached, by what Tailscale says of itself.
///
/// Without certificates the page comes over plain HTTP. The network encrypts it all the same;
/// the browser only does not know that, and keeps a few conveniences from the page.
fn way(status: &str) -> Result<Way, TunnelError> {
    let status: Status =
        serde_json::from_str(status).map_err(|error| TunnelError::Refused(error.to_string()))?;
    if status.backend_state != "Running" {
        return Err(TunnelError::NotConnected);
    }
    let name = status.this.map(|device| device.name).unwrap_or_default();
    let host = name.trim_end_matches('.').to_owned();
    if host.is_empty() || !status.current_tailnet.is_some_and(|network| network.has_names) {
        return Err(TunnelError::NoName);
    }
    let is_secure = status.cert_domains.unwrap_or_default().contains(&host);
    Ok(Way { is_secure, host })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(state: &str, name: &str, domains: &str) -> String {
        format!(
            r#"{{"Version":"1.98","BackendState":"{state}","Self":{{"DNSName":"{name}","Online":true}},"CertDomains":{domains},"CurrentTailnet":{{"Name":"me","MagicDNSEnabled":true}}}}"#
        )
    }

    #[test]
    fn a_mac_with_a_certificate_is_reached_securely_and_one_without_as_it_is() {
        let host = "mac.tail1234.ts.net".to_owned();
        let secure = way(&status("Running", "mac.tail1234.ts.net.", r#"["mac.tail1234.ts.net"]"#));
        assert_eq!(secure.expect("connected"), Way { is_secure: true, host: host.clone() });
        let plain = way(&status("Running", "mac.tail1234.ts.net.", "null")).expect("connected");
        assert_eq!(plain, Way { is_secure: false, host });
        assert_eq!(plain.flag(80), "--http=80");
        let tunnel = Tunnel { command: PathBuf::new(), port: 80, way: plain };
        assert_eq!(tunnel.address(), "http://mac.tail1234.ts.net:80");
    }

    #[test]
    fn a_command_that_refuses_or_hangs_is_an_error_with_its_reason() {
        let shell = Path::new("/bin/sh");
        assert_eq!(run(shell, ["-c", "echo done"], PATIENCE).expect("an answer"), "done\n");
        let refused = run(shell, ["-c", "echo no such port >&2; exit 1"], PATIENCE).expect_err("a refusal");
        assert!(matches!(&refused, TunnelError::Refused(said) if said == "no such port"), "{refused:?}");
        let started = Instant::now();
        let hung = run(shell, ["-c", "exec sleep 30"], Duration::from_millis(50)).expect_err("no answer");
        assert!(matches!(hung, TunnelError::NoAnswer), "{hung:?}");
        assert!(started.elapsed() < Duration::from_secs(5), "it is not waited for");
    }

    #[test]
    fn without_a_connection_the_person_is_told_what_to_do() {
        let stopped = way(&status("Stopped", "mac.tail1234.ts.net.", "null")).expect_err("stopped");
        assert!(matches!(stopped, TunnelError::NotConnected));
        assert!(stopped.to_string().contains("sign in"));
        let connected = status("Running", "mac.tail1234.ts.net.", "null");
        for nameless in [status("Running", "", "null"), connected.replace("true}}", "false}}")] {
            let nameless = way(&nameless).expect_err("no name");
            assert!(nameless.to_string().contains("MagicDNS"), "{nameless}");
        }
        assert!(way("not json").is_err());
    }
}
