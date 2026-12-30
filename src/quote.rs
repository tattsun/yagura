//! The path of a file as text for a shell: one word, whatever the file is called.
//!
//! Whoever made the file has chosen its name, and nobody reads it before pressing Enter.
//! So a name must never become more than a name: no second command, no variable that is
//! filled in, no line break. What each kind of shell needs for that is different, and what
//! is right for one is dangerous in another: `$(…)` between double quotes is just text for
//! cmd, but PowerShell runs it.
//!
//! Agents take all of these forms for a path, too.

use std::path::Path;

#[cfg(any(windows, test))]
use crate::shell::Kind;

/// What reads the text in a pane.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Reader {
    /// A shell of the system that yagura runs on, if that is not Windows.
    #[cfg(unix)]
    Unix,
    /// A shell in this distribution of WSL. None if nobody knows which one it is.
    #[cfg(any(windows, test))]
    Wsl(Option<String>),
    #[cfg(any(windows, test))]
    PowerShell,
    #[cfg(any(windows, test))]
    Cmd,
    /// Another one on Windows, such as the bash that comes with Git.
    #[cfg(any(windows, test))]
    Other,
}

/// Why there is no such text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Useless {
    /// The name is not made of characters that can be typed.
    Name,
    /// The shell cannot get to where the file is.
    #[cfg_attr(not(windows), allow(dead_code))]
    Elsewhere,
}

impl Reader {
    /// `runs` is the program in the foreground of a pane that was opened with a shell of
    /// that kind. Somebody may have started another shell in it.
    #[cfg(any(windows, test))]
    pub fn on_windows(kind: &Kind, runs: Option<&str>) -> Self {
        let of = |program: &str| {
            let name = program.rsplit(['\\', '/']).next().unwrap_or(program).to_ascii_lowercase();
            Some(match name.strip_suffix(".exe").unwrap_or(&name) {
                "cmd" => Self::Cmd,
                "powershell" | "pwsh" => Self::PowerShell,
                "wsl" => Self::Wsl(None),
                // The file is not there on the other end of ssh, but neither may its name
                // do anything there.
                "bash" | "sh" | "zsh" | "fish" | "dash" | "nu" | "ssh" => Self::Other,
                _ => return None,
            })
        };
        match kind {
            Kind::Wsl { distro } => Self::Wsl(distro.clone()),
            Kind::Native { program, .. } => {
                runs.and_then(of).or_else(|| of(program.trim_matches('"'))).unwrap_or(Self::Other)
            }
            #[cfg(unix)]
            Kind::Login => Self::Unix,
        }
    }

    /// The text for this file.
    pub fn quote(&self, path: &Path) -> Result<String, Useless> {
        // The nearest one that is Unicode would be another file.
        let path = path.to_str().ok_or(Useless::Name)?;
        let text = match self {
            #[cfg(unix)]
            Self::Unix => escape(path),
            #[cfg(any(windows, test))]
            Self::Wsl(distro) => {
                escape(&in_wsl(path, distro.as_deref()).ok_or(Useless::Elsewhere)?)
            }
            // Windows allows no such name, but another program can say that there is one.
            #[cfg(any(windows, test))]
            _ if path.contains('"') => return Err(Useless::Name),
            #[cfg(any(windows, test))]
            Self::PowerShell => for_powershell(path),
            #[cfg(any(windows, test))]
            Self::Cmd => for_cmd(path),
            #[cfg(any(windows, test))]
            Self::Other => format!("'{}'", path.replace('\'', r"'\''")),
        };
        // A line break is Enter for a shell that does not know pasted text from typed, and
        // the others are keys that do something.
        if text.contains(char::is_control) { Err(Useless::Name) } else { Ok(text) }
    }
}

/// Backslash-escape everything a POSIX shell would treat specially. Non-ASCII
/// passes through, so Japanese file names stay readable.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii() && !c.is_ascii_alphanumeric() && !"/._-+,:@%".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Whether neither PowerShell nor cmd sees anything but a word in it.
#[cfg(any(windows, test))]
fn is_plain(path: &str) -> bool {
    path.chars().all(|c| c.is_ascii_alphanumeric() || r"\/:._-".contains(c))
}

