//! Who yagura runs as on Windows.

use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_INFORMATION_CLASS, TOKEN_QUERY, TOKEN_USER,
    TokenElevation, TokenUser,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// Whether with the rights of an administrator.
pub fn is_elevated() -> Option<bool> {
    // Windows gives no answer at all if there is more room than this one needs.
    let answer = ask(TokenElevation, size_of::<TOKEN_ELEVATION>())?;
    let elevation = unsafe { answer.as_ptr().cast::<TOKEN_ELEVATION>().read_unaligned() };
    Some(elevation.TokenIsElevated != 0)
}

/// The user, in the form `S-1-…`.
pub fn user() -> Option<String> {
    // Enough for any user: a SID has at most 68 bytes.
    let answer = ask(TokenUser, 256)?;
    let user = unsafe { answer.as_ptr().cast::<TOKEN_USER>().read_unaligned() };
    let mut text = null_mut();
    if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut text) } == 0 {
        return None;
    }
    let len = (0..).take_while(|&i| unsafe { *text.add(i) } != 0).count();
    let sid = String::from_utf16(unsafe { std::slice::from_raw_parts(text, len) }).ok();
    unsafe { LocalFree(text.cast()) };
    sid
}

fn ask(what: TOKEN_INFORMATION_CLASS, room: usize) -> Option<Vec<u8>> {
    let mut token: HANDLE = null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    let mut answer = vec![0u8; room];
    let mut len = 0;
    let (space, size) = (answer.as_mut_ptr().cast(), answer.len() as u32);
    let ok = unsafe { GetTokenInformation(token, what, space, size, &mut len) };
    unsafe { CloseHandle(token) };
    (ok != 0).then_some(answer)
}
