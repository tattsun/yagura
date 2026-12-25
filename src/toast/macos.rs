//! On macOS, `UNUserNotificationCenter` shows notifications. It asks the user whether
//! yagura may do that, and yagura has it ask for the first notification, not at the start:
//! by then, there is a reason to say yes.
//!
//! That only works for an app that is signed. If yagura runs without its .app, as after
//! `cargo run`, or if the system does not want this one, `osascript` shows them as it did
//! before. A click on those does nothing. But if the user has said no, there are none.
//!
//! The answer is asked for each time. The system only asks the user once, and so a change
//! in its settings counts for the next notification.
//!
//! The framework is loaded while yagura runs, because macOS 10.13 does not have it.

use std::collections::{HashMap, HashSet};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use block2::{Block, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, NSObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_foundation::{NSArray, NSBundle, NSString};

use super::{Click, Clicked, IN_FRONT, TITLE, Toast, failed};

/// `UNAuthorizationOptions`: a sound, and to be shown.
const MAY: usize = 1 << 1 | 1 << 2;
/// `UNNotificationPresentationOptions`: the same, while yagura is in front.
const PRESENT: usize = 1 << 1 | 1 << 2;
/// `UNAuthorizationStatusDenied`.
const DENIED: isize = 1;

/// The notifications of this yagura.
pub struct Toasts {
    ours: Arc<Ours>,
    /// The center does not keep it.
    _delegate: Option<Retained<Delegate>>,
}

/// What the system's answers and clicks are looked up in. They come on other threads.
struct Ours {
    /// Different in every yagura that ever runs.
    mark: String,
    desk: Mutex<Desk>,
}

#[derive(Default)]
struct Desk {
    /// The user is being asked. That can take a while, and as long as it does, the system
    /// says no to whoever asks again.
    asking: bool,
    /// By pane, what is to be shown when there is an answer.
    waiting: HashMap<u64, Toast>,
    /// The panes with a notification.
    shown: HashSet<u64>,
}

impl Desk {
    /// Whether the system has to be asked now.
    fn wait(&mut self, toast: Toast) -> bool {
        self.waiting.insert(toast.pane, toast);
        !std::mem::replace(&mut self.asking, true)
    }

    /// There is an answer. What is left is what the user has not seen in the meantime.
    fn answered(&mut self, granted: bool) -> Vec<Toast> {
        self.asking = false;
        let toasts: Vec<Toast> = self.waiting.drain().map(|(_, toast)| toast).collect();
        if granted {
            self.shown.extend(toasts.iter().map(|toast| toast.pane));
        }
        toasts
    }

    /// Whether there is a notification to take back.
    fn seen(&mut self, pane: u64) -> bool {
        self.waiting.remove(&pane);
        self.shown.remove(&pane)
    }
}

impl Ours {
    fn new() -> Self {
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let mark = format!("{}-{}", std::process::id(), since.as_nanos());
        Self { mark, desk: Mutex::default() }
    }

    /// What the system calls the notification of a pane. The next one with that name takes
    /// its place.
    fn name(&self, pane: u64) -> String {
        format!("{}-{pane}", self.mark)
    }

    fn pane(&self, name: &str) -> Option<u64> {
        name.strip_prefix(&self.mark)?.strip_prefix('-')?.parse().ok()
    }

    /// The process that a notification of another yagura is from.
    fn other(&self, name: &str) -> Option<i32> {
        let (pid, _) = name.split_once('-').filter(|_| self.pane(name).is_none())?;
        pid.parse().ok().filter(|pid| *pid > 0 && *pid != std::process::id() as i32)
    }
}

/// Brings that yagura to the front. If several run, the system tells only one of them of a
/// click, whichever it was for. That one cannot tell the other about the pane: anybody
/// could call into yagura if there were a way to do that.
fn bring(pid: i32) -> Option<()> {
    let app = move || -> Option<Retained<AnyObject>> {
        let class = class(c"NSRunningApplication")?;
        let app: Option<Retained<AnyObject>> =
            unsafe { msg_send![class, runningApplicationWithProcessIdentifier: pid] };
        let name: Option<Retained<NSString>> = unsafe { msg_send![app.as_ref()?, bundleIdentifier] };
        app.filter(|_| name.is_some() && name == NSBundle::mainBundle().bundleIdentifier())
    };
    app()?;
    std::thread::spawn(move || {
        // The system brings one to the front as well, and may take a moment.
        std::thread::sleep(IN_FRONT);
        if let Some(app) = app() {
            // `NSApplicationActivateIgnoringOtherApps`.
            let _: bool = unsafe { msg_send![&app, activateWithOptions: 2usize] };
        }
    });
    Some(())
}

impl Toasts {
    pub fn new(clicked: Clicked) -> Self {
        let ours = Arc::new(Ours::new());
        let delegate = center().map(|center| {
            let delegate = Delegate::new(Told { ours: ours.clone(), clicked });
            let _: () = unsafe { msg_send![&center, setDelegate: &*delegate] };
            delegate
        });
        Self { ours, _delegate: delegate }
    }

    pub fn show(&self, toast: Toast) {
        let Some(center) = center() else { return osascript(&toast) };
        if !self.ours.desk.lock().unwrap().wait(toast) {
            return;
        }
        let ours = self.ours.clone();
        let answer = RcBlock::new(move |granted: Bool, _: *mut AnyObject| {
            let granted = granted.as_bool();
            // Until they are on their way. Otherwise, one could be taken back before.
            let mut desk = ours.desk.lock().unwrap();
            for toast in desk.answered(granted) {
                if granted {
                    add(&toast, &ours.name(toast.pane));
                } else {
                    unless_denied(toast);
                }
            }
        });
        let _: () = unsafe {
            msg_send![&center, requestAuthorizationWithOptions: MAY, completionHandler: &*answer]
        };
    }

    /// The user has seen that pane.
    pub fn clear(&self, pane: u64) {
        if self.ours.desk.lock().unwrap().seen(pane) {
            remove(&[self.ours.name(pane)]);
        }
    }

    /// Yagura ends. A click would start it again, but the pane would be gone.
    pub fn end(&self) {
        let panes = std::mem::take(&mut self.ours.desk.lock().unwrap().shown);
        if !panes.is_empty() {
            remove(&panes.into_iter().map(|pane| self.ours.name(pane)).collect::<Vec<_>>());
        }
    }
}

fn class(name: &std::ffi::CStr) -> Option<&'static AnyClass> {
    AnyClass::get(name)
}

