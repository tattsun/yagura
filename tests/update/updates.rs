//! Tests of the way from looking for a new version to installing it, with a server on
//! this computer. For its tests, this is a part of src/update/updater.rs.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use super::super::store::State;
use super::*;

#[path = "server.rs"]
mod server;

/// With the published app and the installer, on the systems that they are for.
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod macos;
#[cfg(windows)]
#[path = "windows.rs"]
mod windows;

use server::{Answer, Site};

const NOW: u64 = 1_800_000_000;
const DAY: u64 = 24 * 60 * 60;
pub const LIST_PATH: &str = "/releases/latest/download/yagura-update.txt";
pub const FILE_PATH: &str = "/releases/download/v0.4.0/yagura.bin";

/// Where the tests run. It has an "installed yagura" in it, a file.
pub struct Place {
    folder: PathBuf,
    pub site: Site,
    log: Arc<Mutex<Vec<String>>>,
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

/// Instead of a signature: something that depends on the text. The real ones have tests
/// of their own.
fn sign(text: &[u8]) -> Signature {
    crate::signature::sha256(text).unwrap().repeat(12).try_into().unwrap()
}

fn base64_of(data: &[u8]) -> String {
    const DIGITS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let part = |part: &[u8]| {
        let bits = part.iter().fold(0u32, |bits, byte| bits << 8 | u32::from(*byte));
        [18, 12, 6, 0].map(|shift| DIGITS[(bits >> shift & 63) as usize] as char)
    };
    assert!(data.len().is_multiple_of(3));
    data.chunks(3).flat_map(part).collect()
}

fn list_of(version: &str, contents: &[u8]) -> String {
    let sum = crate::signature::sha256(contents).unwrap();
    let sum: String = sum.iter().map(|byte| format!("{byte:02x}")).collect();
    let text =
        format!("yagura update 1\nversion {version}\nyagura.bin {} {sum}\n", contents.len());
    format!("{text}signature {}\n", base64_of(&sign(text.as_bytes())))
}

struct Fake {
    program: PathBuf,
    log: Arc<Mutex<Vec<String>>>,
    works: bool,
}

impl Install for Fake {
    fn check(&self, file: &Checked, _: Version, folder: &Path) -> Result<(), Failure> {
        assert!(file.path.starts_with(folder));
        if file.contents.starts_with(b"bad app") { Err(Failure::App) } else { Ok(()) }
    }

    fn install(
        &self,
        file: Checked,
        version: Version,
        _: &Store,
        restart: bool,
    ) -> Result<Outcome, Failure> {
        self.log.lock().unwrap().push(format!("install {version}, restart: {restart}"));
        if !self.works {
            return Err(Failure::Disk(std::io::ErrorKind::StorageFull));
        }
        fs::write(&self.program, &file.contents)?;
        Ok(Outcome::Done)
    }

    fn start(&self) {
        self.log.lock().unwrap().push("start".into());
    }
}

impl Place {
    pub fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let name = format!("{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
        let folder = std::env::temp_dir().join(format!("yagura-updates-{name}"));
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("installed"), "0.3.0").unwrap();
        Self { folder, site: Site::new(), log: Arc::default() }
    }

    /// With 0.4.0 to be had.
    pub fn with_release() -> Self {
        let place = Self::new();
        place.put_release("0.4.0", b"the new one");
        place
    }

    pub fn put_release(&self, version: &str, contents: &[u8]) {
        self.site.put(LIST_PATH, Answer::File(list_of(version, contents).into()));
        let path = format!("/releases/download/v{version}/yagura.bin");
        self.site.put(&path, Answer::File(contents.into()));
    }

    /// One whose file does not come to an end before `size`.
    pub fn put_endless(&self, version: &str, size: usize) {
        self.put_release(version, &vec![b'x'; size]);
        let path = format!("/releases/download/v{version}/yagura.bin");
        self.site.put(&path, Answer::Slow);
    }

    /// A yagura, the version 0.3.0 if not said otherwise.
    pub fn yagura(&self) -> Updater {
        self.yagura_of("0.3.0", true)
    }

    /// One that cannot be replaced where it is.
    pub fn yagura_that_stays(&self) -> Updater {
        Updater { installed: None, ..self.yagura() }
    }

    pub fn yagura_of(&self, version: &str, works: bool) -> Updater {
        let program = self.folder.join("installed");
        Updater {
            store: Store::open(self.folder.join("state/updates")).unwrap(),
            server: self.site.server(),
            file: "yagura.bin",
            running: Version::new(version).unwrap(),
            genuine: |text, signature| sign(text) == *signature,
            installed: Some(Box::new(Fake { program, log: self.log.clone(), works })),
        }
    }

