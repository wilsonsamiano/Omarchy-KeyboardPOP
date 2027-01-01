//! Types into other apps over Wayland. When KeyboardPOP is the seat's input method (input-method-unstable-v2) it
//! learns when a text field is focused, what is around the cursor, and whether the field is a password, and it
//! commits text straight into the field. Only one input method can hold a seat, so when another one (fcitx5) has
//! it, everything goes through a virtual keyboard (virtual-keyboard-unstable-v1) instead, which works in any app
//! but can't see the field.

use crate::draw::without_last_signs;
use crate::keymap::{self, Keymap, Keysym, symbol_of};
use crate::shortcut;
use crate::system::memory_file;
use crate::typing::{ALT, CONTROL, Key, SUPER, TextSink};
use crate::wayland::{Desktop, Offers, Reader, numbers, text};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Connecting,
    InputMethod,
    VirtualKeyboard,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    ModeChanged,
    FieldActivated,
    FieldDeactivated,
    ContextChanged,
}

/// Kinds of fields and hints about them, of text-input-unstable-v3, which come unchanged
mod kind {
    pub const NORMAL: u32 = 0;
    pub const ALPHA: u32 = 1;
    pub const DIGITS: u32 = 2;
    pub const NUMBER: u32 = 3;
    pub const PHONE: u32 = 4;
    pub const URL: u32 = 5;
    pub const EMAIL: u32 = 6;
    pub const PASSWORD: u32 = 8;
    pub const PIN: u32 = 9;
    pub const TERMINAL: u32 = 13;
    pub const LOWERCASE: u32 = 0x8;
    pub const HIDDEN_TEXT: u32 = 0x40;
    pub const SENSITIVE: u32 = 0x80;
}

/// What the desktop says about the field
#[derive(Clone, Default)]
struct Field {
    active: bool,
    /// The text before the cursor, if the app tells it
    before: Option<String>,
    hint: u32,
    purpose: u32,
    /// The app has told what is in the field. Until then an empty text may only mean that it never does, like
    /// terminals, and those don't delete text when asked to either: they need a real Backspace.
    tells: bool,
}

impl Field {
    fn is_plain(&self) -> bool {
        use kind::*;
        ![DIGITS, NUMBER, PHONE, URL, EMAIL, PASSWORD, PIN, TERMINAL].contains(&self.purpose)
    }
}

pub struct Input {
    desktop: Desktop,
    pub mode: Mode,
    /// Objects of the desktop
    method: Option<u32>,
    keyboard: Option<u32>,
    settled: Option<u32>,
    /// What came since the last `done`, and what counted then
    pending: Field,
    field: Field,
    activated: bool,
    serial: u32,
    /// What this keyboard typed since it last knew the cursor: the only context there is without the input method.
    /// None when the cursor went somewhere that only the app knows
    shadow: Option<String>,
    keys: Option<Keymap>,
    clock: Instant,
    last_key: Option<Instant>,
    /// An AI is being written to in the terminal that has the focus.
    pub chat: bool,
}

impl Input {
    pub fn new(desktop: Desktop) -> Self {
        Self {
            desktop,
            mode: Mode::Connecting,
            method: None,
            keyboard: None,
            settled: None,
            pending: Field::default(),
            field: Field::default(),
            activated: false,
            serial: 0,
            shadow: Some(String::new()),
            keys: None,
            clock: Instant::now(),
            last_key: None,
            chat: false,
        }
    }

    /// Everything that the desktop offers is known now.
    pub fn start(&mut self, offers: &Offers, seat: Option<u32>) {
        let (Some(seat), Some(keyboards)) = (seat, offers.get("zwp_virtual_keyboard_manager_v1")) else {
            self.mode = Mode::Unavailable;
            return;
        };
        let mut desktop = self.desktop.borrow_mut();
        let (manager, keyboard) = (desktop.bind(keyboards.0, "zwp_virtual_keyboard_manager_v1", 1), desktop.new_id());
        desktop.send(manager, 0, &numbers(&[seat, keyboard]));
        self.keyboard = Some(keyboard);
        if let Some(methods) = offers.get("zwp_input_method_manager_v2") {
            let (manager, method, settled) = (desktop.bind(methods.0, "zwp_input_method_manager_v2", 1), desktop.new_id(), desktop.new_id());
            desktop.send(manager, 0, &numbers(&[seat, method]));
            // Hold off on the mode until the desktop says whether the seat already has an input method; `unavailable`
            // comes right away if so.
            desktop.send(crate::wayland::DISPLAY, 0, &numbers(&[settled]));
            (self.method, self.settled) = (Some(method), Some(settled));
        } else {
            self.mode = Mode::VirtualKeyboard;
        }
        drop(desktop);
        self.keys = Keymap::new();
        if self.keys.is_none() {
            eprintln!("keyboardpop: US keymap failed to load; keys will not type");
        }
        self.send_keymap();
    }

