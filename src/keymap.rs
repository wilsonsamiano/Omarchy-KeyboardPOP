//! The physical US layout.
//!
//! KeyboardPOP used to number keysyms from evdev 1, which put BackSpace on evdev 2. That code is the "1" key,
//! so apps that type the physical key (Brave does) inserted "1" instead of deleting.

use std::collections::BTreeMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::fmt::Write;
use std::ptr::null;

pub type Keysym = u32;

pub const BACKSPACE: Keysym = 0xff08;
pub const TAB: Keysym = 0xff09;
pub const RETURN: Keysym = 0xff0d;
pub const LEFT: Keysym = 0xff51;
pub const UP: Keysym = 0xff52;
pub const RIGHT: Keysym = 0xff53;
pub const DOWN: Keysym = 0xff54;

/// One key: `code` is a Linux evdev code (A is 30, BackSpace is 14). `shift` means that the symbol is the
/// shifted one, so "A" is Shift+A and "!" is Shift+1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub code: u16,
    pub shift: bool,
}

/// 247 + 8 is XKB keycode 255, the top of the map.
const CODES: u16 = 248;
/// Codes that the US layout leaves blank. Extra symbols use these, and once they are full the oldest one is
/// used again, so a new symbol can't land on BackSpace or a letter.
const MOST_SPARES: usize = 32;

pub struct Keymap {
    /// By evdev code: the symbol, and the one with Shift (0: none)
    keys: BTreeMap<u16, (Keysym, Keysym)>,
    /// Extra keys, in the order in which they are used
    spares: Vec<(u16, Option<Keysym>)>,
    next_spare: usize,
}

impl Keymap {
    pub fn new() -> Option<Self> {
        let mut keys = BTreeMap::new();
        // SAFETY: the names are C strings, everything is checked for null, and freed after its last use. The
        // symbols are only read while the map lives, as many as the call says there are.
        unsafe {
            let context = xkb_context_new(0);
            if context.is_null() {
                return None;
            }
            let names = Names { rules: c"evdev".as_ptr(), model: c"pc105".as_ptr(), layout: c"us".as_ptr(), variant: null(), options: null() };
            let map = xkb_keymap_new_from_names(context, &names, 0);
            if map.is_null() {
                xkb_context_unref(context);
                return None;
            }
            for code in 0..CODES {
                let symbol = |level| {
                    let mut symbols = null();
                    let count = xkb_keymap_key_get_syms_by_level(map, u32::from(code) + 8, 0, level, &mut symbols);
                    if count > 0 { *symbols } else { 0 }
                };
                let (base, shifted) = (symbol(0), symbol(1));
                if base != 0 || shifted != 0 {
                    keys.insert(code, (if base != 0 { base } else { shifted }, shifted));
                }
            }
            xkb_keymap_unref(map);
            xkb_context_unref(context);
        }
        // KEY_DELETEFILE and KEY_CLOSECD are blank on the US map, and a client that ignores the keymap could still
        // act on them.
        let blank = (1..CODES).filter(|code| !keys.contains_key(code) && ![146, 160].contains(code));
        let spares: Vec<_> = blank.take(MOST_SPARES).map(|code| (code, None)).collect();
        let map = Self { keys, spares, next_spare: 0 };
        let plain = |code| Some(Place { code, shift: false });
        (map.place(BACKSPACE) == plain(14) && map.place(0x61) == plain(30) && !map.spares.is_empty()).then_some(map)
    }

    /// Where a symbol is. The lowest code wins, so the number row beats the keypad.
    pub fn place(&self, symbol: Keysym) -> Option<Place> {
        let mut own = self.spares.iter().filter(|spare| spare.1 == Some(symbol));
        if let Some((code, _)) = own.next() {
            return Some(Place { code: *code, shift: false });
        }
        let has = |(code, (base, shifted)): (&u16, &(Keysym, Keysym))| {
            (*base == symbol || *shifted == symbol).then_some(Place { code: *code, shift: *base != symbol })
        };
        self.keys.iter().filter(|_| symbol != 0).find_map(has)
    }

    /// Gives a symbol that the US layout has no key for (an emoji, "€") a key of its own past F12. True when
    /// the text of the map changed and has to be sent again.
    pub fn ensure(&mut self, symbol: Keysym) -> bool {
        if symbol == 0 || self.place(symbol).is_some() {
            return false;
        }
        let at = self.next_spare % self.spares.len();
        self.next_spare += 1;
        self.spares[at].1 = Some(symbol);
        self.keys.insert(self.spares[at].0, (symbol, 0));
        true
    }

    pub fn text(&self) -> String {
        let (mut codes, mut symbols) = (String::new(), String::new());
        for (code, (base, shifted)) in self.keys.iter().filter(|(code, _)| **code > 0) {
            let _ = writeln!(codes, "    <K{code}> = {};", code + 8);
            let second = if *shifted != 0 && shifted != base { format!(", {}", name(*shifted)) } else { String::new() };
            let _ = writeln!(symbols, "    key <K{code}> {{ [ {}{second} ] }};", name(*base));
        }
        // Left Shift, Caps Lock, left Control, left Alt, left Super
        for (modifier, symbol) in [("Shift", 0xffe1), ("Lock", 0xffe5), ("Control", 0xffe3), ("Mod1", 0xffe9), ("Mod4", 0xffeb)] {
            if let Some(Place { code, shift: false }) = self.place(symbol) {
                let _ = writeln!(symbols, "    modifier_map {modifier} {{ <K{code}> }};");
            }
        }
        format!(
            "xkb_keymap {{\n  xkb_keycodes \"keyboardpop\" {{\n    minimum = 8;\n    maximum = 255;\n{codes}  }};\n  \
             xkb_types \"keyboardpop\" {{ include \"complete\" }};\n  xkb_compatibility \"keyboardpop\" {{ include \"complete\" }};\n  \
             xkb_symbols \"keyboardpop\" {{\n{symbols}  }};\n}};\n"
        )
    }
}