    fn installed(&self) -> String {
        fs::read_to_string(self.folder.join("installed")).unwrap()
    }

    /// What is on the disk for updates, without the state and the locks.
    pub fn left(&self) -> Vec<String> {
        let names = fs::read_dir(self.folder.join("state/updates")).unwrap();
        let names = names.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        let known = ["state", "state.lock", "working", "running"];
        names.filter(|name| !known.contains(&name.as_str())).collect()
    }

    pub fn log(&self) -> Vec<String> {
        std::mem::take(&mut self.log.lock().unwrap())
    }
}

impl Updater {
    fn look(&self, mode: Mode, now: u64) -> Result<Found, Failure> {
        self.look_while(mode, now, || true)
    }
}

pub fn v(version: &str) -> Version {
    Version::new(version).unwrap()
}

#[test]
fn nothing_is_sent_without_a_yes() {
    let place = Place::with_release();
    let yagura = place.yagura();
    for (setting, answer) in [
        (None, None),
        (None, Some(false)),
        (Some(Mode::Off), None),
        (Some(Mode::Off), Some(true)),
    ] {
        let mode = Mode::of(setting, answer);
        assert_eq!(yagura.look(mode, NOW), Ok(Found::Nothing), "{setting:?} {answer:?}");
        assert_eq!(yagura.settle(), Ok(Settled::Nothing));
        assert_eq!(yagura.finish(yagura.store.enter().unwrap(), mode, false), Ok(false));
    }
    assert_eq!(place.site.requests().len(), 0);
    assert_eq!(yagura.store.state(), State::default());

    // The same server, with a yes. And the settings count more than the answer.
    assert_eq!(yagura.look(Mode::of(None, Some(true)), NOW), Ok(Found::Ready(v("0.4.0"))));
    assert_eq!(place.site.paths(), [LIST_PATH, FILE_PATH]);
    assert_eq!(Mode::of(Some(Mode::Auto), Some(false)), Mode::Auto);
    assert_eq!(yagura.look(Mode::of(Some(Mode::Notify), None), NOW), Ok(Found::New(v("0.4.0"))));
    assert_eq!(place.site.paths(), [LIST_PATH]);
}

/// The other half of it: see also `only_a_release_with_keys_updates_itself`.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn without_keys_there_is_nothing_that_could_send_anything() {
    assert!(Updater::new().is_none());
}

#[test]
fn a_new_version_is_installed_when_yagura_ends() {
    let place = Place::with_release();
    let yagura = place.yagura();
    let running = yagura.store.enter().unwrap();
    assert_eq!(yagura.look(Mode::Auto, NOW), Ok(Found::Ready(v("0.4.0"))));
    assert_eq!((place.installed().as_str(), place.left()), ("0.3.0", vec!["ready".into()]));
    // It is not downloaded again.
    assert_eq!(yagura.look(Mode::Auto, NOW + DAY), Ok(Found::Ready(v("0.4.0"))));
    assert_eq!(place.site.paths(), [LIST_PATH, FILE_PATH, LIST_PATH]);

    assert_eq!(yagura.finish(running, Mode::Auto, false), Ok(true));
    assert_eq!(place.installed(), "the new one");
    assert_eq!(place.log(), ["install 0.4.0, restart: false"]);
    let new = place.yagura_of("0.4.0", true);
    assert_eq!(new.settle(), Ok(Settled::Updated(v("0.4.0"))));
    assert!(place.left().is_empty());
    assert_eq!(new.settle(), Ok(Settled::Nothing));
    assert_eq!(new.look(Mode::Auto, NOW + 2 * DAY), Ok(Found::Nothing));
    assert_eq!(new.store.state().looked, NOW + 2 * DAY);
}