    /// An event from the desktop; None when it is not for this.
    pub fn handle(&mut self, object: u32, event: u16, content: &[u8]) -> Option<Option<Event>> {
        if self.settled == Some(object) {
            self.settled = None;
            if self.mode == Mode::Connecting {
                self.mode = Mode::InputMethod;
                return Some(Some(Event::ModeChanged));
            }
            return Some(None);
        }
        if self.method != Some(object) {
            return None;
        }
        Some(self.method_event(event, content))
    }

    fn method_event(&mut self, event: u16, content: &[u8]) -> Option<Event> {
        let mut content = Reader(content);
        match event {
            0 => {
                // Activation resets everything that the desktop said about the old field.
                self.pending = Field { active: true, ..Field::default() };
                self.activated = true;
            }
            1 => self.pending.active = false,
            2 => {
                let (text, cursor) = (content.text()?, content.number()? as usize);
                self.pending.before = Some(String::from_utf8_lossy(&text.as_bytes()[..cursor.min(text.len())]).into_owned());
            }
            4 => (self.pending.hint, self.pending.purpose) = (content.number()?, content.number()?),
            5 => return Some(self.done()),
            6 => {
                self.desktop.borrow_mut().send(self.method.take()?, 6, &[]);
                self.mode = Mode::VirtualKeyboard;
                return Some(Event::ModeChanged);
            }
            _ => {}
        }
        None
    }

    fn done(&mut self) -> Event {
        self.serial = self.serial.wrapping_add(1);
        let was_active = self.field.active;
        // The text and the kind are only sent when they change, so a `done` without them keeps what was known.
        let mut next = self.pending.clone();
        next.before = self.pending.before.take().or_else(|| self.field.before.take().filter(|_| next.active && was_active));
        next.tells |= next.before.as_ref().is_some_and(|text| !text.is_empty());
        self.pending.tells = next.tells;
        self.field = next;
        // Going from one window's field to another's, a desktop may activate the new one without deactivating the old.
        let activated = std::mem::take(&mut self.activated);
        if self.field.active && (!was_active || activated) {
            self.shadow = Some(String::new());
            Event::FieldActivated
        } else if !self.field.active && was_active {
            Event::FieldDeactivated
        } else {
            Event::ContextChanged
        }
    }

    pub fn field_active(&self) -> bool {
        self.field.active
    }

    /// The focused field is a terminal, which is a text field all over.
    pub fn is_terminal(&self) -> bool {
        self.field.active && self.field.purpose == kind::TERMINAL
    }

    /// The keyboard was shown by hand: start from an empty, known context.
    pub fn reset_context(&mut self) {
        self.shadow = Some(String::new());
    }

    /// KeyboardPOP itself pressed a key within this many milliseconds, so a key that the desktop saw then was ours.
    pub fn sent_key_within(&self, milliseconds: u128) -> bool {
        self.last_key.is_some_and(|last| last.elapsed().as_millis() <= milliseconds)
    }

    fn ready(&self) -> bool {
        matches!(self.mode, Mode::InputMethod | Mode::VirtualKeyboard)
    }

    /// The object to commit text with, when there is a field
    fn committing(&self) -> Option<u32> {
        self.method.filter(|_| self.field.active)
    }

    fn send(&self, object: u32, request: u16, content: &[u8]) {
        self.desktop.borrow_mut().send(object, request, content);
    }

    fn send_keymap(&self) {
        let (Some(keyboard), Some(keys)) = (self.keyboard, &self.keys) else { return };
        let bytes = [keys.text().as_bytes(), b"\0"].concat();
        let file = memory_file(0).and_then(|mut file| file.write_all(&bytes).map(|()| file));
        if let Ok(file) = file {
            // Format 1: XKB, version 1
            self.desktop.borrow_mut().send_file(keyboard, 0, &numbers(&[1, bytes.len() as u32]), file.as_raw_fd());
        }
    }

