//! Opens an address in the browser of the user, or in their mail program.
//!
//! Most of them are links in a terminal, where anybody can write: a web page, a file,
//! another computer. So what may be opened at all is decided here, and an [`Address`]
//! is one that may. Whatever it was made from,
//!
//! - it begins with `https://`, `http://` or `mailto:`, in small letters. Everything
//!   else, `file:` for example, could run a program or open one with a hole in it. It
//!   also means that nobody takes an address for an option (`-x`) or a file;
//! - it only has the characters that RFC 3986 has for addresses, so there is no quote,
//!   no space and no line break in it. That matters because browsers are started with a
//!   command line that the system puts together from the address, on Windows above all.
//!
//! On the way out, no shell reads it: it is one argument of a program whose path is
//! known, or one value for a function of Windows.

use std::net::Ipv6Addr;
use std::ops::Range;

use crate::diag;

const SCHEMES: [&str; 3] = ["https://", "http://", "mailto:"];

/// The longest address in bytes. Those with a login in them can be some thousand long.
pub const MAX: usize = 8192;

/// The fields that a `mailto:` may fill in. With others, such as `attach`, some mail
/// programs add a file of the user to the message.
const MAIL_FIELDS: [&str; 5] = ["to", "cc", "bcc", "subject", "body"];

/// An address that may be opened.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Address {
    text: String,
    /// How long the scheme is.
    scheme: usize,
    /// The part that says whose it is.
    owner: Range<usize>,
}

/// The scheme that `text` begins with, if it is one of those that are opened.
pub fn scheme_of(text: &[u8]) -> Option<&'static str> {
    SCHEMES.into_iter().find(|scheme| {
        text.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme.as_bytes()))
    })
}

/// Whether an address can have this character as it is.
pub fn is_plain(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-._~:/?#[]@!$&'()*+,;=%".contains(c)
}

/// Whether there is nothing to see of this character, or it changes how the text around
/// it looks. No real address has one. One that is missing here does no harm: it is
/// written as `%E3%85%A4` then, for everyone to see.
fn is_unseen(c: char) -> bool {
    c.is_control()
        || c.is_whitespace()
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}'
            | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

impl Address {
    /// None if it must not be opened.
    pub fn new(text: &str) -> Option<Self> {
        if text.len() > MAX {
            return None;
        }
        let scheme = scheme_of(text.as_bytes())?;
        let mut address = scheme.to_string();
        for c in text[scheme.len()..].chars() {
            // Browsers take `\` for `/`, and others do not. So they would not agree on
            // where the host ends.
            if c == '\\' || is_unseen(c) {
                return None;
            }
            if is_plain(c) {
                address.push(c);
            } else {
                // As browsers do it themselves.
                let mut bytes = [0; 4];
                address.extend(c.encode_utf8(&mut bytes).bytes().map(|b| format!("%{b:02X}")));
            }
        }
        let start = scheme.len();
        let rest = &address[start..];
        let owner = if scheme == "mailto:" { receivers(rest)? } else { host(rest)? };
        let owner = start + owner.start..start + owner.end;
        (address.len() <= MAX).then_some(Self { text: address, scheme: start, owner })
    }

    /// The scheme, whose address it is, and the rest. What stands before a host and an
    /// `@` is not in there: `https://example.com@example.net/` goes to `example.net`.
    pub fn parts(&self) -> [&str; 3] {
        let Range { start, end } = self.owner;
        [&self.text[..self.scheme], &self.text[start..end], &self.text[end..]]
    }

    /// Whether there is something like that, which can look like the host.
    pub fn has_user(&self) -> bool {
        self.owner.start > self.scheme
    }

    /// Whatever goes wrong is only in the log, and without the address: it can have a
    /// password in it.
    #[cfg(not(windows))]
    pub fn open(&self) {
        let Some(mut command) = opener() else {
            diag::log("cannot open a link: there is no xdg-open");
            return;
        };
        command.arg(&self.text);
        // Some only come back when the browser is closed.
        std::thread::spawn(move || match command.status() {
            Ok(status) if status.success() => {}
            Ok(status) => diag::log(format!("could not open a link: {status}")),
            Err(err) => diag::log(format!("could not open a link: {err}")),
        });
    }

