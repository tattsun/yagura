//! On Linux, a service of the desktop shows notifications, and yagura talks to it over
//! D-Bus: <https://specifications.freedesktop.org/notification/latest/>
//!
//! `notify-send` could do some of that, but not enough. The one of Ubuntu 22.04 cannot say
//! that somebody has clicked, none of them can take a notification back, and none tells the
//! token without which yagura does not get to the front with Wayland.
//!
//! All of it happens on a thread of its own, which waits most of the time. It connects for
//! the first notification.
//!
//! Every notification has a number from the service. Clicks are told to every program that
//! listens, with that number, so only those that yagura has got itself count.

use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use super::dbus::{self, Kind, Message, Method, Value, Writer};
use super::{Click, Clicked, TITLE, Toast, failed};

const SERVICE: &str = "org.freedesktop.Notifications";

/// The name of linux/yagura.desktop, and of the icon that comes with it. By that name,
/// desktops also know which settings for notifications are those for yagura.
const APP: &str = "yagura";

/// How long the service may take. It may have to be started first.
const PATIENCE: Duration = Duration::from_secs(20);

const fn of_the_service(name: &'static str, takes: &'static str) -> Method<'static> {
    let path = "/org/freedesktop/Notifications";
    Method { service: SERVICE, path, interface: SERVICE, name, takes }
}

const fn of_the_bus(name: &'static str, takes: &'static str) -> Method<'static> {
    let bus = "org.freedesktop.DBus";
    Method { service: bus, path: "/org/freedesktop/DBus", interface: bus, name, takes }
}

const HELLO: Method = of_the_bus("Hello", "");
const ADD_MATCH: Method = of_the_bus("AddMatch", "s");
const GET_CAPABILITIES: Method = of_the_service("GetCapabilities", "");
const NOTIFY: Method = of_the_service("Notify", "susssasa{sv}i");
const CLOSE: Method = of_the_service("CloseNotification", "u");

/// The notifications of this yagura.
pub struct Toasts(Sender<Event>);

enum Event {
    Show(Toast),
    Clear(u64),
    /// Take all of them back, and say when that is done.
    End(Sender<()>),
    /// From the connection with that number. None: it has ended.
    Came(usize, Option<Message>),
}

