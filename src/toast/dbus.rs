//! As much of D-Bus as notifications need: a connection to the bus of the session, calls
//! and signals. <https://dbus.freedesktop.org/doc/dbus-specification.html>
//!
//! The bus only lets programs of the same user in. Still, nothing that comes from there is
//! taken for granted: a message that cannot be read ends the connection, and not yagura.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

/// The longest message that is read. The specification allows 128 MiB, but there is none
/// for yagura that has more than a few hundred bytes.
const MAX_MESSAGE: usize = 1 << 20;

/// For the bus itself, which answers at once.
const PATIENCE: Duration = Duration::from_secs(5);

/// Where a bus may be.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Place {
    File(PathBuf),
    /// A name that only Linux has, without a file.
    Abstract(Vec<u8>),
}

/// The places in an address like `unix:path=/run/user/1000/bus,guid=1;unix:abstract=x`.
fn places(address: &str) -> Vec<Place> {
    let place = |address: &str| {
        let options = address.strip_prefix("unix:")?;
        options.split(',').find_map(|option| match option.split_once('=')? {
            ("path", value) => Some(Place::File(OsString::from_vec(unescape(value)?).into())),
            ("abstract", value) => Some(Place::Abstract(unescape(value)?)),
            _ => None,
        })
    };
    address.split(';').filter_map(place).collect()
}

/// `%20` is a space.
fn unescape(text: &str) -> Option<Vec<u8>> {
    let mut bytes = text.bytes();
    let mut plain = Vec::new();
    while let Some(byte) = bytes.next() {
        plain.push(match byte {
            b'%' => {
                let digits = [bytes.next()?, bytes.next()?];
                u8::from_str_radix(std::str::from_utf8(&digits).ok()?, 16).ok()?
            }
            byte => byte,
        });
    }
    Some(plain)
}

fn session() -> Vec<Place> {
    let var = |name| std::env::var(name).ok().filter(|value| !value.is_empty());
    if let Some(address) = var("DBUS_SESSION_BUS_ADDRESS") {
        return places(&address);
    }
    let dir = var("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|dir| dir.is_absolute());
    dir.map(|dir| Place::File(dir.join("bus"))).into_iter().collect()
}

fn open(place: &Place) -> io::Result<UnixStream> {
    match place {
        Place::File(path) => UnixStream::connect(path),
        #[cfg(target_os = "linux")]
        Place::Abstract(name) => {
            use std::os::linux::net::SocketAddrExt;
            use std::os::unix::net::SocketAddr;
            UnixStream::connect_addr(&SocketAddr::from_abstract_name(name)?)
        }
        #[cfg(not(target_os = "linux"))]
        Place::Abstract(_) => Err(io::ErrorKind::Unsupported.into()),
    }
}

/// A connection to the bus of the session, for messages in both directions.
pub fn connect() -> io::Result<UnixStream> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, "there is no D-Bus session");
    for place in session() {
        match open(&place).and_then(sign_in) {
            Ok(stream) => return Ok(stream),
            Err(err) => last = err,
        }
    }
    Err(last)
}

/// Who yagura runs as is something the bus asks the system. So there is nothing to say.
fn sign_in(mut stream: UnixStream) -> io::Result<UnixStream> {
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    stream.write_all(b"\0AUTH EXTERNAL\r\n")?;
    let refused = || io::Error::new(io::ErrorKind::PermissionDenied, "D-Bus refuses yagura");
    if line(&mut stream)? != "DATA" {
        return Err(refused());
    }
    stream.write_all(b"DATA\r\n")?;
    if !line(&mut stream)?.starts_with("OK ") {
        return Err(refused());
    }
    stream.write_all(b"BEGIN\r\n")?;
    stream.set_read_timeout(None)?;
    Ok(stream)
}