/// Between single quotes, PowerShell takes everything as it is, up to the next one. It
/// also takes the curly ones for quotes, and two in a row for one that belongs to the text.
///
/// Claude Code does not know that last rule. So a name with an apostrophe goes between
/// double quotes, unless something in it would mean something there.
#[cfg(any(windows, test))]
fn for_powershell(path: &str) -> String {
    let single = |c| matches!(c, '\'' | '\u{2018}'..='\u{201b}');
    let special = |c| matches!(c, '$' | '`' | '\u{201c}'..='\u{201e}');
    if is_plain(path) {
        path.into()
    } else if path.contains(single) && !path.contains(special) {
        format!("\"{path}\"")
    } else {
        let twice = |c| std::iter::repeat_n(c, if single(c) { 2 } else { 1 });
        format!("'{}'", path.chars().flat_map(twice).collect::<String>())
    }
}

/// Between double quotes, cmd takes everything as it is, but for one thing: `%name%` is
/// filled in there too, and nothing keeps it from that. Outside of them, a `^` does: cmd
/// then looks for a variable whose name ends in `^`, finds none, and leaves all of it but
/// the `^`. So each `%` gets out of the quotes. Programs put the parts together again.
///
/// A single `%` is only that, and stays inside, where an agent still knows the path for one.
/// `!name!` would be filled in too, but only after somebody has turned that on (`cmd /v`).
#[cfg(any(windows, test))]
fn for_cmd(path: &str) -> String {
    if is_plain(path) {
        return path.into();
    }
    let quoted = format!("\"{path}\"");
    if path.matches('%').count() > 1 { quoted.replace('%', "\"^%\"") } else { quoted }
}

