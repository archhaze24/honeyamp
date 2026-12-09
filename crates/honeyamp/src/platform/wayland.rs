use gpui::Window;
use raw_window_handle::{HasDisplayHandle as _, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry, wl_surface::WlSurface};
use wayland_client::{Connection, Dispatch, Proxy as _, QueueHandle, delegate_noop};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

struct ActivationQueue;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for ActivationQueue {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(ActivationQueue: ignore XdgActivationV1);

/// Sends an external token to the compositor using the connection that owns the surface.
pub(super) fn activate(window: &Window, token: &str) -> Option<()> {
    let RawDisplayHandle::Wayland(display) = window.display_handle().ok()?.as_raw() else { return None };
    let RawWindowHandle::Wayland(surface) = HasWindowHandle::window_handle(window).ok()?.as_raw() else { return None };

    // SAFETY: GPUI keeps both libwayland handles live while the window is borrowed.
    // The guest backend has its own queue and drops before the borrow ends.
    let connection =
        Connection::from_backend(unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) });
    let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast()) }.ok()?;
    let surface = WlSurface::from_id(&connection, id).ok()?;
    let (globals, queue) = registry_queue_init::<ActivationQueue>(&connection).ok()?;
    let activation = globals.bind::<XdgActivationV1, _, _>(&queue.handle(), 1..=1, ());
    globals.destroy();
    let activation = activation.ok()?;
    activation.activate(token.to_owned(), &surface);
    activation.destroy();
    // GPUI's event loop also flushes this display.
    let _ = connection.flush();
    Some(())
}
