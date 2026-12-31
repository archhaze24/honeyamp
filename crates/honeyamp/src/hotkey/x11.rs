//! X11 passive grabs for the configured shortcuts. An idle client should
//! neither poll the server nor wake the rest of the player.

use std::os::fd::AsFd as _;

use async_io::Async;
use honeyamp_core::command::Command;
use honeyamp_core::keys::{Key, KeyStroke};
use x11rb::connection::Connection as _;
use x11rb::protocol::Event;
use x11rb::protocol::xkb::{ConnectionExt as _, ID, PerClientFlag};
use x11rb::protocol::xproto::{ConnectionExt as _, GrabMode, KeyButMask, Keycode, Keysym, ModMask, Window};
use x11rb::rust_connection::RustConnection;
use xkeysym::key;

use crate::app::AppEvent;
use crate::log;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub(super) async fn listen(bindings: Vec<(KeyStroke, Command)>, events: async_channel::Sender<AppEvent>) -> Result<()> {
    let (conn, screen) = x11rb::connect(None)?;
    let mut repeat = Repeat { detectable: request_detectable_repeat(&conn).unwrap_or(false), last_up: None };
    let setup = conn.setup();
    let root = setup.roots[screen].root;
    let first = setup.min_keycode;
    let mapping = conn.get_keyboard_mapping(first, setup.max_keycode - first + 1)?.reply()?;
    let mut keys = Vec::new();
    for (stroke, command) in bindings {
        let Some(code) = keycode(stroke.key, first, mapping.keysyms_per_keycode, &mapping.keysyms) else {
            log::warn(format_args!("the hotkey {stroke} cannot be registered: no such key for the system"));
            continue;
        };
        let mods = modifiers(&stroke);
        if keys.iter().any(|key: &Shortcut| key.code == code && key.mods == mods) {
            log::warn(format_args!("the hotkey {stroke} is already registered"));
            continue;
        }
        match grab(&conn, root, code, mods) {
            Ok(()) => {
                log::info(format_args!("global hotkey {stroke}: `{command}`"));
                keys.push(Shortcut { code, mods, command, down: false });
            }
            Err(error) => log::warn(format_args!("the hotkey {stroke} cannot be registered: {error}")),
        }
    }
    if keys.is_empty() {
        return Ok(());
    }

    // x11rb's socket is nonblocking. Drain events already in its buffer
    // before waiting for more bytes. Dropping this task closes the
    // connection and releases exactly the grabs this client owns.
    let socket = Async::new_nonblocking(conn.stream().as_fd())?;
    loop {
        while let Some(event) = conn.poll_for_event()? {
            if let Some(command) = repeat.event(&mut keys, event)
                && events.try_send(AppEvent::Hotkey { command, activation_token: None }).is_err()
            {
                return Ok(());
            }
        }
        socket.readable().await?;
    }
}

fn request_detectable_repeat(conn: &RustConnection) -> Result<bool> {
    if !conn.xkb_use_extension(1, 0)?.reply()?.supported {
        return Ok(false);
    }
    let repeat = PerClientFlag::DETECTABLE_AUTO_REPEAT;
    let flags = conn
        .xkb_per_client_flags(
            ID::USE_CORE_KBD.into(),
            repeat,
            repeat,
            Default::default(),
            Default::default(),
            Default::default(),
        )?
        .reply()?;
    Ok(flags.value.contains(repeat))
}

struct Repeat {
    detectable: bool,
    last_up: Option<(Keycode, u32)>,
}

impl Repeat {
    fn event(&mut self, keys: &mut [Shortcut], event: Event) -> Option<Command> {
        // With XKB detectable repeat the only release is the physical one.
        // Other servers repeat with a synthetic release followed by a press
        // of the same key at the same time. Still mark that key as down.
        let previous = self.last_up.take();
        match event {
            Event::KeyPress(e) => pressed(keys, e.detail, e.state).filter(|_| previous != Some((e.detail, e.time))),
            Event::KeyRelease(e) => {
                if !self.detectable {
                    self.last_up = Some((e.detail, e.time));
                }
                released(keys, e.detail);
                None
            }
            _ => None,
        }
    }
}

struct Shortcut {
    code: Keycode,
    mods: ModMask,
    command: Command,
    down: bool,
}

fn pressed(keys: &mut [Shortcut], code: Keycode, state: KeyButMask) -> Option<Command> {
    let mods = state & (KeyButMask::CONTROL | KeyButMask::SHIFT | KeyButMask::MOD1 | KeyButMask::MOD4);
    let key = keys.iter_mut().find(|k| k.code == code && k.mods == ModMask::from(mods.bits()))?;
    if key.down {
        return None;
    }
    key.down = true;
    Some(key.command.clone())
}

fn released(keys: &mut [Shortcut], code: Keycode) {
    // The modifier may have been released first.
    for key in keys.iter_mut().filter(|k| k.code == code) {
        key.down = false;
    }
}

fn grab(conn: &RustConnection, root: Window, code: Keycode, mods: ModMask) -> Result<()> {
    // Caps Lock and Num Lock are part of the server's exact match.
    let locks = [ModMask::default(), ModMask::LOCK, ModMask::M2, ModMask::LOCK | ModMask::M2];
    for (index, lock) in locks.iter().enumerate() {
        let request = conn.grab_key(false, root, mods | *lock, code, GrabMode::ASYNC, GrabMode::ASYNC)?;
        if let Err(error) = request.check() {
            for held in &locks[..index] {
                conn.ungrab_key(code, root, mods | *held)?.check()?;
            }
            return Err(error.into());
        }
    }
    Ok(())
}