    fn press(&mut self, symbol: Keysym, modifiers: u32) {
        let (Some(keyboard), Some(keys)) = (self.keyboard, &mut self.keys) else { return };
        // "A" is Shift+A and "!" is Shift+1, so the physical key and the symbol agree.
        let changed = keys.ensure(symbol);
        let Some(place) = keys.place(symbol) else { return };
        if changed {
            self.send_keymap();
        }
        let time = self.clock.elapsed().as_millis() as u32;
        self.last_key = Some(Instant::now());
        let modifiers = modifiers | u32::from(place.shift);
        if modifiers != 0 {
            self.send(keyboard, 2, &numbers(&[modifiers, 0, 0, 0]));
        }
        for pressed in [1, 0] {
            self.send(keyboard, 1, &numbers(&[time, u32::from(place.code), pressed]));
        }
        if modifiers != 0 {
            self.send(keyboard, 2, &numbers(&[0; 4]));
        }
    }

    /// The cursor or the text changed in a way that only the app knows.
    fn lose_track(&mut self) {
        self.shadow = None;
        self.field.before = None;
    }
}

impl TextSink for Input {
    fn commit_text(&mut self, content: &str) {
        if !self.ready() {
            return;
        }
        // Newlines are Return presses, so single-line fields submit as usual.
        for (i, line) in content.split('\n').enumerate() {
            if i > 0 {
                self.send_key(Key::Return, false);
            }
            if line.is_empty() {
                continue;
            }
            if let Some(method) = self.committing() {
                self.send(method, 0, &text(line));
                self.send(method, 3, &numbers(&[self.serial]));
                if let Some(before) = &mut self.field.before {
                    before.push_str(line);
                }
            } else {
                for symbol in line.chars().filter_map(|c| symbol_of(c.encode_utf8(&mut [0; 4]))) {
                    self.press(symbol, 0);
                }
            }
            if let Some(shadow) = &mut self.shadow {
                shadow.push_str(line);
            }
        }
    }

    fn delete_before(&mut self, characters: usize) {
        if characters == 0 || !self.ready() {
            return;
        }
        match (self.committing(), self.field.before.as_ref().filter(|_| self.field.tells)) {
            (Some(method), Some(before)) => {
                // In bytes of UTF-8
                let bytes = before.len() - without_last_signs(before, characters).len();
                self.send(method, 2, &numbers(&[bytes as u32, 0]));
                self.send(method, 3, &numbers(&[self.serial]));
            }
            // What the Backspace key sends to a program in a terminal, on the way of the text. GTK's terminals keep key
            // presses waiting while text goes straight in, so with real keys the new word came before they deleted
            // the old one: "iI".
            (Some(method), None) if self.is_terminal() => {
                self.send(method, 0, &text(&"\u{7f}".repeat(characters)));
                self.send(method, 3, &numbers(&[self.serial]));
            }
            _ => (0..characters).for_each(|_| self.press(keymap::BACKSPACE, 0)),
        }
        for text in [&mut self.field.before, &mut self.shadow].into_iter().flatten() {
            text.truncate(without_last_signs(text, characters).len());
        }
    }

    fn send_key(&mut self, key: Key, control: bool) {
        if !self.ready() {
            return;
        }
        let modifiers = if control { CONTROL } else { 0 };
        match key {
            Key::Return => {
                self.press(keymap::RETURN, 0);
                for text in [&mut self.field.before, &mut self.shadow].into_iter().flatten() {
                    text.push('\n');
                }
            }
            Key::BackSpace => {
                self.press(keymap::BACKSPACE, modifiers);
                if control {
                    return self.lose_track();
                }
                for text in [&mut self.field.before, &mut self.shadow].into_iter().flatten() {
                    text.truncate(without_last_signs(text, 1).len());
                }
            }
            Key::Left | Key::Right | Key::Up | Key::Down => {
                let symbol = match key {
                    Key::Left => keymap::LEFT,
                    Key::Right => keymap::RIGHT,
                    Key::Up => keymap::UP,
                    _ => keymap::DOWN,
                };
                self.press(symbol, modifiers);
                self.shadow = None;
            }
        }
    }