/// Whatever comes instead of the new version: the old one stays, and nothing is left.
#[test]
fn what_is_wrong_is_not_installed_and_goes_away() {
    let good = b"the new one".to_vec();
    let list = |version: &str| Answer::File(list_of(version, &good).into());
    let changed = |from: &str, to: &str| {
        let text = list_of("0.4.0", &good);
        assert_eq!(text.matches(from).count(), 1);
        Answer::File(text.replace(from, to).into())
    };
    let other_signature = {
        let (ours, other) = (list_of("0.4.0", &good), list_of("0.5.0", &good));
        let (text, _) = ours.split_at(ours.find("signature").unwrap());
        Answer::File((text.to_string() + &other[other.find("signature").unwrap()..]).into())
    };
    let bad_app = b"bad app".to_vec();
    let refused = |refusal| Err(Failure::Refused(refusal));
    let cases = [
        // The file.
        ("cut off", list("0.4.0"), Answer::Cut(good[..5].into(), 6), Err(Failure::Network)),
        ("too short", list("0.4.0"), Answer::File(good[..5].into()), Err(Failure::Damaged)),
        ("empty", list("0.4.0"), Answer::File(vec![]), Err(Failure::Damaged)),
        ("too long", list("0.4.0"), Answer::Unknown(b"the new one!".into()),
            Err(Failure::Damaged)),
        ("without end", list("0.4.0"), Answer::Endless, Err(Failure::Damaged)),
        ("another one", list("0.4.0"), Answer::File(b"the bad one".into()), Err(Failure::Damaged)),
        ("not an app of ours", Answer::File(list_of("0.4.0", &bad_app).into()),
            Answer::File(bad_app), Err(Failure::App)),
        ("not there", list("0.4.0"), Answer::Redirect("/nowhere".into()), Err(Failure::Network)),
        // The list.
        ("other version", changed("version 0.4.0", "version 0.4.1"), Answer::File(good.clone()),
            refused(Refusal::Signature)),
        ("other size", changed(" 11 ", " 12 "), Answer::File(good.clone()),
            refused(Refusal::Signature)),
        ("other signature", other_signature, Answer::File(good.clone()),
            refused(Refusal::Signature)),
        ("a pre-release", list("0.4.0-rc1"), Answer::File(good.clone()),
            refused(Refusal::Contents)),
        ("a page", Answer::File(b"<title>Sign in</title>".into()), Answer::File(good.clone()),
            refused(Refusal::NoList)),
        ("a big list", Answer::Unknown(vec![b'x'; 5000]), Answer::File(good.clone()),
            refused(Refusal::NoList)),
        ("half a list", Answer::Cut(b"yagura update 1\n".into(), 900), Answer::File(good.clone()),
            Err(Failure::Network)),
        ("an old version", list("0.2.0"), Answer::File(good.clone()), Ok(Found::Nothing)),
        ("the same version", list("0.3.0"), Answer::File(good.clone()), Ok(Found::Nothing)),
    ];
    for (n, (what, list, file, expected)) in cases.into_iter().enumerate() {
        let place = Place::new();
        place.site.put(LIST_PATH, list);
        place.site.put(FILE_PATH, file);
        let yagura = place.yagura();
        assert_eq!(yagura.look(Mode::Auto, NOW), expected, "{what}");
        assert!(place.left().is_empty(), "{what}: {:?}", place.left());
        assert_eq!(yagura.finish(yagura.store.enter().unwrap(), Mode::Auto, true), Ok(false));
        assert_eq!(place.installed(), "0.3.0", "{what}");
        // Somebody who has asked for a restart gets a yagura in any case.
        assert_eq!(place.log(), ["start"], "{what}");
        // It does not ask for the file before the list is right.
        let asked_for_it = place.site.paths().contains(&FILE_PATH.to_string());
        assert_eq!(asked_for_it, n < 8, "{what}");
        let state = yagura.store.state();
        assert_eq!((state.looked, state.trying, state.failed), (NOW, None, None));
    }
}

/// The real way with keys, from the list that openssl has signed.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn only_a_list_that_one_of_the_keys_has_signed_counts() {
    use super::super::{FILE, KEYS, keys_in, signed_by};
    const KEY: &str = include_str!("test-key-1.pub.pem");

    let contents: &[u8] = if cfg!(windows) { b"for Windows" } else { b"for macOS" };
    let refused = Err(Failure::Refused(Refusal::Signature));
    for (list, genuine, expected) in [
        (
            include_str!("signed-by-1.txt"),
            (|text, signature| signed_by(&[KEY], text, signature)) as fn(&[u8], &Signature) -> bool,
            Ok(Found::Ready(v("0.4.0"))),
        ),
        (
            include_str!("signed-by-stranger.txt"),
            |text, signature| signed_by(&[KEY], text, signature),
            refused,
        ),
        // The keys of this yagura, none at the moment. A test key is never one of them.
        (
            include_str!("signed-by-1.txt"),
            |text, signature| signed_by(&keys_in(KEYS), text, signature),
            refused,
        ),
    ] {
        let place = Place::new();
        place.site.put(LIST_PATH, Answer::File(list.into()));
        let path = format!("/releases/download/v0.4.0/{FILE}");
        place.site.put(&path, Answer::File(contents.into()));
        let yagura = Updater { file: FILE, genuine, ..place.yagura() };
        assert_eq!(yagura.look(Mode::Auto, NOW), expected);
        let done = yagura.finish(yagura.store.enter().unwrap(), Mode::Auto, false);
        assert_eq!(done, Ok(expected.is_ok()));
        let installed = if expected.is_ok() { contents } else { b"0.3.0" };
        assert_eq!(place.installed().as_bytes(), installed);
    }
}

