//! Shortcuts of the desktop, such as Super+Space.
//!
//! Wayfire leaves its shortcuts alone when the keys come from the connection of the input method, as these could be
//! keys that it handed to the input method before. So they get a connection of their own, for a moment.

use crate::keymap::Keymap;
use crate::system::memory_file;
use crate::typing::{ALT, CONTROL, SUPER};
use crate::wayland::{Connection, DISPLAY, REGISTRY, Reader, numbers};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::time::Duration;

/// The modifiers, with the codes of their keys
const HELD: [(u32, u16); 3] = [(CONTROL, 29), (ALT, 56), (SUPER, 125)];

/// Which keys go down and up, in this order; `key` is the last one down.
fn presses(key: u16, modifiers: u32) -> Vec<(u16, bool)> {
    let held = HELD.iter().filter(|(modifier, _)| modifiers & modifier != 0).map(|(_, code)| *code).filter(|code| *code != key);
    let down: Vec<u16> = held.chain([key]).collect();
    down.iter().map(|code| (*code, true)).chain(down.iter().rev().map(|code| (*code, false))).collect()
}

/// Waits until the desktop has done everything so far.
fn catch_up(connection: &mut Connection, mut each: impl FnMut(u32, u16, &[u8])) -> Option<()> {
    let done = connection.new_id();
    connection.send(DISPLAY, 0, &numbers(&[done]));
    connection.flush();
    loop {
        for (object, event, content) in connection.receive()? {
            if object == done {
                return Some(());
            }
            each(object, event, &content);
        }
    }
}

/// Presses a key by its evdev code, with modifiers held. None when that is not possible.
pub fn press(keys: &Keymap, key: u16, modifiers: u32) -> Option<()> {
    let mut connection = Connection::open()?;
    // The desktop answers at once. If it doesn't, the keyboard must not hang.
    connection.give_up_after(Duration::from_millis(500));
    let (mut seat, mut keyboards) = (None, None);
    catch_up(&mut connection, |object, event, content| {
        let mut content = Reader(content);
        if (object, event) == (REGISTRY, 0)
            && let (Some(name), Some(interface)) = (content.number(), content.text())
        {
            match interface.as_str() {
                "wl_seat" => seat = seat.or(Some(name)),
                "zwp_virtual_keyboard_manager_v1" => keyboards = Some(name),
                _ => {}
            }
        }
    })?;
    let (seat, manager) = (connection.bind(seat?, "wl_seat", 1), connection.bind(keyboards?, "zwp_virtual_keyboard_manager_v1", 1));
    let keyboard = connection.new_id();
    connection.send(manager, 0, &numbers(&[seat, keyboard]));
    let map = [keys.text().as_bytes(), b"\0"].concat();
    let mut file = memory_file(0).ok()?;
    file.write_all(&map).ok()?;
    // Format 1: XKB, version 1
    connection.send_file(keyboard, 0, &numbers(&[1, map.len() as u32]), file.as_raw_fd());
    let mut held = 0;
    for (time, (code, down)) in presses(key, modifiers).into_iter().enumerate() {
        connection.send(keyboard, 1, &numbers(&[time as u32, u32::from(code), u32::from(down)]));
        if let Some((modifier, _)) = HELD.iter().find(|(_, held)| *held == code) {
            held ^= modifier;
            connection.send(keyboard, 2, &numbers(&[held, 0, 0, 0]));
        }
    }
    catch_up(&mut connection, |_, _, _| {})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_modifiers_around_the_key() {
        assert_eq!(presses(57, SUPER), [(125, true), (57, true), (57, false), (125, false)]);
        assert_eq!(presses(125, 0), [(125, true), (125, false)]);
        assert_eq!(presses(125, SUPER), [(125, true), (125, false)]);
        assert_eq!(presses(15, ALT | CONTROL).len(), 6);
    }
}
