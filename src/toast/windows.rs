//! On Windows, the system shows notifications ("toasts") for whoever has an identity: an
//! AppUserModelID that it knows. The installer registers one, with the name and the icon
//! that a notification has then. A yagura that was not installed borrows the one of
//! Windows PowerShell, so its notifications say that they are from there.
//!
//! A click is told to the object that was shown, in this process. So it is always one of
//! this yagura, and there is nothing in the system that others could call.
//!
//! All of it happens on a thread of its own, because the system can take its time.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager, ToastNotifier};
use windows::core::{HSTRING, Result, h};
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{HKEY_CLASSES_ROOT, RRF_RT_REG_SZ, RegGetValueW};

use super::{Click, Clicked, TITLE, Toast, failed};

/// As in windows/yagura.iss.
const OWN: &str = "BettaLab.yagura";
const POWERSHELL: &str =
    r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe";

/// The notifications of this yagura.
pub struct Toasts(Sender<Event>);

enum Event {
    Show(Toast),
    Clear(u64),
    /// Take all of them back, and say when that is done.
    End(Sender<()>),
}

impl Toasts {
    pub fn new(clicked: Clicked) -> Self {
        let (sender, events) = mpsc::channel();
        std::thread::spawn(move || {
            let mut desk = None;
            let clicked = Arc::new(clicked);
            for event in events {
                match event {
                    Event::Show(toast) => {
                        let shown = match &mut desk {
                            Some(desk) => Ok(desk),
                            None => Desk::new().map(|new| desk.insert(new)),
                        };
                        if let Err(err) = shown.and_then(|desk| desk.show(&toast, &clicked)) {
                            failed(err);
                        }
                    }
                    Event::Clear(pane) => {
                        if let Some(desk) = &mut desk {
                            desk.clear(pane);
                        }
                    }
                    Event::End(done) => {
                        if let Some(mut desk) = desk.take() {
                            let panes: Vec<u64> = desk.shown.keys().copied().collect();
                            panes.into_iter().for_each(|pane| desk.clear(pane));
                        }
                        let _ = done.send(());
                    }
                }
            }
        });
        Self(sender)
    }

    pub fn show(&self, toast: Toast) {
        let _ = self.0.send(Event::Show(toast));
    }

    /// The user has seen that pane.
    pub fn clear(&self, pane: u64) {
        let _ = self.0.send(Event::Clear(pane));
    }

    /// Yagura ends, and a click would do nothing any more.
    pub fn end(&self) {
        let (done, wait) = mpsc::channel();
        if self.0.send(Event::End(done)).is_ok() {
            let _ = wait.recv_timeout(Duration::from_millis(500));
        }
    }
}

struct Desk {
    app: HSTRING,
    notifier: ToastNotifier,
    /// Tells the notifications of this yagura from those of others, for which panes with
    /// the same ids are something else.
    group: HSTRING,
    /// By pane. As long as they are here, they tell of clicks.
    shown: HashMap<u64, ToastNotification>,
}

impl Desk {
    fn new() -> Result<Self> {
        let app = HSTRING::from(if registered(OWN) { OWN } else { POWERSHELL });
        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&app)?;
        let group = HSTRING::from(std::process::id().to_string());
        Ok(Self { app, notifier, group, shown: HashMap::new() })
    }

    fn show(&mut self, toast: &Toast, clicked: &Arc<Clicked>) -> Result<()> {
        let pane = toast.pane;
        let new = ToastNotification::CreateToastNotification(&document(toast)?)?;
        // It takes the place of the one with the same tag and group.
        new.SetTag(&tag(pane))?;
        new.SetGroup(&self.group)?;
        let clicked = clicked.clone();
        new.Activated(&TypedEventHandler::new(move |_, _| {
            clicked(Click { pane: Some(pane), token: None });
            Ok(())
        }))?;
        self.notifier.Show(&new)?;
        self.shown.insert(pane, new);
        Ok(())
    }

    fn clear(&mut self, pane: u64) {
        if self.shown.remove(&pane).is_some() {
            // It may be gone already.
            let _ = ToastNotificationManager::History().and_then(|history| {
                history.RemoveGroupedTagWithId(&tag(pane), &self.group, &self.app)
            });
        }
    }
}

/// Whether the system knows it, for this user or for all. It does not say so: what comes
/// from somebody unknown is taken without an error, and not shown.
fn registered(app: &str) -> bool {
    let key = HSTRING::from(format!(r"AppUserModelId\{app}"));
    let (value, none) = (h!("DisplayName"), std::ptr::null_mut());
    // SAFETY: two texts that end with a NUL, and nothing to write to.
    let found = unsafe {
        let (key, value) = (key.as_ptr(), value.as_ptr());
        RegGetValueW(HKEY_CLASSES_ROOT, key, value, RRF_RT_REG_SZ, none, none.cast(), none.cast())
    };
    found == ERROR_SUCCESS
}

fn tag(pane: u64) -> HSTRING {
    HSTRING::from(pane.to_string())
}

/// What is shown. The text is put in as text, so nothing in it is markup.
fn document(toast: &Toast) -> Result<XmlDocument> {
    let document = XmlDocument::new()?;
    // Windows plays a sound unless a toast says that it wants none.
    let audio = if toast.sound { "" } else { r#"<audio silent="true"/>"# };
    document.LoadXml(&HSTRING::from(format!(
        r#"<toast><visual><binding template="ToastGeneric"><text/><text/></binding></visual>{audio}</toast>"#
    )))?;
    let places = document.GetElementsByTagName(h!("text"))?;
    for (at, text) in [TITLE, &toast.text].into_iter().enumerate() {
        let text = document.CreateTextNode(&HSTRING::from(text))?;
        places.Item(at as u32)?.AppendChild(&text)?;
    }
    Ok(document)
}

#[cfg(test)]
mod tests {
    use super::super::HOSTILE;
    use super::*;

    #[test]
    fn only_what_is_registered_counts() {
        // Every Windows has this one.
        assert!(registered("Windows.SystemToast.SecurityAndMaintenance"));
        assert!(!registered("BettaLab.nobody"));
    }

    #[test]
    fn nothing_in_the_text_is_markup() {
        for (text, sound) in HOSTILE.iter().flat_map(|text| [(text, false), (text, true)]) {
            let toast = Toast { pane: 1, text: text.to_string(), sound };
            let document = document(&toast).unwrap();
            let count = |tag| document.GetElementsByTagName(tag).unwrap().Length().unwrap();
            assert_eq!(count(h!("*")), if sound { 5 } else { 6 }, "{text}");
            assert_eq!((count(h!("text")), count(h!("audio"))), (2, u32::from(!sound)));
            // Written down and read again, as on the way to the system.
            let xml = document.GetXml().unwrap();
            let again = XmlDocument::new().unwrap();
            again.LoadXml(&xml).unwrap();
            for document in [document, again] {
                let texts = document.GetElementsByTagName(h!("text")).unwrap();
                let shown = |at| texts.Item(at).unwrap().InnerText().unwrap().to_string();
                assert_eq!([shown(0).as_str(), shown(1).as_str()], ["yagura", *text], "{xml}");
            }
        }
    }
}