#[test]
fn what_waits_is_checked_again_before_it_is_installed() {
    let place = Place::with_release();
    let yagura = place.yagura();
    let ready = yagura.store.ready();
    let breaks: [(&str, fn(&Path)); 6] = [
        ("the file", |ready| fs::write(ready.join("yagura.bin"), "the bad one").unwrap()),
        ("more in the file", |ready| {
            fs::write(ready.join("yagura.bin"), "the new one, and more").unwrap();
        }),
        ("no file", |ready| fs::remove_file(ready.join("yagura.bin")).unwrap()),
        ("no list", |ready| fs::remove_file(ready.join(LIST)).unwrap()),
        ("the list and the file", |ready| {
            let list = fs::read_to_string(ready.join(LIST)).unwrap();
            let sum = |data: &[u8]| {
                let sum = crate::signature::sha256(data).unwrap();
                sum.iter().map(|byte| format!("{byte:02x}")).collect::<String>()
            };
            let changed = list.replace(&sum(b"the new one"), &sum(b"the bad one"));
            assert_ne!(changed, list);
            fs::write(ready.join(LIST), changed).unwrap();
            fs::write(ready.join("yagura.bin"), "the bad one").unwrap();
        }),
        ("an old list with its file", |ready| {
            fs::write(ready.join(LIST), list_of("0.2.0", b"the old one")).unwrap();
            fs::write(ready.join("yagura.bin"), "the old one").unwrap();
        }),
    ];
    for (n, (what, change)) in (0..).zip(breaks) {
        assert_eq!(yagura.look(Mode::Auto, NOW + n * DAY), Ok(Found::Ready(v("0.4.0"))));
        change(&ready);
        assert_eq!(yagura.finish(yagura.store.enter().unwrap(), Mode::Auto, false), Ok(false));
        assert_eq!(place.installed(), "0.3.0", "{what}");
        assert!(place.log().is_empty());
    }
}

/// The user can say no as long as it waits, and so can the maintainer.
#[test]
fn a_version_that_waits_can_be_taken_back() {
    let place = Place::with_release();
    let yagura = place.yagura();
    assert_eq!(yagura.look(Mode::Auto, NOW), Ok(Found::Ready(v("0.4.0"))));
    for mode in [Mode::Off, Mode::Notify] {
        assert_eq!(yagura.finish(yagura.store.enter().unwrap(), mode, false), Ok(false));
    }
    // An older one is the latest one again.
    place.put_release("0.3.0", b"the good one");
    assert_eq!(yagura.look(Mode::Auto, NOW), Ok(Found::Nothing));
    assert!(place.left().is_empty());
    assert_eq!(yagura.finish(yagura.store.enter().unwrap(), Mode::Auto, false), Ok(false));
    assert_eq!(place.installed(), "0.3.0");

    // And a newer one takes its place.
    place.put_release("0.4.0", b"the new one");
    assert_eq!(yagura.look(Mode::Auto, NOW), Ok(Found::Ready(v("0.4.0"))));
    place.put_release("0.4.1", b"the best one");
    assert_eq!(yagura.look(Mode::Auto, NOW), Ok(Found::Ready(v("0.4.1"))));
    assert_eq!(yagura.finish(yagura.store.enter().unwrap(), Mode::Auto, true), Ok(true));
    assert_eq!(place.installed(), "the best one");
    assert_eq!(place.log(), ["install 0.4.1, restart: true", "start"]);
}

#[test]
fn only_one_yagura_downloads_and_only_the_last_one_installs() {
    let place = Place::with_release();
    let yaguras = [(); 8].map(|()| place.yagura());
    let running = yaguras.each_ref().map(|yagura| yagura.store.enter().unwrap());
    let found: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> =
            yaguras.iter().map(|yagura| scope.spawn(|| yagura.look(Mode::Auto, NOW))).collect();
        threads.into_iter().map(|thread| thread.join().unwrap()).collect()
    });
    // Who came later has found it ready, or that somebody else is at it.
    assert!(found.contains(&Ok(Found::Ready(v("0.4.0")))));
    assert!(found.iter().all(|found| matches!(found, Ok(Found::Ready(_) | Found::Nothing))));
    let paths = place.site.paths();
    assert_eq!(paths.iter().filter(|path| *path == FILE_PATH).count(), 1, "{paths:?}");

    // All of them end at once.
    let ended: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = std::iter::zip(&yaguras, running)
            .map(|(yagura, running)| scope.spawn(|| yagura.finish(running, Mode::Auto, false)))
            .collect();
        threads.into_iter().map(|thread| thread.join().unwrap()).collect()
    });
    assert!(ended.iter().filter(|ended| **ended == Ok(true)).count() <= 1, "{ended:?}");
    assert!(place.log().len() <= 1);
    // It may be that nobody was the last one. Then it is the next time.
    let last = place.yagura();
    let _ = last.finish(last.store.enter().unwrap(), Mode::Auto, false);
    assert_eq!(place.installed(), "the new one");
}

