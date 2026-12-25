//! Whether an app is a version of yagura, on macOS. It says who has signed it, and
//! macOS says whether that is true and nothing has changed since: Security.framework,
//! which is also behind `codesign`.

use std::ffi::{c_char, c_int, c_long, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};

use super::Version;
use crate::signature::{Owned, Ref};

unsafe extern "C" {
    fn sysctlbyname(
        name: *const c_char,
        old: *mut c_void,
        old_len: *mut usize,
        new: *mut c_void,
        new_len: usize,
    ) -> c_int;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithBytes(
        allocator: Ref,
        bytes: *const u8,
        len: c_long,
        encoding: u32,
        with_mark: u8,
    ) -> Ref;
    fn CFURLCreateFromFileSystemRepresentation(
        allocator: Ref,
        path: *const u8,
        len: c_long,
        is_folder: u8,
    ) -> Ref;
}

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SecCodeCopySelf(flags: u32, code: *mut Ref) -> i32;
    fn SecCodeCopyDesignatedRequirement(code: Ref, flags: u32, requirement: *mut Ref) -> i32;
    fn SecRequirementCreateWithString(text: Ref, flags: u32, requirement: *mut Ref) -> i32;
    fn SecStaticCodeCreateWithPath(url: Ref, flags: u32, code: *mut Ref) -> i32;
    fn SecStaticCodeCheckValidity(code: Ref, flags: u32, requirement: Ref) -> i32;
}

/// Signed with a certificate that Apple gives to developers for apps outside of the App
/// Store ("Developer ID"). Apple's own words for it, from its technical note TN3127.
const DEVELOPER_ID: &str = "anchor apple generic \
    and certificate 1[field.1.2.840.113635.100.6.2.6] exists \
    and certificate leaf[field.1.2.840.113635.100.6.1.13] exists";

/// The app that another one has to be a version of.
pub enum Like {
    /// This yagura. It has to be signed.
    Running,
    #[cfg(test)]
    App(std::path::PathBuf),
}

pub fn is_from_a_developer(app: &Path) -> bool {
    requirement(DEVELOPER_ID).is_some_and(|requirement| satisfies(app, &requirement))
}

/// Whether `app` is this version, by the same developer and with the same identifier as
/// `like`, and Apple has checked it for malware ("notarized"). The proof of that is in the
/// app, so this needs no network. All of the app counts, for each kind of processor.
///
/// And whether it runs on this macOS. No release says so far that it needs a certain one,
/// but if one does, those who have an older macOS keep a yagura that works.
///
/// macOS before 10.15 does not know `notarized`, so there it is never so.
pub fn is_version_of(app: &Path, like: &Like, version: Version) -> bool {
    let version = format!("info[CFBundleShortVersionString] = \"{version}\"");
    let released = requirement(&format!("{DEVELOPER_ID} and notarized and {version}"));
    let runs = system_version().and_then(|system| requirement(&runs_on(&system)));
    // What macOS takes for the same app in the keychain and in the privacy settings.
    // Without a signature it is this very program, and no other one is like it.
    let same = identity(like);
    [released, runs, same].iter().all(|requirement| {
        requirement.as_ref().is_some_and(|requirement| satisfies(app, requirement))
    })
}

/// macOS compares the numbers in it one by one, so 10.9 comes before 10.15.
pub fn runs_on(system: &str) -> String {
    const NEEDS: &str = "info[LSMinimumSystemVersion]";
    format!("! {NEEDS} exists or {NEEDS} <= \"{system}\"")
}

/// Something like `15.5`.
pub fn system_version() -> Option<String> {
    let mut text = [0u8; 32];
    let mut len = text.len();
    let name = c"kern.osproductversion".as_ptr();
    let result =
        unsafe { sysctlbyname(name, text.as_mut_ptr().cast(), &mut len, null_mut(), 0) };
    let text = std::ffi::CStr::from_bytes_until_nul(&text).ok()?.to_str().ok()?;
    let plain = !text.is_empty() && text.bytes().all(|c| c.is_ascii_digit() || c == b'.');
    (result == 0 && plain).then(|| text.into())
}

fn identity(like: &Like) -> Option<Owned> {
    let code = match like {
        Like::Running => copy(|code| unsafe { SecCodeCopySelf(0, code) }),
        #[cfg(test)]
        Like::App(app) => code_at(app),
    }?;
    copy(|requirement| unsafe { SecCodeCopyDesignatedRequirement(code.get(), 0, requirement) })
}

pub fn satisfies(app: &Path, requirement: &Owned) -> bool {
    const ALL_ARCHITECTURES: u32 = 1 << 0;
    const NESTED_CODE: u32 = 1 << 3;
    const STRICT: u32 = 1 << 4;
    let flags = ALL_ARCHITECTURES | NESTED_CODE | STRICT;
    code_at(app).is_some_and(|code| {
        unsafe { SecStaticCodeCheckValidity(code.get(), flags, requirement.get()) == 0 }
    })
}

fn code_at(app: &Path) -> Option<Owned> {
    let path = app.as_os_str().as_bytes();
    let len = path.len() as c_long;
    let url = unsafe { CFURLCreateFromFileSystemRepresentation(null(), path.as_ptr(), len, 1) };
    let url = Owned::new(url)?;
    copy(|code| unsafe { SecStaticCodeCreateWithPath(url.get(), 0, code) })
}

pub fn requirement(text: &str) -> Option<Owned> {
    const UTF_8: u32 = 0x0800_0100;
    let len = text.len() as c_long;
    let text = unsafe { CFStringCreateWithBytes(null(), text.as_ptr(), len, UTF_8, 0) };
    let text = Owned::new(text)?;
    copy(|requirement| unsafe { SecRequirementCreateWithString(text.get(), 0, requirement) })
}

/// What a function that returns 0 has put into its last argument.
fn copy(function: impl FnOnce(*mut Ref) -> i32) -> Option<Owned> {
    let mut object: *const c_void = null();
    (function(&mut object) == 0).then(|| Owned::new(object))?
}