/// Byte by byte, because messages follow right after the last line.
fn line(stream: &mut UnixStream) -> io::Result<String> {
    let mut text = Vec::new();
    while !text.ends_with(b"\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte)?;
        text.push(byte[0]);
        if text.len() > 1024 {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    Ok(String::from_utf8_lossy(&text).trim_end().into())
}

/// What goes into a message, in the order in which it is written.
#[derive(Default)]
pub struct Writer(Vec<u8>);

impl Writer {
    fn align(&mut self, to: usize) {
        self.0.resize(self.0.len().next_multiple_of(to), 0);
    }

    pub fn u32(&mut self, value: u32) -> &mut Self {
        self.align(4);
        self.0.extend(value.to_le_bytes());
        self
    }

    pub fn i32(&mut self, value: i32) -> &mut Self {
        self.u32(value as u32)
    }

    /// No text of D-Bus may have a NUL in it. The bus would hang up.
    pub fn str(&mut self, text: &str) -> &mut Self {
        let text = text.replace('\0', "");
        self.u32(text.len() as u32);
        self.0.extend(text.as_bytes());
        self.0.push(0);
        self
    }

    fn signature(&mut self, signature: &str) -> &mut Self {
        self.0.push(signature.len() as u8);
        self.0.extend(signature.as_bytes());
        self.0.push(0);
        self
    }

    /// An array, whose elements begin at a multiple of `align`.
    fn array(&mut self, align: usize, write: impl FnOnce(&mut Self)) -> &mut Self {
        self.u32(0);
        let length = self.0.len() - 4;
        self.align(align);
        let start = self.0.len();
        write(self);
        let size = (self.0.len() - start) as u32;
        self.0[length..length + 4].copy_from_slice(&size.to_le_bytes());
        self
    }

    pub fn strs(&mut self, texts: &[&str]) -> &mut Self {
        self.array(4, |it| {
            for text in texts {
                it.str(text);
            }
        })
    }

    /// Names with a value of any type.
    pub fn dict(&mut self, entries: &[(&str, Value)]) -> &mut Self {
        self.array(8, |it| {
            for (name, value) in entries {
                it.align(8);
                it.str(name);
                match value {
                    Value::Str(text) => it.signature("s").str(text),
                    Value::Bool(yes) => it.signature("b").u32(u32::from(*yes)),
                };
            }
        })
    }
}

pub enum Value {
    Str(&'static str),
    Bool(bool),
}

/// What a message calls.
pub struct Method<'a> {
    /// By a name that it has asked for, or by the one that only this program ever has.
    pub service: &'a str,
    pub path: &'static str,
    pub interface: &'static str,
    pub name: &'static str,
    /// The types of what it takes.
    pub takes: &'static str,
}

const CALL: u8 = 1;
const NO_REPLY: u8 = 1;

/// A message that calls it. Without an answer to it, `serial` only has to be anything
/// but 0.
pub fn call(method: &Method, serial: u32, answer: bool, body: &Writer) -> Vec<u8> {
    let mut message = Writer(vec![b'l', CALL, if answer { 0 } else { NO_REPLY }, 1]);
    message.u32(body.0.len() as u32).u32(serial);
    message.array(8, |it| {
        let fields = [
            (1, "o", method.path),
            (2, "s", method.interface),
            (3, "s", method.name),
            (6, "s", method.service),
        ];
        for (code, kind, value) in fields {
            it.align(8);
            it.0.push(code);
            it.signature(kind).str(value);
        }
        if !method.takes.is_empty() {
            it.align(8);
            it.0.push(8);
            it.signature("g").signature(method.takes);
        }
    });
    message.align(8);
    message.0.extend(&body.0);
    message.0
}

/// Reads what is in a message. None if there is something else, or nothing more.
pub struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    big_endian: bool,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let taken = self.bytes.get(self.at..self.at.checked_add(count)?)?;
        self.at += count;
        Some(taken)
    }

    fn align(&mut self, to: usize) {
        self.at = self.at.next_multiple_of(to);
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|byte| byte[0])
    }

    pub fn u32(&mut self) -> Option<u32> {
        self.align(4);
        let bytes = self.take(4)?.try_into().ok()?;
        Some(if self.big_endian { u32::from_be_bytes(bytes) } else { u32::from_le_bytes(bytes) })
    }

    pub fn str(&mut self) -> Option<&'a str> {
        let length = self.u32()? as usize;
        self.text(length)
    }

    fn signature(&mut self) -> Option<&'a str> {
        let length = self.u8()?.into();
        self.text(length)
    }

    fn text(&mut self, length: usize) -> Option<&'a str> {
        let text = std::str::from_utf8(self.take(length)?).ok()?;
        (self.u8()? == 0).then_some(text)
    }

    pub fn strs(&mut self) -> Option<Vec<&'a str>> {
        let end = self.u32()? as usize + self.at;
        let mut texts = Vec::new();
        while self.at < end {
            texts.push(self.str()?);
        }
        Some(texts)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Answer,
    Error,
    Signal,
    /// A call, which nobody has a reason to make. It gets no answer.
    Other,
}