#[test]
fn it_is_not_installed_while_another_yagura_runs() {
    let place = Place::with_release();
    let (first, second) = (place.yagura(), place.yagura());
    let (one, two) = (first.store.enter().unwrap(), second.store.enter().unwrap());
    assert_eq!(first.look(Mode::Auto, NOW), Ok(Found::Ready(v("0.4.0"))));
    assert!(!one.is_alone() && !two.is_alone());
    assert_eq!(first.finish(one, Mode::Auto, false), Ok(false));
    assert_eq!(place.installed(), "0.3.0");
    assert!(two.is_alone());
    // While one is being installed or downloaded, nobody else touches it.
    let lock = first.store.work().unwrap().unwrap();
    assert_eq!(second.look(Mode::Auto, NOW), Ok(Found::Nothing));
    assert_eq!(second.settle(), Ok(Settled::Nothing));
    drop(lock);
    assert_eq!(second.finish(two, Mode::Auto, false), Ok(true));
    assert_eq!(place.installed(), "the new one");
    // Two may end at the same moment, and each be the last one. It is done once.
    let third = first.store.enter().unwrap();
    assert_eq!(first.finish(third, Mode::Auto, false), Ok(false));
    assert_eq!(place.log(), ["install 0.4.0, restart: false"]);
}

#[test]
fn after_two_failures_it_only_says_that_there_is_a_new_version() {
    let place = Place::with_release();
    let yagura = place.yagura_of("0.3.0", false);
    for times in 1..=2 {
        assert_eq!(yagura.look(Mode::Auto, NOW), Ok(Found::Ready(v("0.4.0"))));
        let result = yagura.finish(yagura.store.enter().unwrap(), Mode::Auto, true);
        assert_eq!(result, Err(Failure::Disk(std::io::ErrorKind::StorageFull)));
        assert_eq!(place.installed(), "0.3.0");
        assert_eq!(place.log(), ["install 0.4.0, restart: true", "start"]);
        // The one that starts then tells it, once.
        assert_eq!(yagura.settle(), Ok(Settled::Failed(v("0.4.0"))));
        assert_eq!(yagura.settle(), Ok(Settled::Nothing));
        assert_eq!(yagura.store.state().failed, Some((v("0.4.0"), times)));
    }
    assert_eq!(yagura.finish(yagura.store.enter().unwrap(), Mode::Auto, false), Ok(false));
    assert_eq!(yagura.look(Mode::Auto, NOW), Ok(Found::New(v("0.4.0"))));
    // The next version gets another chance.
    place.put_release("0.4.1", b"the better one");
    assert_eq!(yagura.look(Mode::Auto, NOW), Ok(Found::Ready(v("0.4.1"))));
}

/// On Windows the installer goes on when yagura has ended, so the next one has to find
/// out how it went. The same if there was no power any more.
#[test]
fn the_next_yagura_knows_how_it_went() {
    let place = Place::with_release();
    let old = place.yagura();
    assert_eq!(old.look(Mode::Auto, NOW), Ok(Found::Ready(v("0.4.0"))));
    old.store.change(|state| state.trying = Some(v("0.4.0"))).unwrap();
    fs::create_dir(place.folder.join("state/updates/new-1-0")).unwrap();
    fs::create_dir(place.folder.join("state/updates/old")).unwrap();

    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let file = old.store.ready().join("yagura.bin");
        let installer = File::options().read(true).share_mode(1).open(file).unwrap();
        assert_eq!(old.settle(), Ok(Settled::NotYet));
        drop(installer);
    }
    assert_eq!(old.settle(), Ok(Settled::Failed(v("0.4.0"))));
    assert_eq!(old.settle(), Ok(Settled::Nothing));
    assert_eq!(place.left(), ["ready"]);

    old.store.change(|state| state.trying = Some(v("0.4.0"))).unwrap();
    let new = place.yagura_of("0.4.0", true);
    assert_eq!(new.settle(), Ok(Settled::Updated(v("0.4.0"))));
    assert_eq!(new.settle(), Ok(Settled::Nothing));
    assert!(place.left().is_empty());
    assert_eq!(new.store.state().failed, None);
}