fn modifiers(stroke: &KeyStroke) -> ModMask {
    let held = stroke.modifiers;
    let mut mask = ModMask::default();
    for (active, bit) in
        [(held.ctrl, ModMask::CONTROL), (held.alt, ModMask::M1), (held.shift, ModMask::SHIFT), (held.cmd, ModMask::M4)]
    {
        if active {
            mask |= bit;
        }
    }
    mask
}

fn keycode(key: Key, first: Keycode, width: u8, symbols: &[Keysym]) -> Option<Keycode> {
    let symbol = match key {
        Key::Char(c) if c.is_ascii_alphanumeric() || "`\\[],=-.';/".contains(c) => u32::from(c.to_ascii_uppercase()),
        Key::Space => key::space,
        Key::Enter => key::Return,
        Key::Escape => key::Escape,
        Key::Tab => key::Tab,
        Key::Backspace => key::BackSpace,
        Key::Delete => key::Delete,
        Key::Insert => key::Insert,
        Key::Up => key::Up,
        Key::Down => key::Down,
        Key::Left => key::Left,
        Key::Right => key::Right,
        Key::Home => key::Home,
        Key::End => key::End,
        Key::PageUp => key::Page_Up,
        Key::PageDown => key::Page_Down,
        Key::F(n @ 1..=24) => key::F1 + u32::from(n - 1),
        _ => return None,
    };
    // Match any layout of a physical key, including Latin as a second group.
    let offset = symbols.chunks(usize::from(width.max(1))).position(|row| row.contains(&symbol))?;
    first.checked_add(offset.try_into().ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_matches_across_layouts_and_lock_states() {
        let map = [key::a, key::A, 0, 0, key::Cyrillic_tse, key::Cyrillic_TSE, key::w, key::W];
        let stroke: KeyStroke = "<C-A-w>".parse().unwrap();
        assert_eq!(keycode(stroke.key, 8, 4, &map), Some(9));
        assert_eq!(keycode(Key::Char('z'), 8, 4, &map), None);
        let mut keys = [Shortcut { code: 9, mods: modifiers(&stroke), command: Command::Next, down: false }];
        let held = KeyButMask::CONTROL | KeyButMask::MOD1;
        for extra in [KeyButMask::default(), KeyButMask::LOCK, KeyButMask::MOD2, KeyButMask::LOCK | KeyButMask::MOD2] {
            assert_eq!(pressed(&mut keys, 9, held | extra), Some(Command::Next));
            assert_eq!(pressed(&mut keys, 9, held | extra), None);
            released(&mut keys, 9);
        }
        assert_eq!(pressed(&mut keys, 9, held | KeyButMask::SHIFT), None);
        assert_eq!(pressed(&mut keys, 8, held), None);
        assert_eq!(pressed(&mut keys, 9, KeyButMask::CONTROL), None);
    }

    #[test]
    fn releasing_modifiers_first_does_not_leave_a_shortcut_down() {
        let mut keys = [
            Shortcut { code: 8, mods: ModMask::M4, command: Command::Next, down: false },
            Shortcut { code: 8, mods: ModMask::M4 | ModMask::SHIFT, command: Command::Previous, down: false },
        ];
        let held = KeyButMask::MOD4 | KeyButMask::SHIFT;
        assert_eq!(pressed(&mut keys, 8, held), Some(Command::Previous));
        released(&mut keys, 7);
        assert_eq!(pressed(&mut keys, 8, held), None);
        released(&mut keys, 8);
        assert_eq!(pressed(&mut keys, 8, KeyButMask::MOD4), Some(Command::Next));
        released(&mut keys, 8);
        assert_eq!(pressed(&mut keys, 8, held), Some(Command::Previous));
    }

    #[test]
    fn only_a_server_without_detectable_repeat_needs_the_timestamp_check() {
        use x11rb::protocol::xproto::KeyPressEvent;
        let mut keys = [Shortcut { code: 9, mods: ModMask::CONTROL, command: Command::Next, down: false }];
        let key = KeyPressEvent { detail: 9, time: 12, state: KeyButMask::CONTROL, ..Default::default() };
        for detectable in [false, true] {
            let mut repeat = Repeat { detectable, last_up: None };
            assert_eq!(repeat.event(&mut keys, Event::KeyPress(key)), Some(Command::Next));
            assert_eq!(repeat.event(&mut keys, Event::KeyRelease(key)), None);
            assert_eq!(repeat.event(&mut keys, Event::KeyPress(key)), detectable.then_some(Command::Next));
            assert_eq!(repeat.event(&mut keys, Event::KeyPress(key)), None);
            let next = KeyPressEvent { time: 13, ..key };
            repeat.event(&mut keys, Event::KeyRelease(key));
            assert_eq!(repeat.event(&mut keys, Event::KeyPress(next)), Some(Command::Next));
            repeat.event(&mut keys, Event::KeyRelease(next));
        }
    }

    #[test]
    fn named_keys_and_punctuation_use_the_servers_keycodes() {
        let map = [key::space, key::Return, key::comma, key::Down, key::Page_Up, key::F1, key::F24, key::_2];
        for (index, key) in
            [Key::Space, Key::Enter, Key::Char(','), Key::Down, Key::PageUp, Key::F(1), Key::F(24), Key::Char('2')]
                .into_iter()
                .enumerate()
        {
            assert_eq!(keycode(key, 9, 1, &map), Some(9 + index as u8));
        }
        assert_eq!(keycode(Key::F(0), 9, 1, &map), None);
        assert_eq!(keycode(Key::Char('%'), 9, 1, &map), None);
    }
}