fn name(symbol: Keysym) -> String {
    let mut name = [0_u8; 64];
    // SAFETY: the size is that of the array, and the result ends with a zero byte in it.
    let size = unsafe { xkb_keysym_get_name(symbol, name.as_mut_ptr().cast(), name.len()) };
    match CStr::from_bytes_until_nul(&name) {
        Ok(name) if size > 0 => name.to_string_lossy().into_owned(),
        _ => format!("U{:04X}", symbol & 0xff_ffff),
    }
}

/// The symbol of a character, or of a name such as "Escape"; None when there is none
pub fn symbol_of(key: &str) -> Option<Keysym> {
    let mut characters = key.chars();
    // SAFETY: the name is a C string.
    let symbol = match (characters.next()?, characters.next()) {
        (character, None) => unsafe { xkb_utf32_to_keysym(character as u32) },
        _ => unsafe { xkb_keysym_from_name(CString::new(key).ok()?.as_ptr(), 0) },
    };
    (symbol != 0).then_some(symbol)
}

#[repr(C)]
struct Names {
    rules: *const c_char,
    model: *const c_char,
    layout: *const c_char,
    variant: *const c_char,
    options: *const c_char,
}

unsafe extern "C" {
    fn xkb_context_new(flags: c_int) -> *mut c_void;
    fn xkb_context_unref(context: *mut c_void);
    fn xkb_keymap_new_from_names(context: *mut c_void, names: *const Names, flags: c_int) -> *mut c_void;
    fn xkb_keymap_unref(map: *mut c_void);
    fn xkb_keymap_key_get_syms_by_level(map: *mut c_void, key: u32, layout: u32, level: u32, symbols: *mut *const Keysym) -> c_int;
    fn xkb_keysym_get_name(symbol: Keysym, name: *mut c_char, size: usize) -> c_int;
    fn xkb_keysym_from_name(name: *const c_char, flags: c_int) -> Keysym;
    fn xkb_utf32_to_keysym(character: u32) -> Keysym;
    #[cfg(test)]
    fn xkb_keymap_new_from_string(context: *mut c_void, text: *const c_char, format: c_int, flags: c_int) -> *mut c_void;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(map: &Keymap, key: &str) -> (u16, bool) {
        map.place(symbol_of(key).unwrap()).map_or((0, false), |place| (place.code, place.shift))
    }

    /// The code that types this symbol once the desktop has read the map
    fn read_back(text: &str, symbol: Keysym) -> Option<u32> {
        let text = CString::new(text).unwrap();
        // SAFETY: as in new()
        unsafe {
            let context = xkb_context_new(0);
            let map = xkb_keymap_new_from_string(context, text.as_ptr(), 1, 0);
            assert!(!map.is_null(), "the desktop could not read the map");
            let found = (8..256).find(|code| {
                let mut symbols = null();
                (0..2).any(|level| xkb_keymap_key_get_syms_by_level(map, *code, 0, level, &mut symbols) > 0 && *symbols == symbol)
            });
            xkb_keymap_unref(map);
            xkb_context_unref(context);
            found.map(|code| code - 8)
        }
    }

    #[test]
    fn keys_are_where_a_us_keyboard_has_them() {
        let map = Keymap::new().unwrap();
        for (key, code, shift) in [
            ("BackSpace", 14, false), ("Return", 28, false), ("Tab", 15, false), ("Escape", 1, false), ("space", 57, false), ("a", 30, false),
            ("A", 30, true), ("1", 2, false), ("!", 2, true), ("Left", 105, false), ("Up", 103, false), ("Down", 108, false), ("Right", 106, false),
            ("?", 53, true), (".", 52, false),
        ] {
            assert_eq!(at(&map, key), (code, shift), "{key}");
        }
    }

    #[test]
    fn other_symbols_get_keys_of_their_own() {
        let mut map = Keymap::new().unwrap();
        assert!(!map.ensure(symbol_of("a").unwrap()));
        assert_eq!(map.place(symbol_of("€").unwrap()), None);
        let before: Vec<_> = ["BackSpace", "Return", "a", "1"].map(|key| at(&map, key)).into();
        let symbols: Vec<Keysym> = (0..40).map(|i| symbol_of(&char::from_u32(0x1f600 + i).unwrap().to_string()).unwrap()).collect();
        for symbol in &symbols {
            assert!(map.ensure(*symbol) && !map.ensure(*symbol));
            let place = map.place(*symbol).unwrap();
            assert!(!place.shift && ![146, 160, 14, 28].contains(&place.code));
        }
        // The oldest ones have made room.
        assert_eq!(map.place(symbols[0]), None);
        assert!(map.place(symbols[39]).is_some());
        assert_eq!(["BackSpace", "Return", "a", "1"].map(|key| at(&map, key)).to_vec(), before);
        let text = map.text();
        for symbol in [BACKSPACE, RETURN, LEFT, symbols[20], symbols[39]] {
            assert_eq!(read_back(&text, symbol), map.place(symbol).map(|place| u32::from(place.code)));
        }
    }
}