impl Toasts {
    pub fn new(clicked: Clicked) -> Self {
        let (sender, events) = mpsc::channel();
        let back = sender.clone();
        std::thread::spawn(move || {
            let (later, shown) = (VecDeque::new(), HashMap::new());
            let mut desk = Desk { events, back, later, bus: None, buses: 0, shown, token: None };
            desk.run(&clicked);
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

/// The number of a notification, and the service that has given it. After a restart, the
/// service has another name and begins to count again.
type Number = (String, u32);

struct Desk {
    events: Receiver<Event>,
    back: Sender<Event>,
    /// What has come while something else was waited for.
    later: VecDeque<Event>,
    bus: Option<Bus>,
    /// How many connections there have been.
    buses: usize,
    /// By pane.
    shown: HashMap<u64, Number>,
    /// Comes right before the click that it is for.
    token: Option<(Number, String)>,
}

struct Bus {
    stream: UnixStream,
    serial: u32,
}

/// The thread that reads has the same connection, and ends with it.
impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

impl Bus {
    fn send(&mut self, method: &Method, answer: bool, body: &Writer) -> Result<u32, String> {
        self.serial += 1;
        let message = dbus::call(method, self.serial, answer, body);
        self.stream.write_all(&message).map_err(|err| err.to_string())?;
        Ok(self.serial)
    }
}

impl Desk {
    fn run(&mut self, clicked: &Clicked) {
        while let Some(event) = self.later.pop_front().or_else(|| self.events.recv().ok()) {
            match event {
                Event::Show(toast) => {
                    if let Err(why) = self.show(&toast) {
                        failed(why);
                    }
                }
                Event::Clear(pane) => self.clear(pane),
                Event::End(done) => {
                    let panes: Vec<u64> = self.shown.keys().copied().collect();
                    panes.into_iter().for_each(|pane| self.clear(pane));
                    let _ = done.send(());
                }
                Event::Came(bus, message) if bus == self.buses => match message {
                    Some(message) => {
                        if let Some(click) = self.signal(&message) {
                            clicked(click);
                        }
                    }
                    // The next notification connects again.
                    None => self.bus = None,
                },
                Event::Came(..) => {}
            }
        }
    }

    fn show(&mut self, toast: &Toast) -> Result<(), String> {
        self.connect()?;
        // The desktop may be another one than the last time.
        let answer = self.call(&GET_CAPABILITIES, &Writer::default())?;
        let can = answer.body().strs().unwrap_or_default();
        let before = self.shown.get(&toast.pane).filter(|(service, _)| *service == answer.sender);
        let body = body(toast, before.map_or(0, |(_, number)| *number), &can);
        let answer = self.call(&NOTIFY, &body)?;
        let number = answer.body().u32().ok_or("the answer to it cannot be read")?;
        self.shown.insert(toast.pane, (answer.sender, number));
        Ok(())
    }

    fn clear(&mut self, pane: u64) {
        if let (Some((service, number)), Some(bus)) = (self.shown.remove(&pane), &mut self.bus) {
            // Only the service that has given the number. For another one that has started
            // since, it can be the notification of another program.
            let close = Method { service: &service, ..CLOSE };
            // It may be gone already, and that is an error. So there is nothing to wait for.
            let _ = bus.send(&close, false, Writer::default().u32(number));
        }
    }

    fn connect(&mut self) -> Result<(), String> {
        if self.bus.is_some() {
            return Ok(());
        }
        let stream = dbus::connect().map_err(|err| err.to_string())?;
        let mut from = stream.try_clone().map_err(|err| err.to_string())?;
        self.buses += 1;
        let (number, back) = (self.buses, self.back.clone());
        std::thread::spawn(move || {
            while let Ok(message) = Message::read(&mut from) {
                if back.send(Event::Came(number, Some(message))).is_err() {
                    return;
                }
            }
            let _ = back.send(Event::Came(number, None));
        });
        self.bus = Some(Bus { stream, serial: 0 });
        // The numbers are from before, and the service may not know them any more.
        self.shown.clear();
        let rule = format!("type='signal',sender='{SERVICE}',interface='{SERVICE}'");
        let ready = self.call(&HELLO, &Writer::default());
        let ready = ready.and_then(|_| self.call(&ADD_MATCH, Writer::default().str(&rule)));
        if ready.is_err() {
            // Half of a connection would never tell of a click.
            self.bus = None;
        }
        ready.map(drop)
    }

    /// Calls it, and waits for the answer.
    fn call(&mut self, method: &Method, body: &Writer) -> Result<Message, String> {
        let bus = self.bus.as_mut().ok_or("there is no connection to D-Bus")?;
        let serial = match bus.send(method, true, body) {
            Ok(serial) => serial,
            Err(why) => {
                self.bus = None;
                return Err(why);
            }
        };
        let until = Instant::now() + PATIENCE;
        loop {
            match self.events.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(Event::Came(bus, message)) if bus == self.buses => match message {
                    Some(message) if message.answers == Some(serial) => {
                        return match message.kind {
                            Kind::Error => Err(message.name),
                            _ => Ok(message),
                        };
                    }
                    Some(message) => self.later.push_back(Event::Came(bus, Some(message))),
                    None => {
                        self.bus = None;
                        return Err("D-Bus has ended the connection".into());
                    }
                },
                Ok(event) => self.later.push_back(event),
                Err(RecvTimeoutError::Timeout) => return Err(format!("no answer to {}", method.name)),
                Err(RecvTimeoutError::Disconnected) => return Err("yagura ends".into()),
            }
        }
    }

    /// Whether the service says that the user has clicked on one of ours.
    fn signal(&mut self, message: &Message) -> Option<Click> {
        if message.kind != Kind::Signal {
            return None;
        }
        let mut body = message.body();
        let number = (message.sender.clone(), body.u32()?);
        let (&pane, _) = self.shown.iter().find(|(_, shown)| **shown == number)?;
        match message.name.as_str() {
            "ActivationToken" => self.token = Some((number, body.str()?.into())),
            "ActionInvoked" => {
                let token = self.token.take().filter(|(of, _)| *of == number);
                return Some(Click { pane: Some(pane), token: token.map(|(_, token)| token) });
            }
            "NotificationClosed" => drop(self.shown.remove(&pane)),
            _ => {}
        }
        None
    }
}

/// What `Notify` takes. `number`: the notification that this one takes the place of, or 0.
/// `can`: what the service says it can do.
fn body(toast: &Toast, number: u32, can: &[&str]) -> Writer {
    let can = |what: &str| can.contains(&what);
    // Of a service without markup, nobody knows what it would make of `&lt;`.
    let text = if can("body-markup") { escaped(&toast.text) } else { toast.text.clone() };
    // "default" stands for a click on the notification itself. After it comes the text of a
    // button, but there is none for this one. A service that cannot tell of clicks may show
    // a dialog instead.
    let actions: &[&str] = if can("actions") { &["default", TITLE] } else { &[] };
    let sound = match toast.sound {
        // From the sound naming specification of freedesktop.org.
        true => ("sound-name", Value::Str("message-new-instant")),
        false => ("suppress-sound", Value::Bool(true)),
    };
    let mut body = Writer::default();
    body.str(APP).u32(number).str(APP).str(TITLE).str(&text).strs(actions);
    // As long as the desktop thinks right.
    body.dict(&[("desktop-entry", Value::Str(APP)), sound]).i32(-1);
    body
}

/// The same text for where `<b>` and `&lt;` have a meaning.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::super::HOSTILE;
    use super::*;
    use std::io::Read;

    /// The texts in it, and what is left after them.
    fn read(toast: &Toast, number: u32, can: &[&str]) -> (Vec<String>, u32, Vec<String>) {
        let bytes = dbus::call(&NOTIFY, 1, true, &body(toast, number, can));
        let message = Message::read(&mut &bytes[..]).unwrap();
        let mut body = message.body();
        let app = body.str().unwrap().to_string();
        let number = body.u32().unwrap();
        let mut texts = vec![app];
        texts.extend((0..3).map(|_| body.str().unwrap().to_string()));
        (texts, number, body.strs().unwrap().into_iter().map(Into::into).collect())
    }

    #[test]
    fn nothing_in_the_text_is_markup() {
        for text in HOSTILE {
            let toast = Toast { pane: 1, text: text.to_string(), sound: false };
            let (texts, number, actions) = read(&toast, 7, &["body", "body-markup", "actions"]);
            assert_eq!(texts[..3], ["yagura"; 3]);
            assert_eq!((number, actions), (7, vec!["default".into(), "yagura".into()]));
            let shown = &texts[3];
            assert!(!shown.contains(['<', '>']), "{shown}");
            let plain = shown.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&");
            assert_eq!(plain, *text);
            let rest = ["&lt;", "&gt;", "&amp;"].iter().fold(shown.clone(), |it, of| it.replace(of, ""));
            assert!(!rest.contains('&'), "{shown}");

            let (texts, _, actions) = read(&toast, 0, &["body"]);
            assert_eq!((texts[3].as_str(), actions), (*text, vec![]));
        }
    }

    #[test]
    fn only_the_service_that_has_shown_it_is_told_to_take_it_back() {
        let (stream, mut bus) = UnixStream::pair().unwrap();
        let (back, events) = mpsc::channel();
        // The service has been started again between the two.
        let shown = HashMap::from([(5, (":1.2".into(), 9)), (6, (":1.7".into(), 9))]);
        let (later, token) = Default::default();
        let stream = Some(Bus { stream, serial: 0 });
        let mut desk = Desk { events, back, later, bus: stream, buses: 1, shown, token };
        for pane in [5, 6, 5, 7] {
            desk.clear(pane);
        }
        assert!(desk.shown.is_empty());
        drop(desk);
        let close = |service, serial| {
            let close = Method { service, ..CLOSE };
            dbus::call(&close, serial, false, Writer::default().u32(9))
        };
        let mut sent = Vec::new();
        bus.read_to_end(&mut sent).unwrap();
        assert_eq!(sent, [close(":1.2", 1), close(":1.7", 2)].concat());
    }

    /// Signals as the service sends them.
    fn signal(sender: &str, name: &'static str, number: u32, text: &str) -> Message {
        let method = Method { service: SERVICE, path: "/", interface: SERVICE, name, takes: "us" };
        let bytes = dbus::call(&method, 1, true, Writer::default().u32(number).str(text));
        let mut message = Message::read(&mut &bytes[..]).unwrap();
        message.kind = Kind::Signal;
        message.sender = sender.into();
        message
    }

    #[test]
    fn only_a_click_on_one_of_ours_counts() {
        let (back, events) = mpsc::channel();
        let shown = HashMap::from([(5, (":1.2".into(), 9)), (6, (":1.2".into(), 10))]);
        let (later, bus, token) = Default::default();
        let mut desk = Desk { events, back, later, bus, buses: 0, shown, token };
        let mut says = |sender, name, number, text| {
            desk.signal(&signal(sender, name, number, text)).map(|click| (click.pane, click.token))
        };
        assert_eq!(says(":1.2", "ActionInvoked", 9, "default"), Some((Some(5), None)));
        // One of another program, or of a service that has ended since.
        assert_eq!(says(":1.2", "ActionInvoked", 11, "default"), None);
        assert_eq!(says(":1.3", "ActionInvoked", 9, "default"), None);
        // The token is only for the notification that it came for.
        assert_eq!(says(":1.2", "ActivationToken", 10, "abc"), None);
        assert_eq!(says(":1.2", "ActionInvoked", 10, "default"), Some((Some(6), Some("abc".into()))));
        assert_eq!(says(":1.2", "ActivationToken", 9, "abc"), None);
        assert_eq!(says(":1.2", "ActionInvoked", 10, "default"), Some((Some(6), None)));
        assert_eq!(says(":1.2", "ActionInvoked", 9, "default"), Some((Some(5), None)));
        // It has gone.
        assert_eq!(says(":1.2", "NotificationClosed", 9, ""), None);
        assert_eq!(says(":1.2", "ActionInvoked", 9, "default"), None);
    }
}
