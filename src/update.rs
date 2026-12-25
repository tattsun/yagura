//! Updates: how yagura gets its own new versions. This file is about what a release
//! says about its files, and whether to believe it. The others are
//!
//! - `worker`: a thread for all of this, and what the window tells the user,
//! - `updater`: the way from looking for a new version to installing it,
//! - `fetch`: downloads,
//! - `store`: what is kept on the disk, and several yaguras at the same time,
//! - `install`: replaces the yagura that is installed; `app` and `token` help it on
//!   macOS and Windows; `page` opens the page of a release.
//!
//! In a yagura that was not built for a release, none of it does anything (see
//! [`possible`]).
//!
//! The list of a release decides whether a file that was downloaded may replace the
//! program. Whoever gets past it runs code on the computer of everyone who uses yagura.
//!
//! A release comes with a small list, signed with a key that only the maintainer
//! has:
//!
//! ```text
//! yagura update 1
//! version 0.4.0
//! yagura-macos.zip 8604635 a8b5f4...
//! yagura-windows-setup.exe 5590234 42d869...
//! signature dVGzrW...
//! ```
//!
//! The rows are the name of a file, its size and its SHA-256. What is signed is
//! everything before the first `signature`, so an attacker cannot
//!
//! - offer an old version, which may have a known hole: the version is signed, and
//!   it has to be newer than the one that runs;
//! - offer the file for another system: the name is signed too;
//! - put a list together with other files or another signature;
//! - use a signature of something else: the first line says what it is.
//!
//! What an attacker can still do is to hide that there is a new version. And nothing
//! here helps against someone who can use the key.
//!
//! **This cannot be changed any more.** The versions that people have installed read
//! the lists of all later releases, by the rules that they came with. What is left for
//! later is that lines which are not known are skipped, and that there may be several
//! signatures, of which one has to be right. That is for changing keys: see [`KEYS`].

#[cfg(target_os = "macos")]
mod app;
mod fetch;
mod install;
mod page;
mod store;
#[cfg(windows)]
mod token;
mod updater;
mod worker;

use crate::signature::{PublicKey, Signature, base64};

pub use page::open as open_page;
pub use store::{Lock, open_private};
#[cfg(windows)]
pub use token::is_elevated;
pub use updater::{Failure, Mode};
pub use worker::{ByHand, News, Setting, Updates};
#[cfg(test)]
pub use worker::tests::idle;

/// The keys whose signatures count, as PEM: the one that signs the releases, and
/// a spare one that is kept somewhere else. If the first one is lost or gets into
/// the wrong hands, the spare one signs the next release, and that release brings
/// a new spare one. So
///
/// - never replace both of them in one release: installed versions could not read
///   its list, and everybody would have to install it by hand;
/// - if anybody else may have seen a private key, its public half has to go from here
///   in the next release. Until then, installed versions still believe it.
///
/// release.yml reads the same file: a release without a list that one of them has signed
/// is not published. Without any key, there would be no updates at all, and no lists.
const KEYS: &str = include_str!("update-keys.pem");

/// Set by release.yml when it builds a version for a tag. What somebody has built on
/// their own is not replaced by something else.
const RELEASED: bool = matches!(option_env!("YAGURA_RELEASE"), Some(mark) if !mark.is_empty());

/// Whether this yagura could update itself. If not, it must not ask whether it
/// should, nor look for a new version.
fn possible() -> bool {
    could_be(RELEASED, KEYS)
}

fn could_be(released: bool, keys: &str) -> bool {
    released && cfg!(any(windows, target_os = "macos")) && !keys_in(keys).is_empty()
}

/// Each of the keys in a file, still as PEM. Between them there may be comments.
fn keys_in(file: &str) -> Vec<&str> {
    let parts = file.split_inclusive("-----END PUBLIC KEY-----");
    parts.filter_map(|part| Some(&part[part.find("-----BEGIN PUBLIC KEY-----")?..])).collect()
}

fn log(text: std::fmt::Arguments) {
    crate::diag::log(format_args!("updates: {text}"));
}