/// None if this is not an app, or macOS is too old. Without an app, asking for it would end
/// yagura.
fn center() -> Option<Retained<AnyObject>> {
    let app = NSBundle::mainBundle();
    if app.bundleIdentifier().is_none() || !app.bundlePath().to_string().ends_with(".app") {
        return None;
    }
    let framework = "/System/Library/Frameworks/UserNotifications.framework";
    let framework = NSBundle::bundleWithPath(&NSString::from_str(framework))?;
    // SAFETY: it is part of the system, and nothing happens if it is loaded already.
    if !unsafe { framework.load() } {
        return None;
    }
    unsafe { msg_send![class(c"UNUserNotificationCenter")?, currentNotificationCenter] }
}

/// The user allows them.
fn add(toast: &Toast, name: &str) {
    let done = RcBlock::new(|error: *mut AnyObject| {
        // SAFETY: an NSError, or nil.
        if let Some(error) = unsafe { error.as_ref() } {
            let why: Retained<NSString> = unsafe { msg_send![error, localizedDescription] };
            failed(why);
        }
    });
    let shown = || {
        let center = center()?;
        let content = content(toast)?;
        // SAFETY: with the types that the documentation has for these.
        unsafe {
            let request: Retained<AnyObject> = msg_send![
                class(c"UNNotificationRequest")?,
                requestWithIdentifier: &*NSString::from_str(name),
                content: &*content,
                trigger: None::<&AnyObject>,
            ];
            let _: () =
                msg_send![&center, addNotificationRequest: &*request, withCompletionHandler: &*done];
        }
        Some(())
    };
    if shown().is_none() {
        failed("a part of UserNotifications is missing");
    }
}

/// `UNNotificationContent` with the text.
fn content(toast: &Toast) -> Option<Retained<AnyObject>> {
    let class_of_it = class(c"UNMutableNotificationContent")?;
    // SAFETY: with the types that the documentation has for these.
    unsafe {
        let content: Retained<AnyObject> = msg_send![class_of_it, new];
        let _: () = msg_send![&content, setTitle: &*NSString::from_str(TITLE)];
        let _: () = msg_send![&content, setBody: &*NSString::from_str(&toast.text)];
        if toast.sound {
            let sound: Retained<AnyObject> = msg_send![class(c"UNNotificationSound")?, defaultSound];
            let _: () = msg_send![&content, setSound: &*sound];
        }
        Some(content)
    }
}

/// yagura may not show it. Either the user does not want any, or the system does not take
/// them from this yagura, and then there is the other way.
fn unless_denied(toast: Toast) {
    let Some(center) = center() else { return };
    let look = RcBlock::new(move |settings: *mut AnyObject| {
        // SAFETY: UNNotificationSettings, which is never nil.
        let status: isize = unsafe { msg_send![settings, authorizationStatus] };
        if status == DENIED {
            failed("they are turned off for yagura in the settings of macOS");
        } else {
            osascript(&toast);
        }
    });
    let _: () = unsafe { msg_send![&center, getNotificationSettingsWithCompletionHandler: &*look] };
}

fn remove(names: &[String]) {
    let Some(center) = center() else { return };
    let names: Vec<_> = names.iter().map(|name| NSString::from_str(name)).collect();
    let names = NSArray::from_retained_slice(&names);
    let _: () = unsafe { msg_send![&center, removeDeliveredNotificationsWithIdentifiers: &*names] };
}

/// What the delegate has to know.
struct Told {
    ours: Arc<Ours>,
    clicked: Clicked,
}

