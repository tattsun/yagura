//! OS notifications about the agents, and what happens when the user clicks on one.
//!
//! What a notification says is a tab title, and that is whatever a program, a remote host
//! or a directory name put there. It only ever reaches the system as a value: there is no
//! command line and no script that it is a part of, and where the system reads markup, it
//! is escaped.
//!
//! There is one notification for each pane. The next one takes its place, and it goes away
//! when the user has seen the pane. A click tells which pane it was, by its id. Ids start
//! from 0 in every yagura, so a click on a notification of another one, or of one that has
//! ended, must not count: each system has its own way to tell them apart.
//!
//! yagura never plays a sound itself. Whether there is one is a property of the
//! notification, so that the system can leave it out when the user does not want to be
//! disturbed.

use std::fmt::Display;
use std::sync::Once;
use std::time::Duration;

use crate::diag;

#[cfg(not(any(target_os = "macos", windows)))]
mod dbus;
#[cfg(not(any(target_os = "macos", windows)))]
#[path = "toast/linux.rs"]
mod system;
#[cfg(target_os = "macos")]
#[path = "toast/macos.rs"]
mod system;
#[cfg(windows)]
#[path = "toast/windows.rs"]
mod system;

pub use system::Toasts;

/// Above the text of every notification.
const TITLE: &str = "yagura";

/// What a notification is about.
#[derive(Clone, Debug)]
pub struct Toast {
    pub pane: u64,
    pub text: String,
    /// With the sound that the system has for them.
    pub sound: bool,
}

/// The user has clicked on one.
#[derive(Debug)]
pub struct Click {
    /// None if it is from a yagura that has ended.
    pub pane: Option<u64>,
    /// What Wayland wants to see before it lets yagura come to the front.
    pub token: Option<String>,
}

/// How long macOS may take to bring apps to the front after a click.
pub const IN_FRONT: Duration = Duration::from_millis(300);

/// What to do with a click. It is called on any thread.
type Clicked = Box<dyn Fn(Click) + Send + Sync>;

/// The next one will most likely fail as well, and there can be many of them.
fn failed(why: impl Display) {
    static TOLD: Once = Once::new();
    TOLD.call_once(|| {
        diag::log(format!("could not show a notification: {why} (this is only logged once)"));
    });
}

/// Titles that would do something if any part of them were read as code or markup.
#[cfg(test)]
const HOSTILE: &[&str] = &[
    "x'); Write-Output INJECTED; #",
    "x\u{2018}\u{2019}\u{201a}\u{201b}); Write-Output INJECTED; #",
    "x\u{201c}\u{201d}\u{201e}\"; $(Write-Output INJECTED)",
    "</text></binding></visual><actions/>&lt;&bogus;<![CDATA[",
    "]]><audio src=\"x\"/><?xml version='1.0'?><!-- ",
    "\" & (do shell script \"id\") & \"",
    "-edo shell script \"id\"",
    "$env:PATH `whoami` ${x} %s %@ %n",
    "--icon=/etc/passwd",
    "<b>x</b> <a href=\"https://example.com\">y</a> <img src=\"/etc/passwd\"/> &lt;&amp;&#60;",
    r"\074b\076x\x3cb\n\",
    "承認待ち 🦀",
    "",
];