    fn send_combo(&mut self, key: &str, modifiers: u32) {
        if let Some(symbol) = symbol_of(key).filter(|_| self.ready()) {
            // These are for the desktop, not for the app.
            let desktop = modifiers & SUPER != 0 || key == "Super_L" || (key == "Tab" && modifiers & ALT != 0);
            let place = self.keys.as_ref().filter(|_| desktop).and_then(|keys| Some((keys, keys.place(symbol)?)));
            if place.and_then(|(keys, place)| shortcut::press(keys, place.code, modifiers)).is_none() {
                self.press(symbol, modifiers);
            }
            // A shortcut or a cursor key can change the text anywhere.
            self.lose_track();
        }
    }

    fn text_before_cursor(&self) -> Option<String> {
        self.committing().and_then(|_| self.field.before.clone().filter(|_| self.field.tells)).or_else(|| self.shadow.clone())
    }

    fn is_password(&self) -> bool {
        self.committing().is_some() && ([kind::PASSWORD, kind::PIN].contains(&self.field.purpose) || self.field.hint & (kind::HIDDEN_TEXT | kind::SENSITIVE) != 0)
    }

    fn wants_numbers(&self) -> bool {
        self.committing().is_some() && (self.is_password() || [kind::DIGITS, kind::NUMBER, kind::PHONE].contains(&self.field.purpose))
    }

    fn wants_auto_capitalization(&self) -> bool {
        self.committing().is_none() || if self.is_terminal() { self.chat } else { self.field.is_plain() && self.field.hint & kind::LOWERCASE == 0 }
    }

    fn wants_autocorrection(&self) -> bool {
        self.committing().is_none() || if self.is_terminal() { self.chat } else { self.field.is_plain() && !self.is_password() }
    }

    fn is_code(&self, before: &str) -> bool {
        self.is_terminal() && (!self.chat || crate::terminal::is_code(before))
    }