/// A message that has come in.
#[derive(Debug)]
pub struct Message {
    pub kind: Kind,
    /// The serial of the call that it is the answer to.
    pub answers: Option<u32>,
    /// The program that it is from, by the name that only this one ever has.
    pub sender: String,
    /// What the signal or the error is called.
    pub name: String,
    big_endian: bool,
    body: Vec<u8>,
}

impl Message {
    /// Waits for the next one. An error if there is none any more, or none that can be
    /// read.
    pub fn read(from: &mut impl Read) -> io::Result<Self> {
        let invalid = || io::Error::from(io::ErrorKind::InvalidData);
        let mut bytes = vec![0; 16];
        from.read_exact(&mut bytes)?;
        let big_endian = match bytes[0] {
            b'l' => false,
            b'B' => true,
            _ => return Err(invalid()),
        };
        let mut start = Reader { bytes: &bytes, at: 4, big_endian };
        let [body, _, fields] = [start.u32(), start.u32(), start.u32()].map(|it| it.unwrap() as usize);
        if body > MAX_MESSAGE || fields > MAX_MESSAGE {
            return Err(invalid());
        }
        let head = (16 + fields).next_multiple_of(8);
        bytes.resize(head + body, 0);
        from.read_exact(&mut bytes[16..])?;
        Self::parse(&bytes[..16 + fields], bytes[head..].to_vec(), big_endian).ok_or_else(invalid)
    }

    fn parse(head: &[u8], body: Vec<u8>, big_endian: bool) -> Option<Self> {
        let kind = match head[1] {
            2 => Kind::Answer,
            3 => Kind::Error,
            4 => Kind::Signal,
            _ => Kind::Other,
        };
        let (sender, name) = Default::default();
        let mut message = Self { kind, answers: None, sender, name, big_endian, body };
        let mut fields = Reader { bytes: head, at: 16, big_endian };
        while fields.at < head.len() {
            fields.align(8);
            let code = fields.u8()?;
            match (code, fields.signature()?) {
                (3 | 4, "s") => message.name = fields.str()?.into(),
                (5, "u") => message.answers = Some(fields.u32()?),
                (7, "s") => message.sender = fields.str()?.into(),
                (_, "s" | "o") => drop(fields.str()?),
                (_, "g") => drop(fields.signature()?),
                (_, "u") => drop(fields.u32()?),
                _ => return None,
            }
        }
        Some(message)
    }

    pub fn body(&self) -> Reader<'_> {
        Reader { bytes: &self.body, at: 0, big_endian: self.big_endian }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const METHOD: Method =
        Method { service: "org.example.App", path: "/app", interface: "org.example.App", name: "Do", takes: "su" };

