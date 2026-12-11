use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use async_channel::{Receiver, Sender, bounded};
use raw_window_handle::{HasDisplayHandle as _, RawDisplayHandle};
use wayland_client::backend::Backend;

const URI_LIST: &str = "text/uri-list";
const GNOME_COPIED_FILES: &str = "x-special/gnome-copied-files";

static CLAIM: Mutex<()> = Mutex::new(());

/// Takes ownership of the native clipboard and serves the file until ownership changes.
pub(crate) fn write_file(
    path: &Path,
    window: &gpui::Window,
    cancelled: Arc<AtomicBool>,
) -> Result<Receiver<Result<(), String>>, String> {
    let payload = Payload::from_path(path)?;
    match window.display_handle().map_err(|error| error.to_string())?.as_raw() {
        RawDisplayHandle::Xcb(_) | RawDisplayHandle::Xlib(_) => {
            start_owner(cancelled, move |ready| x11::publish(payload, ready))
        }
        RawDisplayHandle::Wayland(display) => {
            // SAFETY: the display pointer is valid while borrowed from the GPUI window.
            // We only look up its socket address. The owner opens a separate connection.
            let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
            let socket = UnixStream::from(backend.poll_fd().try_clone_to_owned().map_err(|e| e.to_string())?);
            let address = socket.peer_addr().map_err(|e| e.to_string())?;
            if address.is_unnamed() {
                return Err("The Wayland connection has no address for a second client".into());
            }
            start_owner(cancelled, move |ready| wayland::publish(&address, payload, ready))
        }
        _ => Err("The window has no native Linux clipboard".into()),
    }
}

struct Payload {
    uri_list: String,
    gnome: String,
}

impl Payload {
    fn from_path(path: &Path) -> Result<Self, String> {
        let absolute = std::path::absolute(path).map_err(|error| error.to_string())?;
        let bytes = absolute.as_os_str().as_bytes();
        if bytes.contains(&0) || bytes.len() >= libc::PATH_MAX as usize {
            return Err("The file path is invalid or too long for the clipboard".into());
        }

        // Encode path bytes directly so Unix filenames need not be UTF-8. Leaving only
        // RFC 3986 unreserved bytes and slashes also keeps line breaks out of URI lists.
        let mut uri = String::from("file://");
        for &byte in bytes {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'.' | b'_' | b'~') {
                uri.push(char::from(byte));
            } else {
                const HEX: &[u8] = b"0123456789ABCDEF";
                uri.push('%');
                uri.push(char::from(HEX[usize::from(byte >> 4)]));
                uri.push(char::from(HEX[usize::from(byte & 0x0f)]));
            }
        }
        Ok(Self { uri_list: format!("{uri}\r\n"), gnome: format!("copy\n{uri}") })
    }
}

type NativeResult<T> = Result<T, Box<dyn std::error::Error>>;

struct Ready {
    result: Sender<Result<(), String>>,
    cancelled: Arc<AtomicBool>,
}

impl Ready {
    fn claim(&self) -> NativeResult<MutexGuard<'static, ()>> {
        let guard = CLAIM.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.cancelled.load(Ordering::Acquire) {
            return Err("File copy cancelled".into());
        }
        Ok(guard)
    }

    fn send(&self, result: Result<(), String>) -> NativeResult<()> {
        self.result.send_blocking(result)?;
        Ok(())
    }
}

fn start_owner(
    cancelled: Arc<AtomicBool>,
    publish: impl FnOnce(&Ready) -> NativeResult<()> + Send + 'static,
) -> Result<Receiver<Result<(), String>>, String> {
    let (response, result) = bounded(1);
    let ready = Ready { result: response, cancelled };
    thread::Builder::new()
        .name("honeyamp-file-clipboard".into())
        .spawn(move || {
            if let Err(error) = publish(&ready) {
                let _ = ready.send(Err(error.to_string()));
            }
        })
        .map_err(|error| error.to_string())?;
    Ok(result)
}