/// What a file of Windows is called in a distribution of WSL: the drives are in `/mnt`
/// there, unless its settings say otherwise. Windows in turn sees the files of all
/// distributions as those of a server, but none of them sees those of another one.
///
/// What Linux allows in a name and Windows does not, such as `:` and even a line break, is
/// a letter from U+F001 to U+F07F for Windows. In the distribution it is itself again.
#[cfg(any(windows, test))]
fn in_wsl(path: &str, distro: Option<&str>) -> Option<String> {
    let there = |rest: &str| -> String {
        let letter = |c| match c {
            '\\' => '/',
            '\u{f001}'..='\u{f07f}' => (c as u32 as u8) as char,
            c => c,
        };
        rest.chars().map(letter).collect()
    };
    if let [drive, b':', b'\\', ..] = path.as_bytes()
        && drive.is_ascii_alphabetic()
    {
        return Some(format!("/mnt/{}/{}", drive.to_ascii_lowercase() as char, there(&path[3..])));
    }
    let (server, rest) = path.strip_prefix(r"\\")?.split_once('\\')?;
    if !["wsl$", "wsl.localhost"].iter().any(|name| server.eq_ignore_ascii_case(name)) {
        return None;
    }
    let (name, rest) = rest.split_once('\\').unwrap_or((rest, ""));
    name.eq_ignore_ascii_case(distro?).then(|| format!("/{}", there(rest)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Names that do something in one shell or another if they are not quoted.
    const NASTY: [&str; 16] = [
        "plain.png",
        "My shot (1).png",
        "it's.png",
        "it\u{2019}s; calc \u{2018}.png",
        "a;touch hacked;.png",
        "a&calc&.png",
        "$(touch hacked).png",
        "`touch hacked`.png",
        "$HOME ${HOME}.png",
        "~ # * [a-z] {a,b} !! !x.png",
        "%PATH%.png",
        "100%.png",
        "a^b^^c.png",
        "@(calc).png",
        "\u{201c}+(calc)+\u{201d} $x.png",
        "スクリーンショット 2026-01-02 3.04.05.png",
    ];

    #[test]
    fn escape_quotes_specials_only() {
        assert_eq!(
            escape("/Users/me/Desktop/スクリーンショット 2020-01-02 03.04.05.png"),
            "/Users/me/Desktop/スクリーンショット\\ 2020-01-02\\ 03.04.05.png"
        );
        assert_eq!(escape("/tmp/a'b(1)&$x.jpg"), "/tmp/a\\'b\\(1\\)\\&\\$x.jpg");
        assert_eq!(escape("/tmp/plain-name_1+2,3:4@5%6.webp"), "/tmp/plain-name_1+2,3:4@5%6.webp");
    }

    fn quote(reader: Reader, path: &str) -> Result<String, Useless> {
        reader.quote(Path::new(path))
    }

    /// Asked of the shells themselves: each of these has to be one word, and the same one.
    #[cfg(unix)]
    #[test]
    fn a_shell_reads_every_name_as_it_is() {
        let paths: Vec<String> = NASTY.iter().map(|name| format!("/home/me/{name}")).collect();
        let words: Vec<String> =
            paths.iter().map(|path| quote(Reader::Unix, path).unwrap()).collect();
        let script = format!("printf '%s\\n' {}", words.join(" "));
        for shell in ["sh", "bash", "zsh", "fish"] {
            let run = std::process::Command::new(shell).args(["-c", &script]).output();
            // Not every computer has all of them.
            let Ok(run) = run else { continue };
            let read = String::from_utf8(run.stdout).unwrap();
            assert_eq!(read.lines().collect::<Vec<_>>(), paths, "{shell}");
        }
    }

    /// The same for those of Windows, which have to be asked in the way that a prompt is.
    #[cfg(windows)]
    #[test]
    fn a_shell_of_windows_reads_every_name_as_it_is() {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let folder = std::env::temp_dir().join(format!("yagura quote {}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        // One that Windows can have, too.
        let names: Vec<String> = NASTY.iter().map(|name| name.replace('*', "")).collect();
        let paths: Vec<_> = names.iter().map(|name| folder.join(name)).collect();
        for path in &paths {
            let name = path.file_name().unwrap().to_str().unwrap();
            std::fs::write(path, format!("{name}\r\n")).unwrap();
        }
        let ask = |program: &str, args: &[&str], input: String| {
            let mut child = Command::new(crate::winpath::resolve(program).unwrap())
                .args(args)
                .env("PATH_OF_A_VARIABLE", "filled in")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
            String::from_utf8_lossy(&child.wait_with_output().unwrap().stdout).into_owned()
        };
        // Each file has its own name in it.
        let script = |reader: Reader, command: &str, start: &str| {
            let lines =
                paths.iter().map(|path| format!("{command} {}\r\n", reader.quote(path).unwrap()));
            format!("{start}\r\n{}exit\r\n", lines.collect::<String>())
        };
        let powershell = script(
            Reader::PowerShell,
            "Get-Content -Raw -Encoding UTF8 -LiteralPath",
            "[Console]::OutputEncoding = [Text.Encoding]::UTF8",
        );
        // Without a mark at the start, it takes the letters of a script for others.
        let file = folder.join("ask.ps1");
        std::fs::write(&file, format!("\u{feff}{powershell}")).unwrap();
        let args = ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", file.to_str().unwrap()];
        let read = ask("powershell.exe", &args, String::new());
        for name in &names {
            assert!(read.lines().any(|line| line == name), "{name} in {read}");
        }
        let read = ask("cmd.exe", &["/d", "/q"], script(Reader::Cmd, "type", "@echo off\r\necho."));
        // From a pipe, it only reads ASCII right.
        for name in names.iter().filter(|name| name.is_ascii()) {
            assert!(read.lines().any(|line| line == name), "{name} in {read}");
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_name_that_could_press_keys_is_refused() {
        let readers =
            [Reader::PowerShell, Reader::Cmd, Reader::Other, Reader::Wsl(Some("Ubuntu".into()))];
        for c in ['\n', '\r', '\x1b', '\x03', '\t', '\0', '\x7f', '\u{85}', '\u{9b}'] {
            #[cfg(unix)]
            assert_eq!(quote(Reader::Unix, &format!("/tmp/a{c}b.png")), Err(Useless::Name));
            for reader in &readers {
                let path = format!(r"C:\tmp\a{c}b.png");
                assert_eq!(reader.quote(Path::new(&path)), Err(Useless::Name), "{c:?}");
            }
        }
        // Nor one that ends the quotes it is put in.
        for reader in [Reader::PowerShell, Reader::Cmd, Reader::Other] {
            assert_eq!(quote(reader, "C:\\a\" & calc & \".png"), Err(Useless::Name));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_name_that_is_not_unicode_is_refused() {
        use std::os::unix::ffi::OsStrExt;
        let path = Path::new(std::ffi::OsStr::from_bytes(b"/tmp/\xff.png"));
        assert_eq!(Reader::Unix.quote(path), Err(Useless::Name));
    }

    #[test]
    fn powershell_fills_nothing_in() {
        let quoted = |path: &str| quote(Reader::PowerShell, path).unwrap();
        assert_eq!(quoted(r"C:\Users\me\a-1_b.png"), r"C:\Users\me\a-1_b.png");
        assert_eq!(quoted(r"C:\My shots\a.png"), r"'C:\My shots\a.png'");
        assert_eq!(quoted(r"C:\$env:PATH $(calc) `n.png"), r"'C:\$env:PATH $(calc) `n.png'");
        assert_eq!(quoted(r"C:\画像.png"), r"'C:\画像.png'");
        // An array, and something to fill in from a table.
        assert_eq!((quoted(r"C:\a,b"), quoted("C:\\@x")), (r"'C:\a,b'".into(), "'C:\\@x'".into()));
        assert_eq!(quoted(r"C:\it's.png"), "\"C:\\it's.png\"");
        assert_eq!(quoted(r"C:\it's $x.png"), r"'C:\it''s $x.png'");
        assert_eq!(quoted("C:\\\u{2019};calc;$x"), "'C:\\\u{2019}\u{2019};calc;$x'");
    }

    #[test]
    fn cmd_fills_nothing_in() {
        let quoted = |path: &str| quote(Reader::Cmd, path).unwrap();
        assert_eq!(quoted(r"C:\Users\me\a.png"), r"C:\Users\me\a.png");
        assert_eq!(quoted(r"C:\My shots\a^b&calc.png"), "\"C:\\My shots\\a^b&calc.png\"");
        assert_eq!(quoted(r"C:\100%.png"), "\"C:\\100%.png\"");
        assert_eq!(quoted(r"C:\%PATH%.png"), "\"C:\\\"^%\"PATH\"^%\".png\"");
    }

    #[test]
    fn wsl_has_the_files_of_windows_elsewhere() {
        let quoted = |path: &str| quote(Reader::Wsl(Some("Ubuntu".into())), path);
        assert_eq!(quoted(r"C:\Users\me\My shot.png").unwrap(), r"/mnt/c/Users/me/My\ shot.png");
        assert_eq!((quoted(r"D:\").unwrap(), quoted(r"d:\a").unwrap()), ("/mnt/d/".into(), "/mnt/d/a".into()));
        // Its own ones.
        assert_eq!(quoted(r"\\wsl$\Ubuntu\home\me\a.png").unwrap(), "/home/me/a.png");
        assert_eq!(quoted(r"\\wsl.localhost\ubuntu\home\me\$x").unwrap(), r"/home/me/\$x");
        assert_eq!(quoted(r"\\wsl.localhost\Ubuntu").unwrap(), "/");
        // Names that Windows cannot have.
        assert_eq!(quoted("\\\\wsl$\\Ubuntu\\a\u{f03a}b\u{f05c}c").unwrap(), r"/a:b\\c");
        assert_eq!(quoted("C:\\a\u{f03f}").unwrap(), r"/mnt/c/a\?");
        assert_eq!(quoted("\\\\wsl$\\Ubuntu\\a\u{f00a}b"), Err(Useless::Name));
        // Those of another one, and of a server.
        for path in [r"\\wsl$\Debian\home\me\a.png", r"\\server\share\a.png", r"\\wsl$", "a.png"] {
            assert_eq!(quoted(path), Err(Useless::Elsewhere), "{path}");
        }
        assert_eq!(quote(Reader::Wsl(None), r"\\wsl$\Ubuntu\a"), Err(Useless::Elsewhere));
        assert_eq!(quote(Reader::Wsl(None), r"C:\a").unwrap(), "/mnt/c/a");
    }

    #[test]
    fn the_shell_in_the_foreground_is_the_one_that_reads() {
        let native = |program: &str| Kind::Native { program: program.into(), args: Vec::new() };
        let of = |kind: &Kind, runs| Reader::on_windows(kind, runs);
        let (pwsh, cmd) = (native(r"C:\Program Files\PowerShell\7\pwsh.exe"), native("cmd.exe"));
        for runs in [None, Some("pwsh"), Some("claude"), Some("node")] {
            assert_eq!(of(&pwsh, runs), Reader::PowerShell, "{runs:?}");
        }
        assert_eq!((of(&cmd, None), of(&cmd, Some("claude"))), (Reader::Cmd, Reader::Cmd));
        // One in the other.
        assert_eq!((of(&pwsh, Some("cmd")), of(&cmd, Some("powershell"))), (Reader::Cmd, Reader::PowerShell));
        assert_eq!((of(&cmd, Some("wsl")), of(&cmd, Some("ssh"))), (Reader::Wsl(None), Reader::Other));
        assert_eq!(of(&native(r"C:\Program Files\Git\bin\bash.exe"), None), Reader::Other);
        assert_eq!(of(&native("xonsh.exe"), None), Reader::Other);
        let wsl = Kind::Wsl { distro: Some("Ubuntu".into()) };
        assert_eq!(of(&wsl, Some("cmd")), Reader::Wsl(Some("Ubuntu".into())));
        assert_eq!(quote(Reader::Other, r"C:\it's $x.png").unwrap(), r"'C:\it'\''s $x.png'");
    }
}
