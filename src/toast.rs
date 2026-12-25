//! OS notifications, sent through a program that each OS comes with.
//!
//! What a notification says is a tab title, and that is whatever a program,
//! a remote host or a directory name put there. So the scripts are fixed and
//! the text reaches them as data, never as part of the source. Escaping it
//! into a PowerShell string literal would not be enough: PowerShell ends a
//! '...' literal at U+2018-U+201B as well as at '.
//!
//! yagura never plays a sound itself. Whether there is one is a property of the
//! notification, so that the system can leave it out when the user does not want to be
//! disturbed.

use std::process::Command;
use std::sync::Once;

use crate::diag;

/// Show a notification, with the sound that the system has for them or without any. If
/// that fails, only the log says so.
pub fn send(title: &str, body: &str, sound: bool) {
    #[cfg(target_os = "macos")]
    run(osascript(title, body, sound));
    #[cfg(windows)]
    if let Some(system) = crate::winpath::system_dir() {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut cmd = powershell(&crate::winpath::powershell_in(&system), title, body, sound);
        cmd.current_dir(system).creation_flags(CREATE_NO_WINDOW);
        run(cmd);
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    match crate::helper::command("notify-send") {
        Some(mut cmd) => {
            cmd.args(notify_send(title, body, sound));
            run(cmd);
        }
        None => failed("there is no notify-send"),
    }
}

/// Without waiting for it here: if whatever shows notifications hangs, so does this.
fn run(mut cmd: Command) {
    use std::process::Stdio;
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    std::thread::spawn(move || match cmd.status() {
        Ok(status) if status.success() => {}
        Ok(status) => failed(status),
        Err(err) => failed(err),
    });
}

/// The next one will most likely fail as well, and there can be many of them.
fn failed(why: impl std::fmt::Display) {
    static TOLD: Once = Once::new();
    TOLD.call_once(|| {
        diag::log(format!("could not show a notification: {why} (this is only logged once)"));
    });
}

/// AppleScript that shows its two arguments.
#[cfg(any(target_os = "macos", test))]
const NOTIFY_APPLESCRIPT: [&str; 3] = [
    "on run argv",
    "display notification (item 2 of argv) with title (item 1 of argv)",
    "end run",
];

/// The same with a sound, one of those in /System/Library/Sounds.
#[cfg(any(target_os = "macos", test))]
const NOTIFY_ALOUD_APPLESCRIPT: [&str; 3] = [
    "on run argv",
    "display notification (item 2 of argv) with title (item 1 of argv) sound name \"Ping\"",
    "end run",
];

#[cfg(any(target_os = "macos", test))]
fn osascript(title: &str, body: &str, sound: bool) -> Command {
    let mut cmd = Command::new("/usr/bin/osascript");
    for line in if sound { NOTIFY_ALOUD_APPLESCRIPT } else { NOTIFY_APPLESCRIPT } {
        cmd.args(["-e", line]);
    }
    // Without the `--`, text starting with `-e` would be one more statement.
    cmd.args(["--", title, body]);
    cmd
}

/// What `notify-send` gets. Its options are only those that the one of Ubuntu 22.04
/// (0.7.9) has: with one that it does not know, it shows nothing at all.
#[cfg(any(not(any(target_os = "macos", windows)), test))]
fn notify_send(title: &str, body: &str, sound: bool) -> Vec<String> {
    // The name of linux/yagura.desktop, and of the icon that comes with it. By that name,
    // desktops also know which settings for notifications are those for yagura.
    let options = ["--app-name=yagura", "--icon=yagura", "--hint=string:desktop-entry:yagura"];
    // From the sound naming specification of freedesktop.org. There is also a hint that
    // forbids a sound, but not for a `notify-send` that old: it is a boolean.
    let sound = sound.then_some("--hint=string:sound-name:message-new-instant");
    let mut args: Vec<String> = options.into_iter().chain(sound).map(Into::into).collect();
    // Without the `--`, text starting with `-` would be an option. The title is shown as
    // it is, and only the body can have markup.
    args.extend(["--".into(), title.into(), plain_body(body)]);
    args
}

/// Text that shows up as it is in the body of a notification on Linux, where `<b>` and
/// `&lt;` have a meaning. Before that, `notify-send` reads escapes like those of C in it:
/// `\074` is a `<`, too.
#[cfg(any(not(any(target_os = "macos", windows)), test))]
fn plain_body(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => plain.push_str("&amp;"),
            '<' => plain.push_str("&lt;"),
            '>' => plain.push_str("&gt;"),
            '\\' => plain.push_str(r"\\"),
            c => plain.push(c),
        }
    }
    plain
}