    #[cfg(windows)]
    pub fn open(&self) {
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        use windows_sys::w;

        let text: Vec<u16> = self.text.encode_utf16().chain([0]).collect();
        let result = unsafe {
            ShellExecuteW(null_mut(), w!("open"), text.as_ptr(), null(), null(), SW_SHOWNORMAL)
        };
        // Up to 32 it is an error, and otherwise it means nothing.
        if result as usize <= 32 {
            diag::log(format!("could not open a link: error {}", result as usize));
        }
    }
}

/// The host in what comes after `https://`, with its port. A host in other letters than
/// those of ASCII can look exactly like another one. Browsers show such a name as
/// `xn--...` for that reason, and only that form of it is opened.
fn host(rest: &str) -> Option<Range<usize>> {
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let start = rest[..end].rfind('@').map_or(0, |at| at + 1);
    let host = &rest[start..end];
    let port = if let Some(host) = host.strip_prefix('[') {
        let (host, port) = host.split_once(']')?;
        host.parse::<Ipv6Addr>().ok()?;
        port
    } else {
        let name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_');
        if !host.starts_with(|c: char| c.is_ascii_alphanumeric()) {
            return None;
        }
        host.trim_start_matches(name)
    };
    let digits = port.strip_prefix(':').unwrap_or(port);
    let is_port = digits.len() <= 5 && digits.bytes().all(|b| b.is_ascii_digit());
    (is_port && (port.is_empty() || port.starts_with(':'))).then_some(start..end)
}

/// To whom the message goes, in what comes after `mailto:`.
fn receivers(rest: &str) -> Option<Range<usize>> {
    let (to, fields) = rest.split_once('?').unwrap_or((rest, ""));
    let known = |field: &str| {
        let name = field.split('=').next().unwrap_or_default();
        MAIL_FIELDS.iter().any(|known| name.eq_ignore_ascii_case(known))
    };
    let (user, domain) = to.split_once('@')?;
    let whole = !user.is_empty() && !domain.is_empty();
    (whole && (fields.is_empty() || fields.split('&').all(known))).then_some(0..to.len())
}