#[test]
fn a_yagura_that_cannot_be_replaced_only_says_that_there_is_a_new_version() {
    let place = Place::with_release();
    let mut yagura = place.yagura();
    yagura.installed = None;
    assert_eq!(yagura.look(Mode::Auto, NOW), Ok(Found::New(v("0.4.0"))));
    assert_eq!(place.site.paths(), [LIST_PATH]);
    assert_eq!(yagura.finish(yagura.store.enter().unwrap(), Mode::Auto, false), Ok(false));
}

#[test]
fn the_uninstaller_knows_the_folder() {
    let installer = include_str!("../../windows/yagura.iss");
    let folder = format!(r#"Name: "{{localappdata}}\yagura\{}""#, store::FOLDER);
    assert_eq!(installer.matches(&folder).count(), 1);
}

#[test]
fn what_is_remembered_comes_back() {
    let place = Place::new();
    let store = Store::open(place.folder.join("state/updates")).unwrap();
    assert_eq!(store.state(), State::default());
    let all = State {
        answer: Some(false),
        asked: (2, 20_833),
        looked: NOW,
        reached: NOW - DAY,
        newest: Some(v("0.4.1")),
        hidden: Some(v("0.3.9")),
        trying: Some(v("0.4.0")),
        failed: Some((v("1.20.300"), 2)),
    };
    store.change(|state| *state = all.clone()).unwrap();
    assert_eq!(store.state(), all);
    // Something from a later version, or broken.
    let path = place.folder.join("state/updates/state");
    fs::write(&path, "answer maybe\nasked x\nlooked -1\ntrying 1\nnew thing\n\nreached 5").unwrap();
    assert_eq!(store.state(), State { reached: 5, ..State::default() });

    // Many at once, and no change is lost.
    fs::write(&path, "").unwrap();
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| store.change(|state| state.asked.0 += 1).unwrap());
        }
    });
    assert_eq!(store.state().asked.0, 8);
}

#[test]
fn it_looks_once_a_day_and_at_the_start() {
    let state = State { looked: NOW, ..State::default() };
    assert!(State::default().is_due(NOW, false));
    assert!(!state.is_due(NOW + 60, true) && state.is_due(NOW + 3600, true));
    assert!(!state.is_due(NOW + DAY - 1, false) && state.is_due(NOW + DAY, false));
    assert!(state.is_due(NOW - 1, false), "the clock was wrong");
}

#[test]
fn only_the_user_can_write_to_the_folder() {
    let place = Place::new();
    let folder = place.folder.join("state/updates");
    let store = Store::open(folder.clone()).unwrap();
    let new = store.unfinished().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&folder), mode(new.path())), (0o700, 0o700));
        // Somebody has opened it up, or put a link there.
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o777)).unwrap();
        Store::open(folder.clone()).unwrap();
        assert_eq!(mode(&folder), 0o700);
        symlink(&folder, place.folder.join("link")).unwrap();
        assert!(Store::open(place.folder.join("link")).is_err());
        assert!(Store::open("/".into()).is_err());
    }
    #[cfg(windows)]
    for folder in [&*folder, new.path()] {
        fs::write(folder.join("file"), "").unwrap();
        for path in [folder.to_path_buf(), folder.join("file")] {
            let icacls = crate::winpath::system_dir().unwrap() + r"\icacls.exe";
            let output = std::process::Command::new(icacls).arg(&path).output().unwrap().stdout;
            let output = String::from_utf8_lossy(&output).replace(&*path.to_string_lossy(), "");
            println!("{output}");
            let rights: Vec<_> = output.lines().filter(|line| line.contains(":(")).collect();
            assert_eq!(rights.len(), 3, "{output}");
            let user = format!("\\{}:", std::env::var("USERNAME").unwrap());
            for who in ["NT AUTHORITY\\SYSTEM:", "BUILTIN\\Administrators:", &user] {
                assert!(rights.iter().any(|right| right.contains(who)), "{who} {output}");
            }
        }
    }
    let path = new.path().to_path_buf();
    drop(new);
    assert!(!path.exists());
}

/// How yagura calls `curl`, and what its server gets to see.
mod downloads {
    use super::super::super::fetch::hand_on;
    use super::*;

    fn fetch(site: &Site, path: &str, limit: u64) -> Result<Vec<u8>, Failure> {
        let mut all = Vec::new();
        let result = site.server().fetch(&site.url(path), limit, 20, |part| {
            all.extend(part);
            Ok(())
        });
        result.map(|()| all)
    }