#[cfg(any(windows, test))]
const TITLE_VAR: &str = "YAGURA_TOAST_TITLE";
#[cfg(any(windows, test))]
const BODY_VAR: &str = "YAGURA_TOAST_BODY";

/// Builds the toast's XML in `$d`. The text is put in through the DOM, so it
/// cannot become markup either.
#[cfg(any(windows, test))]
const TOAST_XML_PS: &str = "\
    $d = [xml]'<toast><visual><binding template=\"ToastGeneric\"><text/><text/></binding></visual></toast>'; \
    $t = $d.GetElementsByTagName('text'); \
    $t.Item(0).InnerText = $env:YAGURA_TOAST_TITLE; \
    $t.Item(1).InnerText = $env:YAGURA_TOAST_BODY; ";

/// Windows plays a sound unless a toast says that it wants none.
#[cfg(any(windows, test))]
const TOAST_SILENT_PS: &str = "\
    $d.DocumentElement.AppendChild($d.CreateElement('audio')).SetAttribute('silent', 'true'); ";

/// Shows the toast in `$d` through WinRT, borrowing PowerShell's
/// AppUserModelID (unpackaged apps have none of their own to register toasts
/// under).
#[cfg(any(windows, test))]
const TOAST_SHOW_PS: &str = "\
    $null = [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime]; \
    $null = [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime]; \
    $x = New-Object Windows.Data.Xml.Dom.XmlDocument; $x.LoadXml($d.OuterXml); \
    [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe').Show([Windows.UI.Notifications.ToastNotification]::new($x))";