define_class!(
    // SAFETY: NSObject asks nothing of those that are made from it.
    #[unsafe(super(NSObject))]
    #[name = "YaguraNotifications"]
    #[ivars = Told]
    struct Delegate;

    // As UNUserNotificationCenterDelegate has them.
    impl Delegate {
        /// One about another tab, while the user is in yagura. Without this, it would not
        /// be shown.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(&self, _: &AnyObject, _: &AnyObject, done: &Block<dyn Fn(usize)>) {
            done.call((PRESENT,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(&self, _: &AnyObject, response: &AnyObject, done: &Block<dyn Fn()>) {
            // SAFETY: with the types that the documentation has for these.
            let name: Retained<NSString> = unsafe {
                let notification: Retained<AnyObject> = msg_send![response, notification];
                let request: Retained<AnyObject> = msg_send![&notification, request];
                msg_send![&request, identifier]
            };
            let Told { ours, clicked } = self.ivars();
            let name = name.to_string();
            if ours.other(&name).and_then(bring).is_none() {
                clicked(Click { pane: ours.pane(&name), token: None });
            }
            done.call(());
        }
    }
);

impl Delegate {
    fn new(told: Told) -> Retained<Self> {
        let new = Self::alloc().set_ivars(told);
        // SAFETY: the one of NSObject takes nothing.
        unsafe { msg_send![super(new), init] }
    }
}

/// AppleScript that shows its two arguments.
const SCRIPT: &str = "display notification (item 2 of argv) with title (item 1 of argv)";
/// With one of the sounds in /System/Library/Sounds.
const SOUND: &str = " sound name \"Ping\"";

fn osascript(toast: &Toast) {
    let mut command = script(toast);
    std::thread::spawn(move || match command.status() {
        Ok(status) if status.success() => {}
        Ok(status) => failed(status),
        Err(err) => failed(err),
    });
}

fn script(toast: &Toast) -> Command {
    let mut command = Command::new("/usr/bin/osascript");
    let show = [SCRIPT, if toast.sound { SOUND } else { "" }].concat();
    command.args(["-e", "on run argv", "-e", &show, "-e", "end run"]);
    // Without the `--`, text starting with `-e` would be one more statement.
    command.args(["--", TITLE, &toast.text]);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    command
}

#[cfg(test)]
mod tests {
    use super::super::HOSTILE;
    use super::*;

    #[test]
    fn osascript_gets_the_text_as_an_argument_only() {
        assert!(std::path::Path::new("/System/Library/Sounds/Ping.aiff").is_file());
        for (text, sound) in HOSTILE.iter().flat_map(|text| [(text, false), (text, true)]) {
            let command = script(&Toast { pane: 1, text: text.to_string(), sound });
            assert_eq!(command.get_program(), "/usr/bin/osascript");
            let args: Vec<&str> = command.get_args().map(|arg| arg.to_str().unwrap()).collect();
            let show = if sound { [SCRIPT, SOUND].concat() } else { SCRIPT.into() };
            let fixed = ["-e", "on run argv", "-e", &show, "-e", "end run", "--", "yagura"];
            assert_eq!(args[..8], fixed);
            assert_eq!(args[8..], [*text]);
        }
    }

    #[test]
    fn the_tests_are_no_app() {
        assert!(center().is_none());
    }

    #[test]
    fn only_a_click_on_one_of_ours_leads_to_a_pane() {
        let (ours, other) = (Ours::new(), Ours::new());
        assert_eq!(ours.pane(&ours.name(5)), Some(5));
        for name in [other.name(5), "5".into(), "-5".into(), String::new(), ours.mark.clone()] {
            assert_eq!(ours.pane(&name), None, "{name}");
        }
        assert_eq!(ours.other("123-456-5"), Some(123));
        for name in [&*ours.name(5), "0-456-5", "-5-456-5", "x-456-5", "5", ""] {
            assert_eq!(ours.other(name), None, "{name}");
        }
    }

    #[test]
    fn what_comes_while_the_user_is_asked_is_shown_after_a_yes() {
        let toast = |pane, text: &str| Toast { pane, text: text.into(), sound: false };
        let mut desk = Desk::default();
        assert!(desk.wait(toast(1, "a")));
        for toast in [toast(2, "b"), toast(1, "c"), toast(3, "d")] {
            assert!(!desk.wait(toast));
        }
        // It is not there yet, and will not be.
        assert!(!desk.seen(3));
        let mut texts: Vec<_> = desk.answered(true).into_iter().map(|toast| toast.text).collect();
        texts.sort();
        assert_eq!(texts, ["b", "c"]);
        assert!(desk.seen(1) && !desk.seen(1) && desk.seen(2));

        // The user may change their mind, so the next one asks again.
        assert!(desk.wait(toast(1, "e")));
        assert_eq!(desk.answered(false).len(), 1);
        assert!(!desk.seen(1));
        assert!(desk.wait(toast(1, "f")));
    }
}
