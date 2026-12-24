//! OS notifications, sent through the scripting host each OS comes with.
//!
//! What a notification says is a tab title, and that is whatever a program,
//! a remote host or a directory name put there. So the scripts are fixed and
//! the text reaches them as data, never as part of the source. Escaping it
//! into a PowerShell string literal would not be enough: PowerShell ends a
//! '...' literal at U+2018-U+201B as well as at '.

#[cfg(any(windows, target_os = "macos", test))]
use std::process::Command;

/// Fire a notification. Best-effort; failures are ignored.
pub fn send(title: &str, body: &str) {
    #[cfg(target_os = "macos")]
    spawn(osascript(title, body));
    #[cfg(windows)]
    if let Some(system) = crate::winpath::system_dir() {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut cmd = powershell(&crate::winpath::powershell_in(&system), title, body);
        cmd.current_dir(system).creation_flags(CREATE_NO_WINDOW);
        spawn(cmd);
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = (title, body);
}

#[cfg(any(windows, target_os = "macos"))]
fn spawn(mut cmd: Command) {
    use std::process::Stdio;
    let _ = cmd.stdout(Stdio::null()).stderr(Stdio::null()).spawn();
}

/// AppleScript that shows its two arguments.
#[cfg(any(target_os = "macos", test))]
const NOTIFY_APPLESCRIPT: [&str; 3] = [
    "on run argv",
    "display notification (item 2 of argv) with title (item 1 of argv)",
    "end run",
];

#[cfg(any(target_os = "macos", test))]
fn osascript(title: &str, body: &str) -> Command {
    let mut cmd = Command::new("/usr/bin/osascript");
    for line in NOTIFY_APPLESCRIPT {
        cmd.args(["-e", line]);
    }
    // Without the `--`, text starting with `-e` would be one more statement.
    cmd.args(["--", title, body]);
    cmd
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
fn powershell(program: &str, title: &str, body: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg([TOAST_XML_PS, TOAST_SHOW_PS].concat())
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
    ];

    fn args(cmd: &Command) -> Vec<&str> {
        cmd.get_args().map(|arg| arg.to_str().unwrap()).collect()
    }

    fn env<'a>(cmd: &'a Command, name: &str) -> Option<&'a str> {
        cmd.get_envs().find(|(key, _)| *key == name)?.1?.to_str()
    }

    #[test]
    fn powershell_gets_the_text_as_data_only() {
        let plain = powershell("powershell.exe", "yagura", "done");
        for text in HOSTILE {
            let cmd = powershell("powershell.exe", text, text);
            assert_eq!(args(&cmd), args(&plain), "the command line depends on {text}");
            assert_eq!(env(&cmd, TITLE_VAR), Some(*text));
            assert_eq!(env(&cmd, BODY_VAR), Some(*text));
        }
        assert!(TOAST_XML_PS.contains(&format!("$env:{TITLE_VAR};")));
        assert!(TOAST_XML_PS.contains(&format!("$env:{BODY_VAR};")));
    }

    #[test]
    fn osascript_gets_the_text_as_arguments_only() {
        for text in HOSTILE {
            let cmd = osascript("yagura", text);
            assert_eq!(cmd.get_program(), "/usr/bin/osascript");
            let args = args(&cmd);
            let end = args.iter().position(|arg| *arg == "--").expect("end of options");
            let script: Vec<&str> = NOTIFY_APPLESCRIPT.iter().flat_map(|line| ["-e", line]).collect();
            assert_eq!(args[..end], script);
            assert_eq!(args[end + 1..], ["yagura", text]);
        }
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
                .arg([TOAST_XML_PS, print].concat())
                .env(TITLE_VAR, "yagura")
                .env(BODY_VAR, text)
                .output()
                .expect("run pwsh");
            assert_eq!(
                String::from_utf8_lossy(&out.stdout),
                format!(
                    "2|<toast><visual><binding template=\"ToastGeneric\"><text>yagura</text>\
                     <text>{}</text></binding></visual></toast>",
                    escape(text)
                ),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}
