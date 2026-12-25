//! Whether an app is a version of yagura, on macOS. It says who has signed it, and
//! macOS says whether that is true and nothing has changed since: Security.framework,
//! which is also behind `codesign`.

use std::ffi::{c_long, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null;

use super::Version;
use crate::signature::{Owned, Ref};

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
/// macOS before 10.15 does not know `notarized`, so there it is never so.
pub fn is_version_of(app: &Path, like: &Like, version: Version) -> bool {
    let version = format!("info[CFBundleShortVersionString] = \"{version}\"");
    let released = requirement(&format!("{DEVELOPER_ID} and notarized and {version}"));
    // What macOS takes for the same app in the keychain and in the privacy settings.
    // Without a signature it is this very program, and no other one is like it.
    let same = identity(like);
    [released, same].iter().all(|requirement| {
        requirement.as_ref().is_some_and(|requirement| satisfies(app, requirement))
    })
}

fn identity(like: &Like) -> Option<Owned> {
    let code = match like {
        Like::Running => copy(|code| unsafe { SecCodeCopySelf(0, code) }),
        #[cfg(test)]
        Like::App(app) => code_at(app),
    }?;
    copy(|requirement| unsafe { SecCodeCopyDesignatedRequirement(code.get(), 0, requirement) })
}

fn satisfies(app: &Path, requirement: &Owned) -> bool {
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

fn requirement(text: &str) -> Option<Owned> {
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