/// The file for this system.
const FILE: &str = if cfg!(windows) { "yagura-windows-setup.exe" } else { "yagura-macos.zip" };

/// A list is a lot smaller than that. For whoever downloads it, too.
const MAX_LIST: usize = 4096;

/// No release comes near it.
const MAX_FILE: u64 = 100 << 20;

const FIRST_LINE: &str = "yagura update 1";

const MAX_SIGNATURES: usize = 4;

/// A pre-release comes before the release with the same numbers.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Version {
    numbers: [u32; 3],
    release: bool,
}

impl Version {
    /// `0.4.0`, or `0.4.0-rc1`.
    pub fn new(text: &str) -> Option<Self> {
        let (numbers, release) = match text.split_once('-') {
            Some((numbers, _)) => (numbers, false),
            None => (text, true),
        };
        let mut parts = numbers.split('.');
        let mut number = || {
            let part = parts.next()?;
            let plain = matches!(part.len(), 1..=6)
                && part.bytes().all(|c| c.is_ascii_digit())
                && (part == "0" || !part.starts_with('0'));
            plain.then(|| part.parse().ok())?
        };
        let numbers = [number()?, number()?, number()?];
        parts.next().is_none().then_some(Self { numbers, release })
    }
}

/// For a release. What comes after the `-` of a pre-release is not known any more.
impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let [major, minor, patch] = self.numbers;
        write!(f, "{major}.{minor}.{patch}")
    }
}

/// A newer version, and the file with it for this system.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Release {
    pub version: Version,
    /// Of the file, in bytes.
    pub size: u64,
    sha256: [u8; 32],
}

impl Release {
    /// Whether this is the file from the list.
    pub fn is(&self, file: &[u8]) -> bool {
        file.len() as u64 == self.size && crate::signature::sha256(file) == Some(self.sha256)
    }
}

/// Why a list is not to be believed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refusal {
    /// It does not look like one. That may be the page of a proxy or of a hotel.
    NoList,
    /// None of the keys has signed it.
    Signature,
    /// It is signed, but this version cannot do anything with it.
    Contents,
}

fn signed_by(keys: &[&str], text: &[u8], signature: &Signature) -> bool {
    let mut keys = keys.iter().filter_map(|key| PublicKey::from_pem(key));
    keys.any(|key| key.has_signed(text, signature))
}

/// Reads the list of the latest release. None if the version that runs is as new.
/// `genuine` is whether a signature belongs to a text. Nothing in the text counts
/// before that is clear.
fn read_as(
    list: &[u8],
    file: &str,
    running: Version,
    genuine: impl Fn(&[u8], &Signature) -> bool,
) -> Result<Option<Release>, Refusal> {
    let (text, signatures) = split(list).ok_or(Refusal::NoList)?;
    if !signatures.iter().any(|signature| genuine(text.as_bytes(), signature)) {
        return Err(Refusal::Signature);
    }
    let release = parse(text, file).ok_or(Refusal::Contents)?;
    Ok(Some(release).filter(|release| release.version > running))
}

/// The part that is signed, and the signatures.
fn split(list: &[u8]) -> Option<(&str, Vec<Signature>)> {
    let list = std::str::from_utf8(list).ok().filter(|list| list.len() <= MAX_LIST)?;
    let end = list.find("\nsignature ")? + 1;
    let (text, rest) = list.split_at(end);
    let signature = |line: &str| -> Option<Signature> {
        base64(line.strip_prefix("signature ")?)?.try_into().ok()
    };
    let signatures: Vec<Signature> =
        rest.strip_suffix('\n')?.split('\n').map(signature).collect::<Option<_>>()?;
    (signatures.len() <= MAX_SIGNATURES).then_some((text, signatures))
}

/// Reads the signed part.
fn parse(text: &str, file: &str) -> Option<Release> {
    let mut lines = text.strip_suffix('\n')?.split('\n');
    (lines.next()? == FIRST_LINE).then_some(())?;
    let version = lines.next()?.strip_prefix("version ")?;
    let version = Version::new(version).filter(|version| version.release)?;
    let mut rows = lines.filter_map(|line| line.strip_prefix(file)?.strip_prefix(' '));
    let (size, sha256) = rows.next()?.split_once(' ')?;
    if rows.next().is_some() || !size.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let size = size.parse().ok().filter(|size| (1..=MAX_FILE).contains(size))?;
    Some(Release { version, size, sha256: hash(sha256)? })
}

