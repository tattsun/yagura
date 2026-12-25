//! A web server for the tests of downloading, on this computer. For its tests, this is
//! a part of src/update/updater.rs.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use super::Server;

#[derive(Clone)]
pub enum Answer {
    File(Vec<u8>),
    /// Says that it is this much longer than it is.
    Cut(Vec<u8>, usize),
    /// Does not say how long it is.
    Unknown(Vec<u8>),
    Endless,
    /// The same, but only a bit at a time.
    Slow,
    Redirect(String),
}

/// What it answers to a path, and what it was asked, each with all of its lines.
pub struct Site {
    address: String,
    answers: Arc<Mutex<HashMap<String, Answer>>>,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Site {
    pub fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let site = Self {
            address: format!("http://{}", listener.local_addr().unwrap()),
            answers: Arc::default(),
            requests: Arc::default(),
        };
        let (answers, requests) = (site.answers.clone(), site.requests.clone());
        std::thread::spawn(move || {
            for connection in listener.incoming().flatten() {
                let (answers, requests) = (answers.clone(), requests.clone());
                std::thread::spawn(move || serve(connection, &answers, &requests));
            }
        });
        site
    }

    pub fn server(&self) -> Server {
        Server { releases: format!("{}/releases", self.address), protocol: "http" }
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.address)
    }

    pub fn put(&self, path: &str, answer: Answer) {
        self.answers.lock().unwrap().insert(path.into(), answer);
    }

    pub fn requests(&self) -> Vec<String> {
        std::mem::take(&mut self.requests.lock().unwrap())
    }

    /// Only the paths.
    pub fn paths(&self) -> Vec<String> {
        let path = |request: &String| request.split(' ').nth(1).unwrap().to_string();
        self.requests().iter().map(path).collect()
    }
}

fn serve(
    mut connection: TcpStream,
    answers: &Mutex<HashMap<String, Answer>>,
    requests: &Mutex<Vec<String>>,
) {
    let mut request = String::new();
    let mut lines = BufReader::new(connection.try_clone().unwrap());
    while !request.ends_with("\r\n\r\n") {
        if lines.read_line(&mut request).is_ok_and(|len| len > 0) { continue }
        return;
    }
    let path = request.split(' ').nth(1).unwrap().to_string();
    requests.lock().unwrap().push(request);
    let mut send = |head: String, body: &[u8]| {
        let head = format!("HTTP/1.1 {head}\r\nSet-Cookie: who=me\r\nConnection: close\r\n\r\n");
        connection.write_all(head.as_bytes())?;
        connection.write_all(body)
    };
    // Others can ask in the meantime.
    let answer = answers.lock().unwrap().get(&path).cloned();
    let length = |len: usize| format!("200 OK\r\nContent-Length: {len}");
    let _ = match answer {
        Some(Answer::File(body)) => send(length(body.len()), &body),
        Some(Answer::Cut(body, missing)) => send(length(body.len() + missing), &body),
        Some(Answer::Unknown(body)) => send("200 OK".into(), &body),
        Some(Answer::Redirect(to)) => send(format!("302 Found\r\nLocation: {to}"), b""),
        Some(Answer::Endless) => send("200 OK".into(), b"").and_then(|()| {
            // Until the other side has had enough.
            loop {
                connection.write_all(&[b'x'; 1 << 16])?;
            }
        }),
        Some(Answer::Slow) => send("200 OK".into(), b"").and_then(|()| {
            loop {
                connection.write_all(&[b'x'; 1 << 12])?;
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }),
        None => send("404 Not Found\r\nContent-Length: 0".into(), b""),
    };
}