    fn wants_learning(&self) -> bool {
        // Only fields that say what they are: typing into whatever window has the focus (another input method is
        // running) could be anything.
        self.committing().is_some() && [kind::NORMAL, kind::ALPHA].contains(&self.field.purpose) && !self.is_password()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wayland::Connection;
    use std::cell::RefCell;
    use std::io::Read;
    use std::os::unix::net::UnixStream;
    use std::rc::Rc;

    /// An input method with number 50 and a virtual keyboard with number 51, and what the desktop gets from them
    fn input() -> (Input, UnixStream) {
        let (here, there) = UnixStream::pair().unwrap();
        there.set_nonblocking(true).unwrap();
        let mut input = Input::new(Rc::new(RefCell::new(Connection::with(here))));
        (input.method, input.keyboard, input.mode, input.keys) = (Some(50), Some(51), Mode::InputMethod, Keymap::new());
        let mut nothing = (input, there);
        sent(&mut nothing);
        nothing
    }

    /// (object, request, first number) of what was sent
    fn sent((input, there): &mut (Input, UnixStream)) -> Vec<(u32, u16, u32)> {
        input.desktop.borrow_mut().flush();
        let mut bytes = Vec::new();
        let _ = there.read_to_end(&mut bytes);
        let (mut rest, mut all) = (&bytes[..], Vec::new());
        while rest.len() >= 8 {
            let mut reader = Reader(rest);
            let (object, word) = (reader.number().unwrap(), reader.number().unwrap());
            let size = (word >> 16) as usize;
            all.push((object, word as u16, if size > 8 { reader.number().unwrap() } else { 0 }));
            rest = &rest[size..];
        }
        all
    }

    fn event(input: &mut Input, event: u16, content: &[u8]) -> Option<Event> {
        input.handle(50, event, content).unwrap()
    }

    fn field(input: &mut Input, before: Option<&str>, hint: u32, purpose: u32) {
        event(input, 0, &[]);
        if let Some(before) = before {
            event(input, 2, &[text(before), numbers(&[before.len() as u32, 0])].concat());
        }
        event(input, 4, &numbers(&[hint, purpose]));
        assert_eq!(event(input, 5, &[]), Some(Event::FieldActivated));
    }

    #[test]
    fn types_into_fields() {
        let mut both = input();
        field(&mut both.0, Some("héllo👍🏽"), 0, 0);
        assert_eq!(both.0.text_before_cursor().unwrap(), "héllo👍🏽");
        both.0.commit_text(" a\nb");
        // Text, commit; Return down and up; text, commit
        assert_eq!(sent(&mut both).iter().map(|sent| (sent.0, sent.1)).collect::<Vec<_>>(), [(50, 0), (50, 3), (51, 1), (51, 1), (50, 0), (50, 3)]);
        assert_eq!(both.0.text_before_cursor().unwrap(), "héllo👍🏽 a\nb");
        both.0.delete_before(4);
        assert_eq!(sent(&mut both), [(50, 2, 4), (50, 3, 1)]);
        // The thumb and its skin color go together.
        both.0.delete_before(1);
        assert_eq!(sent(&mut both), [(50, 2, 8), (50, 3, 1)]);
        assert_eq!(both.0.text_before_cursor().unwrap(), "héllo");
        // A `done` without news keeps the text; the app's own news replaces it.
        assert_eq!(event(&mut both.0, 5, &[]), Some(Event::ContextChanged));
        assert_eq!(both.0.text_before_cursor().unwrap(), "héllo");
        event(&mut both.0, 2, &[text("xyz"), numbers(&[2, 2])].concat());
        event(&mut both.0, 5, &[]);
        assert_eq!(both.0.text_before_cursor().unwrap(), "xy");
        // An arrow key: only the app knows where the cursor is, but it will tell.
        both.0.send_combo("Left", 0);
        assert_eq!(both.0.text_before_cursor(), None);
        event(&mut both.0, 1, &[]);
        assert_eq!(event(&mut both.0, 5, &[]), Some(Event::FieldDeactivated));
        assert!(!both.0.field_active());
    }

    #[test]
    fn a_terminal_gets_what_replaces_a_word_in_order() {
        let mut both = input();
        field(&mut both.0, None, 0, kind::TERMINAL);
        both.0.commit_text("i");
        both.0.delete_before(1);
        both.0.commit_text("I");
        // All of it is text: no key that could come later than what follows it
        assert_eq!(sent(&mut both), [(50, 0, 2), (50, 3, 1), (50, 0, 2), (50, 3, 1), (50, 0, 2), (50, 3, 1)]);
        assert_eq!(both.0.text_before_cursor().unwrap(), "I");
    }

    #[test]
    fn presses_keys_without_a_field() {
        let mut both = input();
        (both.0.method, both.0.mode) = (None, Mode::VirtualKeyboard);
        both.0.commit_text("A");
        // Shift, the key down and up, no Shift
        assert_eq!(sent(&mut both).iter().map(|sent| (sent.0, sent.1)).collect::<Vec<_>>(), [(51, 2), (51, 1), (51, 1), (51, 2)]);
        both.0.commit_text("b");
        both.0.delete_before(1);
        assert_eq!(sent(&mut both).len(), 4);
        assert_eq!(both.0.text_before_cursor().unwrap(), "A");
        assert!(both.0.sent_key_within(500) && both.0.wants_autocorrection() && !both.0.wants_learning() && !both.0.is_password());
        both.0.send_key(Key::BackSpace, true);
        assert_eq!(both.0.text_before_cursor(), None);
        both.0.reset_context();
        assert_eq!(both.0.text_before_cursor().unwrap(), "");
    }

    #[test]
    fn knows_kinds_of_fields() {
        // purpose, hint: password, numbers, capitals, corrections, learning, terminal
        for (purpose, hint, expected) in [
            (0, 0, [false, false, true, true, true, false]),
            (0, 0x8, [false, false, false, true, true, false]),
            (0, 0x40, [true, true, true, false, false, false]),
            (3, 0, [false, true, false, false, false, false]),
            (6, 0, [false, false, false, false, false, false]),
            (7, 0, [false, false, true, true, false, false]),
            (8, 0, [true, true, false, false, false, false]),
            (9, 0, [true, true, false, false, false, false]),
            (13, 0, [false, false, false, false, false, true]),
        ] {
            let mut input = input().0;
            field(&mut input, None, hint, purpose);
            let found = [input.is_password(), input.wants_numbers(), input.wants_auto_capitalization(), input.wants_autocorrection(), input.wants_learning(), input.is_terminal()];
            assert_eq!(found, expected, "purpose {purpose}, hint {hint}");
        }
    }

    #[test]
    fn another_input_method_leaves_the_virtual_keyboard() {
        let mut both = input();
        both.0.mode = Mode::Connecting;
        assert_eq!(event(&mut both.0, 6, &[]), Some(Event::ModeChanged));
        assert_eq!((both.0.mode, both.0.method), (Mode::VirtualKeyboard, None));
        assert_eq!(both.0.handle(50, 5, &[]), None);
    }
}