fn hash(text: &str) -> Option<[u8; 32]> {
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    if text.len() != 64 {
        return None;
    }
    let bytes = text.as_bytes().chunks(2).map(|pair| Some(digit(pair[0])? << 4 | digit(pair[1])?));
    bytes.collect::<Option<Vec<u8>>>()?.try_into().ok()
}

/// The other side: what release.yml does.
#[cfg(all(test, unix))]
#[path = "../tests/update/release.rs"]
mod release;

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: &str = "yagura-macos.zip";
    const WINDOWS: &str = "yagura-windows-setup.exe";

    /// See tests/update/make.sh.
    const BY_1: &str = include_str!("../tests/update/signed-by-1.txt");
    const TEST_KEYS: [&str; 2] = [
        include_str!("../tests/update/test-key-1.pub.pem"),
        include_str!("../tests/update/test-key-2.pub.pem"),
    ];

    fn version(text: &str) -> Version {
        Version::new(text).unwrap()
    }

    /// Reads what is not signed at all, but passes for it.
    fn read_text(text: &str, file: &str, running: &str) -> Result<Option<Release>, Refusal> {
        let list = format!("{text}signature {}\n", "A".repeat(512));
        read_as(list.as_bytes(), file, version(running), |signed, _| {
            assert_eq!(signed, text.as_bytes());
            true
        })
    }

    #[test]
    fn the_file_for_this_system_is_found() {
        let read = |file| {
            read_as(BY_1.as_bytes(), file, version("0.3.0"), |_, _| true).unwrap().unwrap()
        };
        let (mac, windows) = (read(MAC), read(WINDOWS));
        assert_eq!((mac.version, mac.size), (version("0.4.0"), "for macOS".len() as u64));
        assert_eq!((windows.version, windows.size), (version("0.4.0"), "for Windows".len() as u64));
        assert_ne!(mac.sha256, windows.sha256);
        assert!([MAC, WINDOWS].contains(&FILE));
        assert_eq!(mac.version.to_string(), "0.4.0");
    }

    #[test]
    fn only_a_newer_version_is_an_update() {
        let newer = |running: &str| {
            read_as(BY_1.as_bytes(), MAC, version(running), |_, _| true).unwrap().is_some()
        };
        for running in ["0.3.0", "0.3.99", "0.4.0-rc1"] {
            assert!(newer(running), "{running}");
        }
        for running in ["0.4.0", "0.4.1-rc1", "0.4.1", "0.10.0", "1.0.0"] {
            assert!(!newer(running), "{running}");
        }
    }

    #[test]
    fn versions_are_plain() {
        assert!(Version::new(env!("CARGO_PKG_VERSION")).is_some());
        assert!(version("0.10.0") > version("0.9.9"));
        for wrong in [
            "", "1", "1.2", "1.2.3.4", "01.2.3", "1.2.", "1..3", "+1.2.3", " 1.2.3", "v1.2.3",
            "1.2.1234567", "1.2.3+4",
        ] {
            assert_eq!(Version::new(wrong), None, "{wrong:?}");
        }
    }

    #[test]
    fn a_signed_list_can_still_be_wrong() {
        let row = |file: &str| format!("{file} 9 {}\n", "0a".repeat(32));
        let good = format!("{FIRST_LINE}\nversion 0.4.0\n{}{}", row(MAC), row(WINDOWS));
        let read = |text: &str| read_text(text, MAC, "0.3.0");
        assert!(matches!(read(&good), Ok(Some(_))));
        // Something that a later version may add.
        let more = "version 0.4.0\nsomething new\nyagura-linux.zip ?\n";
        let more = good.replace("version 0.4.0\n", more);
        assert_eq!(read(&more), read(&good));

        for wrong in [
            String::new(),
            "hello\n".into(),
            good.replace("update 1", "update 2"),
            good.replace("version 0.4.0\n", ""),
            good.replace("0.4.0", "0.4.0-rc1"),
            good.replace("0.4.0", "newest"),
            good.replace(&row(MAC), ""),
            good.replace(MAC, "yagura-macos.zipper"),
            good.clone() + &row(MAC),
            good.replace(" 9 ", " 0 "),
            good.replace(" 9 ", " +9 "),
            good.replace(" 9 ", " -9 "),
            good.replace(" 9 ", "  9 "),
            good.replace(" 9 ", " 5000000000 "),
            good.replace(" 9 ", " 99999999999999999999999 "),
            good.replace("0a0a\n", "0a\n"),
            good.replace("0a0a\n", "0A0A\n"),
            good.replace("0a0a\n", "0a0a0a\n"),
            good.replace("0a0a\n", "0a0a \n"),
            good.replace('\n', "\r\n"),
        ] {
            let text = if wrong.is_empty() { "\n" } else { &wrong };
            assert_eq!(read(text), Err(Refusal::Contents), "{wrong}");
        }
    }

    #[test]
    fn what_is_no_list_is_refused_before_its_signature_is_looked_at() {
        let read = |list: &[u8]| {
            read_as(list, MAC, version("0.3.0"), |_, _| panic!("asked for a signature"))
        };
        let (text, signature) = BY_1.split_at(BY_1.find("signature ").unwrap());
        for wrong in [
            "",
            "\n",
            "<!DOCTYPE html>\n<title>Sign in to the network</title>\n",
            text,
            signature,
            BY_1.trim_end(),
            &format!("{BY_1}\n"),
            &format!("{BY_1}{MAC} 9 {}\n", "0a".repeat(32)),
            &BY_1.replace("signature ", "signature  "),
            &format!("{text}signature \n"),
            &format!("{text}signature AAAA\n"),
            &format!("{text}{}", signature.repeat(MAX_SIGNATURES + 1)),
            &format!("{text}{}{signature}", "a line\n".repeat(MAX_LIST / 7)),
            &BY_1.replace('\n', "\r\n"),
        ] {
            assert_eq!(read(wrong.as_bytes()), Err(Refusal::NoList), "{wrong}");
        }
        assert_eq!(read(b"\xff\nsignature AAAA\n"), Err(Refusal::NoList));
    }

    /// Both work, so that one of them can be replaced.
    #[test]
    fn there_is_a_spare_key() {
        let keys = keys_in(KEYS);
        assert_eq!(keys.len(), 2);
        let key = |pem: &&str| PublicKey::from_pem(pem).expect("a key that works");
        let (real, test): (Vec<_>, Vec<_>) =
            (keys.iter().map(key).collect(), TEST_KEYS.iter().map(key).collect());
        assert!(real.iter().all(|key| !test.contains(key)));
        assert!(real[0] != real[1]);
        // Nothing else is in the file that the release could take for a key, or not.
        let comments = keys.iter().fold(KEYS.to_string(), |rest, key| rest.replacen(key, "#", 1));
        assert!(comments.lines().all(|line| line.starts_with('#')), "{comments}");
        assert!(!comments.contains("-----") && !KEYS.contains('\r'));
    }

    #[test]
    fn only_a_release_with_keys_updates_itself() {
        assert_eq!(could_be(true, KEYS), cfg!(any(windows, target_os = "macos")));
        assert!(!could_be(false, KEYS));
        assert!(!could_be(true, "# None.\n"));
        // What runs here is not a release.
        assert!(!possible());
    }

    #[test]
    fn keys_are_found_between_comments() {
        assert!(keys_in("").is_empty());
        assert!(keys_in("# -----BEGIN\n# -----END PUBLIC KEY-----\n").is_empty());
        let file = format!("# One\n{}# and another\n{}", TEST_KEYS[0], TEST_KEYS[1]);
        for file in [file.replace("\r\n", "\n"), file.replace('\r', "").replace('\n', "\r\n")] {
            let keys = keys_in(&file).into_iter().map(PublicKey::from_pem);
            assert!(keys.eq(TEST_KEYS.into_iter().map(PublicKey::from_pem)));
        }
    }

    /// What macOS and Windows think of what `openssl` has signed. Both run this in CI.
    #[cfg(any(windows, target_os = "macos"))]
    mod real {
        use super::*;

        const BY_2: &str = include_str!("../tests/update/signed-by-2.txt");
        const BY_A_STRANGER: &str = include_str!("../tests/update/signed-by-stranger.txt");
        const NOT_A_LIST: &str = include_str!("../tests/update/not-a-list.txt");

        fn read(list: &str, keys: &[&str]) -> Result<Option<Release>, Refusal> {
            read_as(list.as_bytes(), FILE, version("0.3.0"), |text, signature| {
                signed_by(keys, text, signature)
            })
        }

        #[test]
        fn lists_from_the_maintainer_are_believed() {
            let release = read(BY_1, &TEST_KEYS).unwrap().unwrap();
            assert_eq!(release.version, version("0.4.0"));
            assert_eq!(read(BY_1, &TEST_KEYS[..1]), read(BY_1, &TEST_KEYS));
            // The spare key does as well, also next to a signature that is not known.
            assert_eq!(read(BY_2, &TEST_KEYS), Ok(Some(release.clone())));
            let signature = |list: &str| list[list.find("signature ").unwrap()..].to_string();
            let both = BY_A_STRANGER.to_string() + &signature(BY_2);
            assert_eq!(read(&both, &TEST_KEYS), Ok(Some(release.clone())));

            let file: &[u8] = if cfg!(windows) { b"for Windows" } else { b"for macOS" };
            assert!(release.is(file));
            let other = file.to_ascii_uppercase();
            for wrong in [&b""[..], &file[1..], &[file, b"\n"].concat(), &other] {
                assert!(!release.is(wrong));
            }
        }

        #[test]
        fn everything_else_is_refused() {
            assert_eq!(read(NOT_A_LIST, &TEST_KEYS), Err(Refusal::Contents));

            let (text, signature) = BY_1.split_at(BY_1.find("signature ").unwrap());
            let other_signature = &NOT_A_LIST[NOT_A_LIST.find("signature ").unwrap()..];
            // The rows as if each file were the one for the other system.
            let swapped = BY_1.replace(MAC, "?").replace(WINDOWS, MAC).replace('?', WINDOWS);
            for wrong in [
                BY_A_STRANGER.to_string(),
                BY_1.replace("0.4.0", "0.5.0"),
                BY_1.replace("0.4.0", "0.2.0"),
                BY_1.replacen(" 9 ", " 8 ", 1),
                BY_1.replace(" 11 ", " 12 "),
                swapped,
                format!("{text}{other_signature}"),
                format!("{text}\n{signature}"),
                format!("{text}signature {}\n", "A".repeat(512)),
            ] {
                assert_ne!(wrong, BY_1);
                assert_eq!(read(&wrong, &TEST_KEYS), Err(Refusal::Signature), "{wrong}");
            }
            // Signed by a key that does not count, or no longer.
            assert_eq!(read(BY_1, &TEST_KEYS[1..]), Err(Refusal::Signature));
            assert_eq!(read(BY_1, &[]), Err(Refusal::Signature));
        }

        /// Every single bit of the signature and of the text counts.
        #[test]
        fn no_bit_can_change() {
            let (text, signatures) = split(BY_1.as_bytes()).unwrap();
            let key = PublicKey::from_pem(TEST_KEYS[0]).unwrap();
            assert!(key.has_signed(text.as_bytes(), &signatures[0]));
            for at in 0..signatures[0].len() * 8 {
                let mut signature = signatures[0];
                signature[at / 8] ^= 1 << (at % 8);
                assert!(!key.has_signed(text.as_bytes(), &signature), "bit {at} of the signature");
            }
            for at in 0..text.len() * 8 {
                let mut text = text.as_bytes().to_vec();
                text[at / 8] ^= 1 << (at % 8);
                assert!(!key.has_signed(&text, &signatures[0]), "bit {at} of the text");
            }
        }
    }
}