    #[test]
    fn the_address_says_where_the_bus_is() {
        let file = |path: &str| Place::File(path.into());
        for (address, wanted) in [
            ("unix:path=/run/user/1000/bus", vec![file("/run/user/1000/bus")]),
            ("unix:guid=12,path=/tmp/a%20b%2cc", vec![file("/tmp/a b,c")]),
            ("unix:abstract=/tmp/x,guid=12", vec![Place::Abstract(b"/tmp/x".into())]),
            ("tcp:host=localhost,port=1;unix:path=/a;unix:path=/b", vec![file("/a"), file("/b")]),
            ("unix:path=/a%2", vec![]),
            ("unix:path=/a%zz", vec![]),
            ("unix:tmpdir=/tmp", vec![]),
            ("", vec![]),
        ] {
            assert_eq!(places(address), wanted, "{address}");
        }
    }

    #[test]
    fn a_call_is_written_as_the_specification_says() {
        let mut body = Writer::default();
        body.str("a\0b").u32(7);
        let message = call(&METHOD, 5, true, &body);
        let mut wanted = b"l\x01\0\x01\x0c\0\0\0\x05\0\0\0\x70\0\0\0".to_vec();
        wanted.extend(b"\x01\x01o\0\x04\0\0\0/app\0\0\0\0");
        wanted.extend(b"\x02\x01s\0\x0f\0\0\0org.example.App\0");
        wanted.extend(b"\x03\x01s\0\x02\0\0\0Do\0\0\0\0\0\0");
        wanted.extend(b"\x06\x01s\0\x0f\0\0\0org.example.App\0");
        wanted.extend(b"\x08\x01g\0\x02su\0");
        wanted.extend(b"\x02\0\0\0ab\0\0\x07\0\0\0");
        let length = wanted.len() - 16 - 12;
        wanted[12..16].copy_from_slice(&(length as u32).to_le_bytes());
        assert_eq!(message, wanted);
        assert_eq!(call(&METHOD, 5, false, &body)[2], NO_REPLY);
    }

    #[test]
    fn what_is_written_can_be_read() {
        let mut body = Writer::default();
        body.str("日本語").u32(7).strs(&["a", "", "bc"]);
        body.dict(&[("x", Value::Bool(true)), ("name", Value::Str("y"))]).i32(-1);
        let bytes = call(&METHOD, 5, true, &body);
        let message = Message::read(&mut &bytes[..]).unwrap();
        assert_eq!((message.kind, message.name.as_str()), (Kind::Other, "Do"));
        let mut read = message.body();
        assert_eq!(read.str(), Some("日本語"));
        assert_eq!(read.u32(), Some(7));
        assert_eq!(read.strs(), Some(vec!["a", "", "bc"]));
        // The dictionary, by hand.
        let end = read.u32().unwrap() as usize;
        read.align(8);
        let end = read.at + end;
        assert_eq!((read.str(), read.signature(), read.u32()), (Some("x"), Some("b"), Some(1)));
        read.align(8);
        assert_eq!((read.str(), read.signature(), read.str()), (Some("name"), Some("s"), Some("y")));
        assert_eq!(read.at, end);
        assert_eq!((read.u32(), read.u32()), (Some(u32::MAX), None));
    }

    #[test]
    fn a_broken_message_is_an_error() {
        let mut body = Writer::default();
        body.str("text").u32(7);
        let bytes = call(&METHOD, 5, true, &body);
        for end in 0..bytes.len() {
            assert!(Message::read(&mut &bytes[..end]).is_err(), "{end}");
        }
        // Whatever is wrong in it, nothing worse happens.
        for at in 0..bytes.len() {
            for wrong in [0, 1, 7, 0x7f, 0xff] {
                let mut bytes = bytes.clone();
                bytes[at] = wrong;
                if let Ok(message) = Message::read(&mut &bytes[..]) {
                    let _ = (message.body().str(), message.body().u32(), message.body().strs());
                }
            }
        }
        let huge = b"l\x02\0\x01\xff\xff\xff\xff\x01\0\0\0\0\0\0\0";
        assert_eq!(Message::read(&mut &huge[..]).unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
}
