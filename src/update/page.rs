//! Opens the page of a release in the browser of the user.

use super::Version;

const RELEASES: &str = "https://github.com/tattsun/yagura/releases";

/// Of this version, or else of the latest one.
pub fn open(version: Option<Version>) {
    let page = match version {
        Some(version) => format!("{RELEASES}/tag/v{version}"),
        None => format!("{RELEASES}/latest"),
    };
    open_in_browser(page);
}

#[cfg(not(windows))]
fn open_in_browser(page: String) {
    // Comes back as soon as the browser has it.
    std::thread::spawn(move || {
        let _ = std::process::Command::new("/usr/bin/open").arg(page).status();
    });
}

#[cfg(windows)]
fn open_in_browser(page: String) {
    use std::ptr::null;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows_sys::w;

    let page: Vec<u16> = page.encode_utf16().chain([0]).collect();
    let nobody = std::ptr::null_mut();
    unsafe { ShellExecuteW(nobody, w!("open"), page.as_ptr(), null(), null(), SW_SHOWNORMAL) };
}