/// The program that opens what it gets as its argument.
#[cfg(target_os = "macos")]
fn opener() -> Option<std::process::Command> {
    let mut open = std::process::Command::new("/usr/bin/open");
    // It would rather take a file than an address, and there is none with such a name.
    open.current_dir("/").stdin(std::process::Stdio::null());
    Some(open)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn opener() -> Option<std::process::Command> {
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;

    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut open = std::process::Command::new(xdg_open(&path, |file| file.is_file())?);
    // It looks for browsers in PATH, and a relative entry there (`.`, say) must not lead
    // to where yagura was started. What it starts goes on without yagura, also when that
    // ends with Ctrl+C.
    open.current_dir("/").process_group(0);
    open.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    Some(open)
}

/// Where it usually is, or else in a directory of PATH, as on NixOS, but never relative to
/// the current one. That can be a repository somebody has just cloned.
#[cfg(not(any(windows, target_os = "macos")))]
fn xdg_open(
    path: &std::ffi::OsStr,
    is_file: impl Fn(&std::path::Path) -> bool,
) -> Option<std::path::PathBuf> {
    let dirs = std::env::split_paths(path).filter(|dir| dir.is_absolute());
    let mut files =
        std::iter::once("/usr/bin".into()).chain(dirs).map(|dir| dir.join("xdg-open"));
    files.find(|file| is_file(file))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened(text: &str) -> Option<String> {
        Address::new(text).map(|address| address.text)
    }

    #[test]
    fn only_the_web_and_mail_are_opened() {
        for text in [
            "https://example.com",
            "http://localhost:3000/app?a=1&b[]=2#top",
            "http://[::1]:8080/",
            "https://example.com./a//b/../c;d=e,f'(g)*!$",
            "http://192.0.2.1:80",
            "mailto:me@example.com",
            "mailto:me@example.com,you@example.net?subject=Hello%20you&BODY=x&cc=a@example.com",
        ] {
            assert_eq!(opened(text).as_deref(), Some(text));
        }
        for text in [
            "file:///etc/passwd",
            "FILE://example.com/share/run.exe",
            "javascript:alert(1)",
            "data:text/html,x",
            "ssh://example.com",
            "ftp://example.com",
            "vscode://file/etc/passwd",
            "ms-msdt:/id",
            "x-apple.systempreferences:",
            "smb://example.com/share",
            "view-source:https://example.com",
            "git+https://example.com/app",
            "//example.com",
            "example.com",
            "/usr/bin/app",
            "C:\\app.exe",
            "\\\\example.com\\share\\app.exe",
            "",
        ] {
            assert_eq!(opened(text), None, "{text}");
        }
    }

    #[test]
    fn the_scheme_is_in_small_letters() {
        assert_eq!(opened("HTTPS://Example.com/A").as_deref(), Some("https://Example.com/A"));
        assert_eq!(opened("hTTp://example.com").as_deref(), Some("http://example.com"));
        assert_eq!(opened("MailTo:Me@example.com").as_deref(), Some("mailto:Me@example.com"));
        assert_eq!(opened("File:///etc/passwd"), None);
    }

    #[test]
    fn nothing_is_an_option() {
        for text in ["-a", "--args", "-https://example.com", "--url=https://example.com"] {
            assert_eq!(opened(text), None, "{text}");
        }
    }

    #[test]
    fn an_address_without_a_host_is_none() {
        for text in [
            "https://", "https:///example.com", "https:example.com", "https:/example.com",
            "https://?a", "https://#a", "https://@/", "https://:80", "https://*.example.com",
            "https://-x/", "https://.example.com", "https://%65xample.com", "https://[::1",
            "https://[example.com]/", "https://[::1]x/", "http://example.com:port/",
            "http://example.com:123456/", "http://example.com:80:80/", "http://$HOST/",
            "mailto:", "mailto:me", "mailto:@example.com", "mailto:me@", "mailto:?to=me@example.com",
        ] {
            assert_eq!(opened(text), None, "{text}");
        }
    }

    #[test]
    fn what_cannot_be_seen_is_not_opened() {
        let controls = (0..0x20).chain(0x7f..0xa0).filter_map(char::from_u32);
        let unseen = "\u{a0}\u{ad}\u{61c}\u{180e}\u{200b}\u{200c}\u{200d}\u{200e}\u{200f}\u{2028}\u{2029}\
            \u{202a}\u{202d}\u{202e}\u{2060}\u{2066}\u{2069}\u{3000}\u{3164}\u{fe0f}\u{feff}\u{e0041} \\";
        for c in controls.chain(unseen.chars()) {
            for text in [
                format!("https://example.com/a{c}b"),
                format!("https://exam{c}ple.com/"),
                format!("https://example.com/{c}"),
                format!("{c}https://example.com/"),
                format!("ht{c}tps://example.com/"),
                format!("mailto:me@example.com?body={c}"),
            ] {
                assert_eq!(opened(&text), None, "U+{:04X} in {text:?}", c as u32);
            }
        }
    }

    /// For whoever puts a command line together from it.
    #[test]
    fn nothing_but_the_characters_of_addresses_gets_out() {
        let every = (0..0x2_0000).filter_map(char::from_u32);
        for c in every {
            if let Some(text) = opened(&format!("https://example.com/{c}")) {
                assert!(text.chars().all(is_plain), "{text}");
            }
        }
        assert_eq!(
            opened("https://example.com/\"--x<y>{z}|`^").as_deref(),
            Some("https://example.com/%22--x%3Cy%3E%7Bz%7D%7C%60%5E")
        );
        assert_eq!(
            opened("https://example.com/日本?q=語").as_deref(),
            Some("https://example.com/%E6%97%A5%E6%9C%AC?q=%E8%AA%9E")
        );
    }

    #[test]
    fn a_host_that_only_looks_like_another_one_is_not_opened() {
        // The first has the Cyrillic letter that looks like an `a`, and the second wide ones.
        for text in ["https://ex\u{430}mple.com/", "https://ｅｘａｍｐｌｅ.com", "https://例え.example/"] {
            assert_eq!(opened(text), None, "{text}");
        }
        assert!(opened("https://xn--r8jz45g.example/").is_some());
    }

    #[test]
    fn a_message_has_no_file_with_it() {
        for text in [
            "mailto:me@example.com?attach=/etc/passwd",
            "mailto:me@example.com?subject=a&attachment=/etc/passwd",
            "mailto:me@example.com?ATTACH=x",
            "mailto:me@example.com?%61ttach=x",
            "mailto:me@example.com?subject=a&&body=b",
        ] {
            assert_eq!(opened(text), None, "{text}");
        }
    }

    #[test]
    fn very_long_ones_are_not_opened() {
        let of = |len: usize| format!("https://example.com/{}", "a".repeat(len - 20));
        assert!(opened(&of(MAX)).is_some());
        assert_eq!(opened(&of(MAX + 1)), None);
        // It would only get too long on the way.
        assert_eq!(opened(&format!("https://example.com/{}", "語".repeat(MAX / 4))), None);
    }

    #[test]
    fn it_is_known_whose_it_is() {
        for (text, parts, user) in [
            ("https://example.com", ["https://", "example.com", ""], false),
            ("http://localhost:80/a?b#c", ["http://", "localhost:80", "/a?b#c"], false),
            ("https://example.com?@example.net", ["https://", "example.com", "?@example.net"], false),
            ("https://example.com@example.net/a", ["https://", "example.net", "/a"], true),
            ("https://example.com:80@[::1]:90#@x", ["https://", "[::1]:90", "#@x"], true),
            ("https://a@example.com@example.net", ["https://", "example.net", ""], true),
            ("mailto:me@example.com?body=x", ["mailto:", "me@example.com", "?body=x"], false),
        ] {
            let address = Address::new(text).unwrap();
            assert_eq!((address.parts(), address.has_user()), (parts, user), "{text}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn open_gets_one_argument() {
        let open = opener().unwrap();
        assert_eq!(open.get_program(), "/usr/bin/open");
        assert_eq!(open.get_args().len(), 0, "the address is the only one");
        assert!(std::path::Path::new("/usr/bin/open").is_file());
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn xdg_open_is_never_the_one_in_the_current_directory() {
        use std::path::Path;
        let found = |path: &str, there: &[&str]| {
            xdg_open(path.as_ref(), |file| there.iter().any(|there| file == Path::new(there)))
        };
        let (usual, own) = ("/usr/bin/xdg-open", "/home/me/bin/xdg-open");
        assert_eq!(found("/home/me/bin", &[usual, own]).as_deref(), Some(Path::new(usual)));
        assert_eq!(found("bin:.::/opt:/home/me/bin", &[own]).as_deref(), Some(Path::new(own)));
        let relative = ["xdg-open", "./xdg-open", "bin/xdg-open", "../bin/xdg-open"];
        assert_eq!(found("bin:.::../bin", &relative), None);
        assert_eq!(found("", &relative), None);
    }

    /// With the real browser of this computer, which opens a page. It has to ask for
    /// exactly this address.
    #[test]
    #[ignore = "opens a browser"]
    fn the_browser_gets_the_address() {
        use std::io::{BufRead, BufReader, Write};
        use std::time::{Duration, Instant};

        // Browsers change a `'` after the `?`.
        let path = "/a%20b/(c)'d'?e=%22f%22&g=$h,i;j*k!&l=%25PATH%25&m=--n";
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let port = server.local_addr().unwrap().port();
        Address::new(&format!("HTTP://127.0.0.1:{port}{path}")).unwrap().open();
        let until = Instant::now() + Duration::from_secs(120);
        let mut asked = Vec::new();
        while Instant::now() < until {
            let Ok((stream, _)) = server.accept() else {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            stream.set_nonblocking(false).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut line = String::new();
            let _ = BufReader::new(&stream).read_line(&mut line);
            let _ = (&stream).write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
            println!("{}", line.trim_end());
            if line.starts_with(&format!("GET {path} ")) {
                return;
            }
            asked.push(line);
        }
        panic!("nobody has asked for it, only for {asked:?}");
    }
}