#[cfg(any(windows, test))]
fn powershell(program: &str, title: &str, body: &str, sound: bool) -> Command {
    let silent = if sound { "" } else { TOAST_SILENT_PS };
    let mut cmd = Command::new(program);
    cmd.args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg([TOAST_XML_PS, silent, TOAST_SHOW_PS].concat())
        .env(TITLE_VAR, title)
        .env(BODY_VAR, body);
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Titles that would do something if any part of them were read as code.
    const HOSTILE: &[&str] = &[
        "x'); Write-Output INJECTED; #",
        // The other characters PowerShell takes for a single quote.
        "x\u{2018}); Write-Output INJECTED; #",
        "x\u{2019}); Write-Output INJECTED; #",
        "x\u{201a}); Write-Output INJECTED; #",
        "x\u{201b}); Write-Output INJECTED; #",
        // And for a double one.
        "x\u{201c}\u{201d}\u{201e}\"; $(Write-Output INJECTED)",
        "</text></binding></visual><actions/>&lt;&bogus;<![CDATA[",
        "\" & (do shell script \"id\") & \"",
        "-edo shell script \"id\"",
        "$env:PATH `whoami` ${x}",
        "--icon=/etc/passwd",
        "<b>x</b> <a href=\"https://example.com\">y</a> &lt;&amp;&#60;",
        // The same `<` for whoever reads escapes in the text.
        r"\074b\076x\x3cb\n\",
    ];

    fn args(cmd: &Command) -> Vec<&str> {
        cmd.get_args().map(|arg| arg.to_str().unwrap()).collect()
    }

    fn env<'a>(cmd: &'a Command, name: &str) -> Option<&'a str> {
        cmd.get_envs().find(|(key, _)| *key == name)?.1?.to_str()
    }

    #[test]
    fn powershell_gets_the_text_as_data_only() {
        for sound in [false, true] {
            let plain = powershell("powershell.exe", "yagura", "done", sound);
            assert_eq!(args(&plain)[3].contains("'silent'"), !sound);
            for text in HOSTILE {
                let cmd = powershell("powershell.exe", text, text, sound);
                assert_eq!(args(&cmd), args(&plain), "the command line depends on {text}");
                assert_eq!(env(&cmd, TITLE_VAR), Some(*text));
                assert_eq!(env(&cmd, BODY_VAR), Some(*text));
            }
        }
        assert!(TOAST_XML_PS.contains(&format!("$env:{TITLE_VAR};")));
        assert!(TOAST_XML_PS.contains(&format!("$env:{BODY_VAR};")));
    }

    #[test]
    fn osascript_gets_the_text_as_arguments_only() {
        for (sound, script) in [(false, NOTIFY_APPLESCRIPT), (true, NOTIFY_ALOUD_APPLESCRIPT)] {
            let script: Vec<&str> = script.iter().flat_map(|line| ["-e", line]).collect();
            for text in HOSTILE {
                let cmd = osascript("yagura", text, sound);
                assert_eq!(cmd.get_program(), "/usr/bin/osascript");
                let args = args(&cmd);
                let end = args.iter().position(|arg| *arg == "--").expect("end of options");
                assert_eq!(args[..end], script);
                assert_eq!(args[end + 1..], ["yagura", text]);
            }
        }
    }

    #[test]
    fn notify_send_gets_the_text_as_its_last_argument_only() {
        for sound in [false, true] {
            let plain = notify_send("yagura", "done", sound);
            assert_eq!(plain.iter().any(|arg| arg.contains("sound-name")), sound);
            assert!(plain.ends_with(&["--".into(), "yagura".into(), "done".into()]));
            for text in HOSTILE {
                let args = notify_send("yagura", text, sound);
                let last = plain.len() - 1;
                assert_eq!(args[..last], plain[..last], "the options depend on {text}");
                assert_eq!(args[last..], [plain_body(text)]);
            }
        }
    }

    #[test]
    fn nothing_in_the_body_is_markup_or_an_escape() {
        for (text, wanted) in [
            ("app: done", "app: done"),
            ("承認待ち 🦀 \"it's\"", "承認待ち 🦀 \"it's\""),
            ("<b>x</b>", "&lt;b&gt;x&lt;/b&gt;"),
            ("&lt;b&gt;", "&amp;lt;b&amp;gt;"),
            (r"\074b\076\n\", r"\\074b\\076\\n\\"),
        ] {
            assert_eq!(plain_body(text), wanted);
        }
        for text in HOSTILE {
            let body = plain_body(text);
            assert!(!body.contains(['<', '>']), "{body}");
            assert!(!body.replace(r"\\", "").contains('\\'), "{body}");
            let rest = ["&amp;", "&lt;", "&gt;"].iter().fold(body, |rest, it| rest.replace(it, ""));
            assert!(!rest.contains('&'), "{rest}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_sound_is_one_that_macos_has() {
        let file = std::path::Path::new("/System/Library/Sounds/Ping.aiff");
        assert!(file.is_file() && NOTIFY_ALOUD_APPLESCRIPT[1].ends_with("sound name \"Ping\""));
    }

    /// The same titles through a real PowerShell. The half of the script that
    /// needs WinRT is left out, so this runs wherever pwsh does.
    #[test]
    #[ignore = "needs PowerShell: YAGURA_TEST_PWSH=/path/to/pwsh cargo test -- --ignored"]
    fn powershell_puts_the_text_in_the_toast_verbatim() {
        let pwsh = std::env::var("YAGURA_TEST_PWSH").expect("YAGURA_TEST_PWSH");
        let print = "[Console]::Out.Write($t.Count.ToString() + '|' + $d.OuterXml)";
        let escape = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        for text in HOSTILE.iter().chain(&["承認待ち 🦀"]) {
            let out = Command::new(&pwsh)
                .args(["-NoProfile", "-NonInteractive", "-Command"])
                .arg([TOAST_XML_PS, TOAST_SILENT_PS, print].concat())
                .env(TITLE_VAR, "yagura")
                .env(BODY_VAR, text)
                .output()
                .expect("run pwsh");
            assert_eq!(
                String::from_utf8_lossy(&out.stdout),
                format!(
                    "2|<toast><visual><binding template=\"ToastGeneric\"><text>yagura</text>\
                     <text>{}</text></binding></visual><audio silent=\"true\" /></toast>",
                    escape(text)
                ),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}