mod x11 {
    use super::{GNOME_COPIED_FILES, NativeResult, Payload, Ready, URI_LIST};
    use x11rb::connection::Connection as _;
    use x11rb::protocol::Event;
    use x11rb::protocol::xproto::{
        Atom, AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, SELECTION_NOTIFY_EVENT,
        SelectionNotifyEvent, SelectionRequestEvent, Window, WindowClass,
    };
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as _;
    use x11rb::{COPY_DEPTH_FROM_PARENT, NONE};

    x11rb::atom_manager! {
        Atoms: AtomsCookie {
            CLIPBOARD,
            TARGETS,
            TIMESTAMP,
            MULTIPLE,
            ATOM_PAIR,
            uri_list: URI_LIST.as_bytes(),
            gnome_copied_files: GNOME_COPIED_FILES.as_bytes(),
        }
    }

    pub(super) fn publish(payload: Payload, ready: &Ready) -> NativeResult<()> {
        let (connection, screen) = x11rb::connect(None)?;
        let atoms = Atoms::new(&connection)?.reply()?;
        let window = connection.generate_id()?;
        let root = connection.setup().roots[screen].root;
        connection
            .create_window(
                COPY_DEPTH_FROM_PARENT,
                window,
                root,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_ONLY,
                0,
                &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
            )?
            .check()?;

        // Ask the server for a timestamp without using GPUI's event queue.
        connection.change_property8(PropMode::REPLACE, window, atoms.TIMESTAMP, AtomEnum::INTEGER, &[])?.check()?;
        let time = loop {
            if let Event::PropertyNotify(event) = connection.wait_for_event()?
                && event.window == window
                && event.atom == atoms.TIMESTAMP
            {
                break event.time;
            }
        };
        let claim = ready.claim()?;
        connection.set_selection_owner(window, atoms.CLIPBOARD, time)?.check()?;
        if connection.get_selection_owner(atoms.CLIPBOARD)?.reply()?.owner != window {
            return Err("Another client owns the X11 clipboard".into());
        }
        ready.send(Ok(()))?;
        drop(claim);

        let selection = Selection { connection, atoms, payload, time };
        loop {
            match selection.connection.wait_for_event()? {
                Event::SelectionClear(event)
                    if event.owner == window && event.selection == selection.atoms.CLIPBOARD =>
                {
                    // Closing this connection destroys its window without touching the new owner.
                    return Ok(());
                }
                Event::SelectionRequest(request)
                    if request.owner == window && request.selection == selection.atoms.CLIPBOARD =>
                {
                    selection.respond(request)?;
                }
                _ => {}
            }
        }
    }

    struct Selection {
        connection: RustConnection,
        atoms: Atoms,
        payload: Payload,
        time: u32,
    }

    impl Selection {
        fn respond(&self, request: SelectionRequestEvent) -> NativeResult<()> {
            let property = if request.target == self.atoms.MULTIPLE {
                self.convert_multiple(request.requestor, request.property).map_or(NONE, |()| request.property)
            } else {
                // Older selection clients may ask the owner to choose the property.
                let property = if request.property == NONE { request.target } else { request.property };
                self.convert(request.requestor, request.target, property).map_or(NONE, |()| property)
            };
            let event = SelectionNotifyEvent {
                response_type: SELECTION_NOTIFY_EVENT,
                sequence: 0,
                time: request.time,
                requestor: request.requestor,
                selection: request.selection,
                target: request.target,
                property,
            };
            // A requestor may have closed its window before the reply arrives.
            let _ = self.connection.send_event(false, request.requestor, EventMask::NO_EVENT, event)?.check();
            Ok(())
        }

        fn convert(&self, window: Window, target: Atom, property: Atom) -> NativeResult<()> {
            let atoms = &self.atoms;
            if target == atoms.TARGETS {
                let targets =
                    [atoms.TARGETS, atoms.TIMESTAMP, atoms.MULTIPLE, atoms.uri_list, atoms.gnome_copied_files];
                self.connection
                    .change_property32(PropMode::REPLACE, window, property, AtomEnum::ATOM, &targets)?
                    .check()?;
            } else if target == atoms.TIMESTAMP {
                self.connection
                    .change_property32(PropMode::REPLACE, window, property, AtomEnum::INTEGER, &[self.time])?
                    .check()?;
            } else {
                let bytes = if target == atoms.uri_list {
                    self.payload.uri_list.as_bytes()
                } else if target == atoms.gnome_copied_files {
                    self.payload.gnome.as_bytes()
                } else {
                    return Err("Unsupported X11 clipboard target".into());
                };
                self.connection.change_property8(PropMode::REPLACE, window, property, target, bytes)?.check()?;
            }
            Ok(())
        }