    #[test]
    fn only_what_was_asked_for_is_taken() {
        let site = Site::new();
        site.put("/file", Answer::File(b"hello".into()));
        site.put("/unknown", Answer::Unknown(b"hello".into()));
        site.put("/endless", Answer::Endless);
        site.put("/cut", Answer::Cut(b"hello".into(), 1));
        assert_eq!(fetch(&site, "/file", 5).unwrap(), b"hello");
        assert_eq!(fetch(&site, "/unknown", 5).unwrap(), b"hello");
        assert_eq!(fetch(&site, "/unknown", 4), Err(Failure::Damaged));
        assert_eq!(fetch(&site, "/endless", 100_000), Err(Failure::Damaged));
        assert_eq!(fetch(&site, "/cut", 100), Err(Failure::Network));
        assert_eq!(fetch(&site, "/missing", 100), Err(Failure::Network));
        assert!(fetch(&site, "/file", 4).is_err());
        let full = site.server().fetch(&site.url("/file"), 5, 20, |_| {
            Err(std::io::ErrorKind::StorageFull.into())
        });
        assert_eq!(full, Err(Failure::Disk(std::io::ErrorKind::StorageFull)));
        let nobody = Server { releases: String::new(), protocol: "http" };
        assert_eq!(nobody.fetch("http://127.0.0.1:9/", 5, 20, |_| Ok(())), Err(Failure::Network));
    }

    /// With a `curl` that does not mind how much it is.
    #[test]
    fn yagura_counts_too() {
        let read = |limit| {
            let mut len = 0;
            let result = hand_on(&[b'x'; 200_000][..], limit, |part| {
                len += part.len() as u64;
                Ok(())
            });
            (result, len <= limit)
        };
        assert_eq!(read(200_000), (Ok(()), true));
        assert_eq!(read(199_999), (Err(Failure::Damaged), true));
        assert_eq!(read(0), (Err(Failure::Damaged), true));
    }

    /// GitHub leads to another address, twice.
    #[test]
    fn redirects_are_followed_but_not_anywhere() {
        let (site, other) = (Site::new(), Site::new());
        for n in 1..=4 {
            site.put(&format!("/{n}"), Answer::Redirect(format!("/{}", n - 1)));
        }
        site.put("/0", Answer::Redirect(other.url("/there")));
        other.put("/there", Answer::File(b"hello".into()));
        assert_eq!(fetch(&site, "/2", 5).unwrap(), b"hello");
        assert_eq!(fetch(&site, "/3", 5), Err(Failure::Network));

        let secret = std::env::temp_dir().join(format!("yagura-secret-{}", std::process::id()));
        fs::write(&secret, "secret").unwrap();
        for to in [format!("file://{}", secret.display()), "ftp://127.0.0.1/".into()] {
            site.put("/away", Answer::Redirect(to));
            assert_eq!(fetch(&site, "/away", 100), Err(Failure::Network));
        }
        fs::remove_file(secret).unwrap();
        // From GitHub it takes nothing that is not encrypted.
        site.requests();
        let github = Server::github();
        assert_eq!(github.fetch(&site.url("/file"), 5, 20, |_| Ok(())), Err(Failure::Network));
        assert_eq!(site.requests().len(), 0);
        assert!(github.list().starts_with("https://github.com/tattsun/yagura/releases/latest/"));
        assert!(github.file(v("0.4.0"), "a").ends_with("/yagura/releases/download/v0.4.0/a"));
    }

    #[test]
    fn nothing_tells_one_yagura_from_another() {
        let place = Place::with_release();
        assert_eq!(place.yagura().look(Mode::Auto, NOW), Ok(Found::Ready(v("0.4.0"))));
        for request in place.site.requests() {
            let lines: Vec<_> = request.trim_end().lines().skip(1).collect();
            assert!(lines[0].starts_with("Host: 127.0.0.1:"), "{request}");
            assert_eq!(lines[1..], ["User-Agent: yagura", "Accept: */*"]);
        }
    }

