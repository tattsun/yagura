//! Where the mouse is while another program drags something over the window. winit says
//! nothing about that, and the last place that it did tell is where the mouse was before.
//! So the system has to be asked.

use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

/// In physical pixels from the upper left corner of what yagura draws, like the places that
/// winit tells. It may be outside of the window. None if the system does not say it.
pub fn position(window: &Window) -> Option<(f64, f64)> {
    position_in(window, window.window_handle().ok()?.as_raw())
}

#[cfg(target_os = "macos")]
fn position_in(window: &Window, handle: RawWindowHandle) -> Option<(f64, f64)> {
    use objc2_app_kit::NSView;
    let RawWindowHandle::AppKit(handle) = handle else { return None };
    // SAFETY: it belongs to the window, which is still there when this is over. Only the
    // main thread gets here: winit has no handle for any other.
    let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    let at = view.window()?.mouseLocationOutsideOfEventStream();
    // The window counts from below, and the view of winit from above.
    let at = view.convertPoint_fromView(at, None);
    let scale = window.scale_factor();
    Some((at.x * scale, at.y * scale))
}

#[cfg(windows)]
fn position_in(_: &Window, handle: RawWindowHandle) -> Option<(f64, f64)> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let RawWindowHandle::Win32(handle) = handle else { return None };
    let mut at = POINT { x: 0, y: 0 };
    // SAFETY: both only write to `at`.
    let known = unsafe {
        GetCursorPos(&mut at) != 0 && ScreenToClient(handle.hwnd.get() as _, &mut at) != 0
    };
    known.then_some((at.x.into(), at.y.into()))
}

/// Only with X11. winit does not tell about anything that is dragged with Wayland.
#[cfg(not(any(windows, target_os = "macos")))]
fn position_in(_: &Window, handle: RawWindowHandle) -> Option<(f64, f64)> {
    use std::sync::OnceLock;
    use x11rb::protocol::xproto::ConnectionExt;
    use x11rb::rust_connection::RustConnection;
    static CONNECTION: OnceLock<Option<RustConnection>> = OnceLock::new();
    let window = match handle {
        RawWindowHandle::Xlib(handle) => handle.window as u32,
        RawWindowHandle::Xcb(handle) => handle.window.get(),
        _ => return None,
    };
    // One of its own, because that of winit is not to be had.
    let connection = CONNECTION.get_or_init(|| Some(x11rb::connect(None).ok()?.0)).as_ref()?;
    let at = connection.query_pointer(window).ok()?.reply().ok()?;
    at.same_screen.then_some((at.win_x.into(), at.win_y.into()))
}
