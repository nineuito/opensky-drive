//! A service on this Mac that answers as a test says.

use super::site::Site;
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, PoisonError};

/// A request it got.
#[derive(Debug, Clone)]
pub struct Asked {
    /// The method and the path.
    pub line: String,
    /// All of the head.
    pub head: String,
    pub body: String,
}

impl Asked {
    pub fn form(&self) -> HashMap<String, String> {
        url::form_urlencoded::parse(self.body.as_bytes()).into_owned().collect()
    }

    /// The address the request was sent to.
    pub fn host(&self) -> String {
        let host =
            self.head.lines().find_map(|line| line.to_lowercase().strip_prefix("host: ").map(str::to_owned));
        host.expect("a host").trim().to_owned()
    }

    fn read(stream: &TcpStream) -> Option<Self> {
        let mut reader = BufReader::new(stream);
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            if reader.read_line(&mut head).ok()? == 0 {
                return None;
            }
        }
        let length =
            head.lines().find_map(|line| line.to_lowercase().strip_prefix("content-length: ")?.parse().ok());
        let mut body = vec![0; length.unwrap_or(0)];
        reader.read_exact(&mut body).ok()?;
        let line = head.split(" HTTP/").next()?.to_owned();
        Some(Self { line, head, body: String::from_utf8(body).ok()? })
    }
}

pub struct Service {
    address: String,
    asked: Arc<Mutex<Vec<Asked>>>,
}

impl Service {
    /// Starts one that gives each request the status and the body `answer` says.
    pub fn start(answer: impl Fn(&Asked) -> (u16, Value) + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let address = format!("http://{}", listener.local_addr().expect("an address"));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&asked);
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let Some(request) = Asked::read(&stream) else { continue };
                let (status, body) = answer(&request);
                log.lock().unwrap_or_else(PoisonError::into_inner).push(request);
                let body = body.to_string();
                // A client that hung up needs no answer.
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} Answer\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Self { address, asked }
    }

    pub fn site(&self) -> Site {
        Site::new(&self.address, &format!("{}/v1", self.address))
    }

    /// The requests so far.
    pub fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}