    /// All that `curl` is told. The paths are those of the system, never of PATH.
    #[test]
    fn curl_gets_only_what_is_meant_for_it() {
        let set = ["https_proxy", "NO_PROXY", "HOME", "CURL_HOME", "SSL_CERT_FILE", "PATH"];
        let variable = |name: &str| set.contains(&name).then(|| "something".into());
        let github = Server::github();
        let curl = github.curl(&github.list(), 4096, 60, variable).unwrap();
        assert!(Path::new(curl.get_program()).is_absolute());
        let arguments: Vec<_> = curl.get_args().map(|text| text.to_str().unwrap()).collect();
        assert_eq!(
            arguments.join(" "),
            "--disable --silent --fail --globoff --tlsv1.2 --user-agent yagura \
             --proto =https --proto-redir =https --location --max-redirs 3 --connect-timeout 20 \
             --max-time 60 --max-filesize 4096 \
             --url https://github.com/tattsun/yagura/releases/latest/download/yagura-update.txt"
        );
        let mut names: Vec<_> = curl.get_envs().map(|(name, _)| name.to_str().unwrap()).collect();
        names.retain(|name| *name != "SystemRoot");
        names.sort();
        assert_eq!(names, ["NO_PROXY", "https_proxy"]);
    }

    /// A file of a release that is out, by the way that all of them come.
    #[test]
    #[ignore = "needs the network"]
    fn a_published_file_comes_from_github() {
        let sums = b"708dbba043cab986b0d5b77b00f57b9f1989bfb619219942807702a565edcf4a";
        let github = Server::github();
        let mut all = Vec::new();
        let result = github.fetch(&github.file(v("0.2.0"), "SHA256SUMS.txt"), 174, 60, |part| {
            all.extend(part);
            Ok(())
        });
        assert_eq!((result, all.len()), (Ok(()), 174));
        let sum = crate::signature::sha256(&all).unwrap();
        assert_eq!(sum.iter().map(|b| format!("{b:02x}")).collect::<String>().as_bytes(), sums);
        // One byte less is not enough, and there is no such version.
        let refused = |url: String, limit| github.fetch(&url, limit, 60, |_| Ok(())).is_err();
        assert!(refused(github.file(v("0.2.0"), "SHA256SUMS.txt"), 173));
        assert!(refused(github.file(v("0.0.1"), "SHA256SUMS.txt"), 174));
    }

    /// Runs this program again with an environment and a configuration of `curl` that
    /// would change everything.
    #[test]
    fn the_settings_of_the_user_for_curl_do_not_count() {
        let (site, evil) = (Site::new(), Site::new());
        site.put("/file", Answer::File(b"hello".into()));
        let home = std::env::temp_dir().join(format!("yagura-home-{}", std::process::id()));
        fs::create_dir_all(home.join(".config")).unwrap();
        let settings = format!(
            "user-agent = \"somebody\"\nproxy = \"{}\"\noutput = \"{}\"\nheader = \"X: y\"\n",
            evil.url(""),
            home.join("out").display().to_string().replace('\\', "/"),
        );
        for name in [".curlrc", "_curlrc", ".config/curlrc"] {
            fs::write(home.join(name), &settings).unwrap();
        }
        let run = |proxy: Option<String>| {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact", "--ignored", "--nocapture"]);
            child.arg("update::updater::tests::downloads::child");
            for name in ["HOME", "CURL_HOME", "XDG_CONFIG_HOME", "USERPROFILE", "APPDATA"] {
                child.env(name, &home);
            }
            child.env("CURL_CA_BUNDLE", home.join("none")).env("SSL_CERT_FILE", home.join("none"));
            child.env("SSLKEYLOGFILE", home.join("keys")).env("http_proxy", evil.url(""));
            child.env("YAGURA_TEST_URL", site.url("/file"));
            for name in ["ALL_PROXY", "all_proxy", "no_proxy", "NO_PROXY"] {
                child.env_remove(name);
            }
            child.envs(proxy.map(|proxy| ("ALL_PROXY", proxy)));
            let output = child.output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8(output.stdout).unwrap()
        };
        assert!(run(None).contains("got: hello"));
        assert_eq!(evil.requests().len(), 0);
        let request = site.requests().concat();
        assert!(request.contains("User-Agent: yagura\r\n") && !request.contains("X: y"));
        assert!(!home.join("out").exists() && !home.join("keys").exists());

        // A proxy is what some need to get out at all.
        let proxy = Site::new();
        proxy.put(&site.url("/file"), Answer::File(b"through the proxy".into()));
        assert!(run(Some(proxy.url(""))).contains("got: through the proxy"));
        assert!(site.requests().is_empty() && proxy.requests().len() == 1);
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    #[ignore = "started by the test above"]
    fn child() {
        let Ok(url) = std::env::var("YAGURA_TEST_URL") else { return };
        let server = Server { releases: String::new(), protocol: "http" };
        let mut all = Vec::new();
        let result = server.fetch(&url, 100, 20, |part| {
            all.extend(part);
            Ok(())
        });
        println!("got: {} {result:?}", String::from_utf8_lossy(&all));
    }
}