        fn convert_multiple(&self, window: Window, property: Atom) -> NativeResult<()> {
            if property == NONE {
                return Err("Missing X11 MULTIPLE property".into());
            }
            let pair_type = self.atoms.ATOM_PAIR;
            let reply = self.connection.get_property(false, window, property, pair_type, 0, 256)?.reply()?;
            if reply.type_ != pair_type || reply.bytes_after != 0 || reply.value_len % 2 != 0 {
                return Err("Invalid X11 MULTIPLE property".into());
            }
            let mut pairs: Vec<_> = reply.value32().ok_or("Invalid X11 atom pairs")?.collect();
            for [target, output] in pairs.as_chunks_mut::<2>().0 {
                if *output == NONE || *output == property || self.convert(window, *target, *output).is_err() {
                    *output = NONE;
                }
            }
            self.connection.change_property32(PropMode::REPLACE, window, property, pair_type, &pairs)?.check()?;
            Ok(())
        }
    }
}

mod wayland {
    use super::{GNOME_COPIED_FILES, NativeResult, Payload, Ready, URI_LIST};
    use std::fs::File;
    use std::io::{ErrorKind, Write as _};
    use std::os::fd::{AsRawFd as _, OwnedFd};
    use std::os::unix::net::{SocketAddr, UnixStream};
    use std::time::{Duration, Instant};
    use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
    use wayland_client::protocol::{wl_registry, wl_seat};
    use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, delegate_noop};
    use wayland_protocols::ext::data_control::v1::client::{
        ext_data_control_device_v1, ext_data_control_manager_v1, ext_data_control_offer_v1, ext_data_control_source_v1,
    };
    use wayland_protocols_wlr::data_control::v1::client::{
        zwlr_data_control_device_v1, zwlr_data_control_manager_v1, zwlr_data_control_offer_v1,
        zwlr_data_control_source_v1,
    };

    struct Selection {
        payload: Payload,
        finished: bool,
    }

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Selection {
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
    delegate_noop!(Selection: ignore wl_seat::WlSeat);

    pub(super) fn publish(address: &SocketAddr, payload: Payload, ready: &Ready) -> NativeResult<()> {
        let connection = Connection::from_socket(UnixStream::connect_addr(address)?)?;
        let (globals, mut queue) = registry_queue_init::<Selection>(&connection)?;
        let seat_name = globals.contents().with_list(|list| {
            // Pinned GPUI uses the last initial seat advertised, with no multi-seat support.
            list.iter().rev().find(|global| global.interface == "wl_seat").map(|global| global.name)
        });
        let seat = globals.registry().bind(
            seat_name.ok_or("The Wayland compositor has no clipboard seat")?,
            1,
            &queue.handle(),
            (),
        );
        let mut selection = Selection { payload, finished: false };
        let ext_available = globals
            .contents()
            .with_list(|list| list.iter().any(|global| global.interface == "ext_data_control_manager_v1"));
        if ext_available {
            publish_ext(&globals, &mut queue, &seat, &mut selection, ready)
        } else {
            publish_wlr(&globals, &mut queue, &seat, &mut selection, ready)
        }
    }

    // Both data-control protocols have the same clipboard flow and distinct wire types.
    macro_rules! data_control {
        ($publish:ident, $manager:ident::$Manager:ident, $device:ident::$Device:ident,
            $source:ident::$Source:ident, $offer:ident::$Offer:ident) => {
            fn $publish(
                globals: &GlobalList,
                queue: &mut EventQueue<Selection>,
                seat: &wl_seat::WlSeat,
                selection: &mut Selection,
                ready: &Ready,
            ) -> NativeResult<()> {
                let handle = queue.handle();
                let manager = globals.bind::<$manager::$Manager, _, _>(&handle, 1..=1, ())
                    .map_err(|error| format!("Wayland clipboard data-control is unavailable: {error}"))?;
                let device = manager.get_data_device(seat, &handle, ());
                queue.roundtrip(selection)?;
                if selection.finished {
                    return Err("The Wayland clipboard device is unavailable".into());
                }

                let source = manager.create_data_source(&handle, ());
                source.offer(URI_LIST.into());
                source.offer(GNOME_COPIED_FILES.into());
                let claim = ready.claim()?;
                device.set_selection(Some(&source));
                queue.roundtrip(selection)?;
                if selection.finished {
                    return Err("Another client owns the Wayland clipboard".into());
                }
                ready.send(Ok(()))?;
                drop(claim);
                while !selection.finished {
                    queue.blocking_dispatch(selection)?;
                }
                Ok(())
            }

            delegate_noop!(Selection: ignore $manager::$Manager);
            delegate_noop!(Selection: ignore $offer::$Offer);

            impl Dispatch<$device::$Device, ()> for Selection {
                fn event(
                    state: &mut Self,
                    device: &$device::$Device,
                    event: $device::Event,
                    _: &(),
                    _: &Connection,
                    _: &QueueHandle<Self>,
                ) {
                    match event {
                        $device::Event::Selection { id: Some(offer) }
                        | $device::Event::PrimarySelection { id: Some(offer) } => offer.destroy(),
                        $device::Event::Finished => {
                            device.destroy();
                            state.finished = true;
                        }
                        _ => {}
                    }
                }

                wayland_client::event_created_child!(Selection, $device::$Device, [
                    $device::EVT_DATA_OFFER_OPCODE => ($offer::$Offer, ())
                ]);
            }

            impl Dispatch<$source::$Source, ()> for Selection {
                fn event(
                    state: &mut Self,
                    source: &$source::$Source,
                    event: $source::Event,
                    _: &(),
                    _: &Connection,
                    _: &QueueHandle<Self>,
                ) {
                    match event {
                        $source::Event::Send { mime_type, fd } => {
                            let bytes = match mime_type.as_str() {
                                URI_LIST => state.payload.uri_list.as_bytes(),
                                GNOME_COPIED_FILES => state.payload.gnome.as_bytes(),
                                _ => return,
                            };
                            send(fd, bytes);
                        }
                        $source::Event::Cancelled => {
                            source.destroy();
                            state.finished = true;
                        }
                        _ => {}
                    }
                }
            }
        };
    }

    data_control!(
        publish_ext,
        ext_data_control_manager_v1::ExtDataControlManagerV1,
        ext_data_control_device_v1::ExtDataControlDeviceV1,
        ext_data_control_source_v1::ExtDataControlSourceV1,
        ext_data_control_offer_v1::ExtDataControlOfferV1
    );
    data_control!(
        publish_wlr,
        zwlr_data_control_manager_v1::ZwlrDataControlManagerV1,
        zwlr_data_control_device_v1::ZwlrDataControlDeviceV1,
        zwlr_data_control_source_v1::ZwlrDataControlSourceV1,
        zwlr_data_control_offer_v1::ZwlrDataControlOfferV1
    );

    fn send(fd: OwnedFd, mut bytes: &[u8]) {
        let file = File::from(fd);
        let fd = file.as_raw_fd();
        // SAFETY: the live file owns this descriptor throughout the transfer.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return;
        }

        // Normally the whole list fits in the pipe. A stalled reader must not keep
        // this owner alive indefinitely after someone else takes the clipboard.
        let deadline = Instant::now() + Duration::from_secs(1);
        while !bytes.is_empty() {
            match (&file).write(bytes) {
                Ok(0) => break,
                Ok(written) => bytes = &bytes[written..],
                Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        break;
                    }
                    let mut watch = libc::pollfd { fd, events: libc::POLLOUT, revents: 0 };
                    // SAFETY: exactly one initialized entry is passed and the file is still live.
                    if unsafe { libc::poll(&mut watch, 1, remaining.as_millis() as libc::c_int) } <= 0 {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    }
}
