//! With Wayland, no window can come to the front by itself. It has to show a token from
//! somebody who has just been clicked on, such as a notification. winit can only do that
//! for a new window, so this tells the compositor over the connection that winit has.

use wayland_client::backend::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::{Event, WlRegistry};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;
use winit::raw_window_handle::{
    HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle,
};
use winit::window::Window;

struct Nothing;

impl Dispatch<WlRegistry, GlobalListContents> for Nothing {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Nothing: ignore XdgActivationV1);

/// Whether the compositor could be asked to. None also means that this is not Wayland.
pub fn activate(window: &Window, token: &str) -> Option<()> {
    let RawDisplayHandle::Wayland(display) = window.display_handle().ok()?.as_raw() else {
        return None;
    };
    let RawWindowHandle::Wayland(surface) = window.window_handle().ok()?.as_raw() else {
        return None;
    };
    // SAFETY: both belong to the window, which is still there when this is over. The
    // connection does not close the display in the end, because it has not opened it.
    let (backend, surface) = unsafe {
        let surface = ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast());
        (Backend::from_foreign_display(display.display.as_ptr().cast()), surface.ok()?)
    };
    let connection = Connection::from_backend(backend);
    let (globals, queue) = registry_queue_init::<Nothing>(&connection).ok()?;
    let activation: XdgActivationV1 = globals.bind(&queue.handle(), 1..=1, ()).ok()?;
    activation.activate(token.into(), &WlSurface::from_id(&connection, surface).ok()?);
    activation.destroy();
    connection.flush().ok()
}
