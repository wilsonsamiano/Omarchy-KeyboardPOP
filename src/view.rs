//! The keys, ported from PressPop Keyboard's KeyboardView.kt (MIT, Wilson Samiano): the iPhone-style popup bubble, the
//! long-press accent picker, flick-down symbols, swipe typing with its trail, the Space-bar cursor, and Delete
//! repeat. What a key *does* is the business of `typing`.
//!
//! Times are milliseconds on any one steady clock.

use crate::draw::{Align, BRIGHT_POINTS, Part, Shape, Text};
use crate::geometry::{Point, Rect, point, rect};
use crate::json::{Json, object};
use crate::swipe::{Trace, match_shapes};
use crate::system::{timestamp, user_folder};
use crate::taps::Geometry;
use crate::theme::{Color, Palette};
use crate::typing::{ALT, CONTROL, SUPER, TextSink, Typing};
use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Write;

const GAP: f64 = 6.0;
/// On a small card every point is worth more to the keys.
fn gap(width: f64) -> f64 {
    if width < 500.0 { 4.0 } else { GAP }
}

/// Where the keys are
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Layout {
    /// Like on a phone, with a slim row of control keys above
    #[default]
    Phone,
    /// Like a real keyboard: across the whole width, with the control keys beside the letters
    Wide,
    /// A half for each thumb at the sides, with digits and arrows between them
    Split,
}
/// Letters and what is beside them on each side of a split keyboard, and what is between, counted in keys
const HALF: f64 = 6.0;
const SPACE_BETWEEN: f64 = 0.5;
const SPLIT: f64 = 2.0 * HALF + 5.0 + 2.0 * SPACE_BETWEEN;
/// How far outside a key still counts as it
const TOLERANCE: f64 = 26.0;
/// On a wide screen the rows stop growing and sit in the middle, so keys stay a comfortable size for thumbs.
const MOST_WIDTH: f64 = 960.0;
/// The control row (first) is slimmer than the typing rows.
const CONTROL_ROW: f64 = 0.72;

/// Columns and rows of the number pad
const PAD: (f64, f64) = (7.0, 4.0);
const LONG_PRESS: i64 = 500;
const SPACE_HOLD: i64 = 400;
const FIRST_REPEAT: i64 = 450;
const NEXT_REPEAT: i64 = 60;

/// How high the square keys of the number pad are together, where they take all of this width
pub fn number_pad_height(width: f64) -> f64 {
    let gap = gap(width);
    ((width - gap * 2.0) / PAD.0 * PAD.1 + gap).floor()
}

const EMOJI: [&str; 30] = [
    "😀", "😂", "😍", "🥰", "😎", "🤔", "😢", "😡", "👍", "👏", "❤️", "🔥", "💯", "🎉", "🙏", "🙌", "⭐", "🌙", "☀️", "🎂", "🍕", "🚗", "🏠", "⚽", "🎵",
    "📱", "💡", "😊", "😅", "😴",
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Page {
    Letters,
    Numbers,
    Symbols,
    Emoji,
    Numpad,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// Types what is on it
    Char,
    Space,
    Shift,
    Delete,
    Page(Page),
    Enter,
    /// Ctrl, Alt, or Super, which hold for the next key
    Modifier(u32),
    /// A key that isn't text, with its XKB name
    Control(&'static str),
    /// The next language
    Language,
}

#[derive(Clone, Debug)]
pub struct Key {
    pub label: String,
    pub action: Action,
    pub area: Rect,
    weight: f64,
    /// The empty space on its left, counted like the weight
    before: f64,
}

impl Key {
    /// Delete and the arrows repeat while held, like on a hardware keyboard.
    fn repeats(&self) -> bool {
        matches!(self.action, Action::Delete | Action::Control("Left" | "Right" | "Up" | "Down"))
    }
}

/// Pull a key down to type the symbol printed in its corner.
pub fn secondary_of(letter: char) -> Option<&'static str> {
    const SYMBOLS: [&str; 26] = [
        "@", "/", "+", "$", "3", "&", "*", "(", "8", ")", "'", "\"", ":", ";", "9", "0", "1", "4", "#", "5", "7", "=", "2", "-", "6", "%",
    ];
    letter.is_ascii_alphabetic().then(|| SYMBOLS[usize::from(letter.to_ascii_lowercase() as u8 - b'a')])
}

/// Hold a letter for its accents.
pub fn accents_of(letter: char) -> &'static [&'static str] {
    match letter.to_ascii_lowercase() {
        'a' => &["à", "á", "â", "ä", "ã", "å", "æ"],
        'e' => &["è", "é", "ê", "ë"],
        'i' => &["ì", "í", "î", "ï"],
        'o' => &["ò", "ó", "ô", "ö", "õ", "ø"],
        'u' => &["ù", "ú", "û", "ü"],
        'n' => &["ñ"],
        'c' => &["ç"],
        's' => &["ß", "ś", "š"],
        'y' => &["ý", "ÿ"],
        'l' => &["ł"],
        'z' => &["ź", "ż", "ž"],
        'r' => &["ř"],
        't' => &["ť"],
        'd' => &["ď"],
        'g' => &["ğ"],
        _ => &[],
    }
}

/// The touch that is going on
#[derive(Default)]
struct Gesture {
    finger: i32,
    /// The key under the finger, and the one where it landed
    pressed: Option<usize>,
    landed: Option<usize>,
    start: Point,
    last: Point,
    since: i64,
    points: Vec<Point>,
    times: Vec<i64>,
    /// Lowercase letters that it crossed, in order
    visited: Vec<char>,
    /// The symbol of a pull straight down, and how far it is pulled (0 to 1)
    flick: Option<&'static str>,
    pull: f64,
    /// It turned out to be a glide.
    flick_cancelled: bool,
    /// The accents of a held letter, with the one that is chosen
    accents: Option<(&'static [&'static str], usize)>,
    /// Moving the text cursor: where the last step was
    cursor: Option<Point>,
    repeated: bool,
    long_press: Option<i64>,
    space_hold: Option<i64>,
    repeat: Option<i64>,
}

pub struct View {
    pub page: Page,
    pub keys: Vec<Key>,
    layout: Layout,
    /// What the key for it shows
    language: String,
    size: (f64, f64),
    keys_top: f64,
    space: String,
    /// Shift, and Shift that stays: what the letters show
    shift: (bool, bool),
    gesture: Option<Gesture>,
    /// Fingers that landed while another was busy (holding Delete, gliding): each is a plain tap on the key where it
    /// landed, which counts when it lifts.
    others: BTreeMap<i32, (usize, Point)>,
}

impl View {
    pub fn new() -> Self {
        Self {
            page: Page::Letters,
            keys: Vec::new(),
            layout: Layout::Phone,
            language: String::new(),
            size: (0.0, 0.0),
            keys_top: 0.0,
            space: "space".into(),
            shift: (false, false),
            gesture: None,
            others: BTreeMap::new(),
        }
    }

    // ---- Layout

    pub fn set_size<S: TextSink>(&mut self, width: f64, height: f64, keys_top: f64, typing: &mut Typing<S>) {
        if (width, height, keys_top) != (self.size.0, self.size.1, self.keys_top) {
            (self.size, self.keys_top) = ((width, height), keys_top);
            self.rebuild(typing);
        }
    }

    pub fn set_layout<S: TextSink>(&mut self, layout: Layout, typing: &mut Typing<S>) {
        if layout != self.layout {
            self.layout = layout;
            self.cancel();
            self.rebuild(typing);
        }
    }

    pub fn set_page<S: TextSink>(&mut self, page: Page, typing: &mut Typing<S>) {
        if page != self.page {
            self.page = page;
            // What other fingers hold is not there any more.
            self.cancel();
            self.rebuild(typing);
        }
    }

    pub fn set_space_label<S: TextSink>(&mut self, label: &str, typing: &mut Typing<S>) {
        if label != self.space {
            self.space = label.into();
            self.rebuild(typing);
        }
    }

    /// Shows the letters as Shift is now, and the language.
    pub fn follow_shift<S: TextSink>(&mut self, typing: &mut Typing<S>) {
        if self.shift != (typing.shift_on(), typing.shift_lock()) || self.language != typing.dictionary.language().to_uppercase() {
            self.rebuild(typing);
        }
    }

    fn rebuild<S: TextSink>(&mut self, typing: &mut Typing<S>) {
        self.shift = (typing.shift_on(), typing.shift_lock());
        self.language = typing.dictionary.language().to_uppercase();
        let rows = self.rows();
        self.place(rows);
        self.publish_letters(typing);
    }

    fn rows(&self) -> Vec<Vec<Key>> {
        use Action::{Char, Control, Delete, Enter, Modifier, Shift, Space};
        let key = |label: &str, action, weight| Key { label: label.into(), action, weight, before: 0.0, area: Rect::default() };
        let page = |label: &str, page, weight| key(label, Action::Page(page), weight);
        let keys = |labels: &[&str]| labels.iter().map(|label| key(label, Char, 1.0)).collect::<Vec<_>>();
        let each = |labels: &str| labels.chars().map(|c| key(c.encode_utf8(&mut [0; 4]), Char, 1.0)).collect::<Vec<_>>();
        let letters = |labels: &str| if self.shift.0 { each(&labels.to_uppercase()) } else { each(labels) };
        let (delete, enter, emoji) = (key("⌫", Delete, 1.5), key("⏎", Enter, 1.5), page("☺︎", Page::Emoji, 0.9));
        let space = |weight| key(&self.space, Space, weight);
        let (dot, abc) = (key(".", Char, 1.0), page("ABC", Page::Letters, 1.5));
        let with_ends = |first: Key, middle: Vec<Key>| [vec![first], middle, vec![delete.clone()]].concat();
        // On every page, for driving the computer: menus and prompts need Escape, Tab, and the arrows, and shortcuts
        // need Ctrl, Alt, and Super.
        let control = |label: &str, name| key(label, Control(name), 1.0);
        let modifier = |label: &str, which| key(label, Modifier(which), 1.0);
        let (escape, tab) = (control("esc", "Escape"), control("tab", "Tab"));
        let (ctrl, alt, super_key) = (modifier("ctrl", CONTROL), modifier("alt", ALT), modifier("❖", SUPER));
        let (left, up, down, right) = (control("←", "Left"), control("↑", "Up"), control("↓", "Down"), control("→", "Right"));
        if self.page == Page::Numpad {
            // Squares, with the digits where the lock screen has them, so that fingers find a PIN without looking.
            // The other keys are beside them, which leaves the digits all of the height.
            let row = |before: [Key; 2], middle: &str, after: [Key; 2]| {
                let mut row = [&before[..], &each(middle), &after[..]].concat();
                row.iter_mut().for_each(|key| key.weight = 1.0);
                row
            };
            return vec![
                row([escape, abc], "123", [delete, up]),
                row([tab, page("123", Page::Numbers, 1.0)], "456", [dot, down]),
                row([ctrl, super_key], "789", [key(",", Char, 1.0), left]),
                row([alt, key("␣", Space, 1.0)], "*0#", [enter, right]),
            ];
        }
        let shift = |weight| key(if self.shift.1 { "⇪" } else { "⇧" }, Shift, weight);
        let numbers = |weight| page("123", Page::Numbers, weight);
        if self.page == Page::Letters && self.layout == Layout::Wide {
            let wide = |first: Vec<Key>, middle: &str, last: Vec<Key>| [first, letters(middle), last].concat();
            return vec![
                wide(vec![escape], "qwertyuiop", vec![key("⌫", Delete, 2.0)]),
                wide(vec![Key { weight: 1.5, ..tab }], "asdfghjkl", vec![key("⏎", Enter, 2.5)]),
                wide(vec![shift(2.0)], "zxcvbnm", [each(",."), vec![up], each("?")].concat()),
                vec![Key { weight: 1.2, ..ctrl }, super_key, Key { weight: 1.2, ..alt }, numbers(1.3), space(4.3), page("☺︎", Page::Emoji, 1.0), left, down, right],
            ];
        }
        if self.page == Page::Letters && self.layout == Layout::Split {
            let split = |sides: [Vec<Key>; 3]| {
                let [first, mut middle, mut last] = sides;
                (middle[0].before, last[0].before) = (SPACE_BETWEEN, SPACE_BETWEEN);
                [first, middle, last].concat()
            };
            return vec![
                split([[vec![escape], letters("qwert")].concat(), each("12345"), [letters("yuiop"), vec![key("⌫", Delete, 1.0)]].concat()]),
                split([[vec![tab], letters("asdfg")].concat(), each("67890"), [letters("hjkl"), vec![key("⏎", Enter, 2.0)]].concat()]),
                split([[vec![shift(1.0)], letters("zxcvb")].concat(), vec![ctrl, alt, up, super_key, page("☺︎", Page::Emoji, 1.0)], [letters("nm"), each(",.?"), vec![shift(1.0)]].concat()]),
                split([vec![numbers(1.5), space(4.5)], [each("-"), vec![left, down, right], each("/")].concat(), vec![space(5.0), key("'", Char, 1.0)]]),
            ];
        }
        let mut rows = vec![vec![escape, tab, ctrl, alt, super_key, left, up, down, right]];
        rows.extend(match self.page {
            Page::Letters => vec![
                letters("qwertyuiop"),
                letters("asdfghjkl"),
                with_ends(shift(1.5), letters("zxcvbnm")),
                vec![numbers(1.3), key(",", Char, 1.0), emoji, space(4.0), dot, key("⏎", Enter, 1.3)],
            ],
            Page::Numbers => vec![
                each("1234567890"),
                each("-/:;()$&@\""),
                with_ends(page("#+=", Page::Symbols, 1.5), each(".,?!'")),
                vec![abc, emoji, page("🔢", Page::Numpad, 1.0), key(&self.language, Action::Language, 1.0), space(2.4), dot, enter],
            ],
            Page::Symbols => vec![
                each("[]{}#%^*+="),
                each("_\\|~<>€£¥•"),
                with_ends(page("123", Page::Numbers, 1.5), each(".,?!'")),
                vec![abc, emoji, space(4.0), dot, enter],
            ],
            Page::Numpad => vec![],
            Page::Emoji => vec![keys(&EMOJI[..10]), keys(&EMOJI[10..20]), keys(&EMOJI[20..]), vec![abc, space(3.8), delete, dot, enter]],
        });
        if self.layout == Layout::Split {
            for row in &mut rows {
                // As wide as the halves of the letters; the space bar goes to the right thumb.
                let total: f64 = row.iter().map(|key| key.weight).sum();
                let mut so_far = 0.0;
                let middle = row.iter().position(|key| {
                    so_far += key.weight;
                    so_far > total / 2.0 + 0.01
                });
                row[middle.unwrap_or(0)].before = total * (SPLIT / (2.0 * HALF) - 1.0);
            }
        }
        rows
    }

    fn place(&mut self, rows: Vec<Vec<Key>>) {
        if self.keys.len() != rows.iter().map(Vec::len).sum() {
            self.cancel();
        }
        self.keys.clear();
        let gap = gap(self.size.0);
        let width = if self.layout == Layout::Phone { self.size.0.min(MOST_WIDTH) } else { self.size.0 };
        let (offset, height) = ((self.size.0 - width) / 2.0, self.size.1 - self.keys_top);
        if width <= 0.0 || height <= 0.0 {
            return self.cancel();
        }
        let phone = self.layout == Layout::Phone;
        let first = if self.page == Page::Numpad || (self.page == Page::Letters && !phone) { 1.0 } else { CONTROL_ROW };
        let row_height = (height - gap * (rows.len() as f64 + 1.0)) / (rows.len() as f64 - 1.0 + first);
        let pad = self.page == Page::Numpad;
        let row_height = if pad { row_height.min((width - gap * 2.0) / PAD.0 - gap) } else { row_height };
        let mut top = self.keys_top + gap;
        for (i, row) in rows.into_iter().enumerate() {
            let this_height = if i == 0 { row_height * first } else { row_height };
            let total: f64 = row.iter().map(|key| key.before + key.weight).sum();
            // The home row sits in a little, like a real keyboard's. The number pad's keys are as wide as they are high.
            let full = width - gap;
            let row_width = match self.page {
                Page::Letters if i == 2 && phone => full * 0.9,
                Page::Numpad => (row_height + gap) * total,
                _ => full,
            };
            let mut left = offset + gap + (full - row_width) / 2.0;
            for mut key in row {
                left += row_width * key.before / total;
                let key_width = row_width * key.weight / total - gap;
                key.area = rect(left, top, key_width, this_height);
                left += key_width + gap;
                self.keys.push(key);
            }
            top += this_height + gap;
        }
    }

    /// The letter on a key, lowercase
    fn letter(&self, index: Option<usize>) -> Option<char> {
        let key = self.keys.get(index?).filter(|key| self.page == Page::Letters && key.action == Action::Char)?;
        key.label.chars().next().map(|c| c.to_ascii_lowercase()).filter(char::is_ascii_lowercase)
    }

    fn letters(&self) -> impl Iterator<Item = (char, Rect)> {
        self.keys.iter().enumerate().filter_map(|(i, key)| Some((self.letter(Some(i))?, key.area)))
    }

    /// Tells the typing part where the letters are.
    fn publish_letters<S: TextSink>(&self, typing: &mut Typing<S>) {
        if self.page != Page::Letters || self.keys.is_empty() {
            return;
        }
        let mut letters = Geometry::default();
        for (letter, area) in self.letters() {
            letters.centre[usize::from(letter as u8 - b'a')] = Some((area.center().x as f32, area.center().y as f32));
        }
        let centre = |letter: u8| letters.centre[usize::from(letter - b'a')].unwrap_or_default();
        (letters.key_width, letters.key_height) = (centre(b'w').0 - centre(b'q').0, centre(b'a').1 - centre(b'q').1);
        typing.set_letter_geometry(letters);
    }

    fn key_at(&self, at: Point) -> Option<usize> {
        let outside = |area: Rect| (area.x - at.x).max(at.x - area.right()).max(0.0).hypot((area.y - at.y).max(at.y - area.bottom()).max(0.0));
        let distances = self.keys.iter().map(|key| outside(key.area)).enumerate();
        distances.min_by(|a, b| a.1.total_cmp(&b.1)).filter(|nearest| nearest.1 <= TOLERANCE).map(|nearest| nearest.0)
    }

    // ---- Gestures

    pub fn down<S: TextSink>(&mut self, finger: i32, at: Point, now: i64, typing: &mut Typing<S>) {
        if let Some(gesture) = &self.gesture {
            // Two-thumb typing: a second finger landing finishes a tap in progress, so no letter is lost. A glide or a
            // held key keeps the finger it started with.
            let simple = gesture.visited.len() <= 1 && gesture.accents.is_none() && gesture.cursor.is_none() && gesture.flick.is_none() && !gesture.repeated;
            if !simple || gesture.last.to(gesture.start) >= 20.0 {
                // This one is a tap of its own, so Enter works while Delete repeats.
                if let Some(key) = self.key_at(at) {
                    self.others.insert(finger, (key, at));
                }
                return;
            }
            let last = gesture.last;
            self.release(last, now, typing);
        }
        let pressed = self.key_at(at);
        let mut gesture = Gesture { finger, pressed, landed: pressed, start: at, last: at, since: now, points: vec![at], times: vec![now], ..Gesture::default() };
        if let Some(key) = pressed.map(|key| &self.keys[key]) {
            gesture.space_hold = (key.action == Action::Space).then_some(now + SPACE_HOLD);
            gesture.repeat = key.repeats().then_some(now + FIRST_REPEAT);
        }
        if let Some(letter) = self.letter(pressed) {
            gesture.visited.push(letter);
            gesture.long_press = Some(now + LONG_PRESS);
        }
        self.gesture = Some(gesture);
    }

    pub fn moved<S: TextSink>(&mut self, finger: i32, at: Point, now: i64, typing: &mut Typing<S>) {
        // Taken out while it changes, so that the keys can be looked at
        if let Some(mut gesture) = self.gesture.take_if(|gesture| gesture.finger == finger) {
            self.follow(&mut gesture, at, now, typing);
            self.gesture = Some(gesture);
        }
    }

    pub fn up<S: TextSink>(&mut self, finger: i32, at: Point, now: i64, typing: &mut Typing<S>) {
        if let Some((key, start)) = self.others.remove(&finger) {
            // Lifting off the key, like on any key, cancels it.
            if self.key_at(at) == Some(key) {
                self.fire(key, false, start, typing);
            }
        } else if self.gesture.as_ref().is_some_and(|gesture| gesture.finger == finger) {
            self.release(at, now, typing);
        }
    }

    /// Forgets all touches; they do nothing.
    pub fn cancel(&mut self) {
        self.gesture = None;
        self.others.clear();
    }

    /// Adds the letters between two points, looking every 8 points so that a fast finger doesn't skip any.
    fn cross(&self, visited: &mut Vec<char>, from: Point, to: Point) {
        let steps = ((from.to(to) / 8.0) as usize).max(1);
        for i in 1..=steps {
            let at = from + (to - from) * (i as f64 / steps as f64);
            let hit = self.key_at(at);
            if let Some(letter) = self.letter(hit).filter(|_| hit.is_some_and(|hit| self.keys[hit].area.contains(at)))
                && visited.last() != Some(&letter)
            {
                visited.push(letter);
            }
        }
    }

    fn follow<S: TextSink>(&self, gesture: &mut Gesture, at: Point, now: i64, typing: &mut Typing<S>) {
        let previous = std::mem::replace(&mut gesture.last, at);
        let landed = gesture.landed.map(|key| &self.keys[key]);
        let letter = self.letter(gesture.landed);
        // A glide from t down toward h starts exactly like the pull-down flick, so the finger is still followed while a
        // flick is pending. If it carries on past the middle of the row below, or sideways by half a key, the flick is
        // dropped and the gesture is a glide.
        if let (Some(_), Some(key)) = (gesture.flick, landed) {
            gesture.points.push(at);
            gesture.times.push(now);
            if at.y > key.area.bottom() + key.area.height * 0.5 || (at.x - gesture.start.x).abs() > key.area.width * 0.5 {
                (gesture.flick, gesture.pull, gesture.flick_cancelled) = (None, 0.0, true);
                gesture.visited.clear();
                self.cross(&mut gesture.visited, gesture.points[0], gesture.points[0]);
                for pair in gesture.points.windows(2) {
                    self.cross(&mut gesture.visited, pair[0], pair[1]);
                }
            }
            return;
        }

        // A quick pull straight down types the key's corner symbol.
        if let Some(symbol) = letter.and_then(secondary_of).filter(|_| gesture.accents.is_none() && !gesture.flick_cancelled && gesture.visited.len() <= 1) {
            let way = at - gesture.start;
            gesture.pull = if way.y > 0.0 && way.y > way.x.abs() * 1.5 { (way.y / 30.0).min(1.0) } else { 0.0 };
            if way.y > 30.0 && way.y > way.x.abs() * 2.5 && now - gesture.since < 350 {
                (gesture.flick, gesture.pull, gesture.long_press) = (Some(symbol), 1.0, None);
                return;
            }
        }

        if let (Some((accents, chosen)), Some(key)) = (&mut gesture.accents, landed) {
            let place = (at.x - self.accents_left(key.area, accents.len())) / key.area.width;
            *chosen = (place.max(0.0) as usize).min(accents.len() - 1);
            return;
        }

        if let Some(anchor) = &mut gesture.cursor {
            // Every 8 points sideways is a character; every 30 up or down a line.
            let (columns, lines) = (((at.x - anchor.x) / 8.0) as i32, ((at.y - anchor.y) / 30.0) as i32);
            if columns != 0 || lines != 0 {
                typing.move_cursor(columns, lines);
                *anchor = *anchor + point(f64::from(columns) * 8.0, f64::from(lines) * 30.0);
            }
            return;
        }

        gesture.points.push(at);
        gesture.times.push(now);
        if at.to(gesture.start) > 20.0 {
            (gesture.space_hold, gesture.long_press) = (None, None);
        }
        if letter.is_some() {
            self.cross(&mut gesture.visited, previous, at);
        }
        if let Some(hit) = self.key_at(at).filter(|hit| Some(*hit) != gesture.pressed) {
            gesture.pressed = Some(hit);
            if self.keys[hit].repeats() && letter.is_none() {
                gesture.repeated = false;
                gesture.repeat = Some(now + FIRST_REPEAT);
            } else {
                gesture.repeat = None;
            }
        }
    }

    fn release<S: TextSink>(&mut self, at: Point, now: i64, typing: &mut Typing<S>) {
        let Some(gesture) = self.gesture.take() else { return };
        if gesture.cursor.is_some() {
            return;
        }
        if let Some(symbol) = gesture.flick {
            return typing.type_character(symbol);
        }
        if let Some((accents, chosen)) = gesture.accents {
            let accent = accents[chosen];
            return if typing.shift_on() { typing.type_character(&accent.to_uppercase()) } else { typing.type_character(accent) };
        }
        let duration = now - gesture.since;
        // A quick swipe left off Delete removes the whole word.
        if gesture.landed.is_some_and(|key| self.keys[key].action == Action::Delete) && duration < 450 && gesture.start.x - at.x > 60.0 {
            return typing.delete_word();
        }
        let length: f64 = gesture.points.windows(2).map(|pair| pair[0].to(pair[1])).sum();
        let mut distinct = gesture.visited.clone();
        distinct.sort_unstable();
        distinct.dedup();
        // Two letters brushed quickly is a sloppy tap, not a glide.
        let sloppy = distinct.len() == 2 && length <= 90.0 && duration < 300;
        if self.page == Page::Letters && distinct.len() >= 2 && length > 50.0 && !sloppy {
            if let Some((word, others)) = self.match_swipe(&gesture, typing).split_first() {
                typing.note_swipe_path(gesture.points.iter().map(|at| (at.x as f32, at.y as f32)));
                typing.swipe_word(word, others);
            }
            return;
        }
        // A tap that starts on a letter types that letter, even when the finger rolls onto a neighbour as it lifts:
        // where it lands is what was aimed at.
        let rolled = self.letter(gesture.landed).is_some() && self.letter(gesture.pressed).is_some();
        if let Some(key) = if rolled { gesture.landed } else { gesture.pressed } {
            self.fire(key, gesture.repeated, gesture.start, typing);
        }
    }

    /// Does what the key does when it is tapped. `at` is where the finger landed, so that Space can tell which word the
    /// taps meant.
    fn fire<S: TextSink>(&mut self, index: usize, repeated: bool, at: Point, typing: &mut Typing<S>) {
        let Some(key) = self.keys.get(index).cloned() else { return };
        match key.action {
            Action::Shift => typing.toggle_shift(),
            Action::Page(page) => self.set_page(page, typing),
            Action::Char => {
                if self.letter(Some(index)).is_some() {
                    typing.note_tap(at.x, at.y);
                }
                typing.type_character(&key.label);
            }
            Action::Space => typing.space(),
            // What repeated already went out.
            Action::Delete | Action::Control(_) if repeated => {}
            Action::Delete => typing.backspace(),
            Action::Enter => typing.enter(),
            Action::Modifier(modifier) => typing.toggle_modifier(modifier),
            Action::Control(name) => typing.control_key(name),
            Action::Language => typing.cycle_language(),
        }
    }

    /// When tick() has something to do
    pub fn next_time(&self) -> Option<i64> {
        let gesture = self.gesture.as_ref()?;
        [gesture.long_press, gesture.space_hold, gesture.repeat].into_iter().flatten().min()
    }

    pub fn tick<S: TextSink>(&mut self, now: i64, typing: &mut Typing<S>) {
        let Some(mut gesture) = self.gesture.take() else { return };
        let letter = self.letter(gesture.landed);
        if gesture.long_press.take_if(|at| *at <= now).is_some() && gesture.visited.len() <= 1 {
            // Slide to an accent and lift.
            let accents = letter.map_or(&[][..], accents_of);
            gesture.accents = (!accents.is_empty()).then_some((accents, 0));
        }
        let pressed = gesture.pressed.map(|key| &self.keys[key]);
        if gesture.space_hold.take_if(|at| *at <= now).is_some() && pressed.is_some_and(|key| key.action == Action::Space) {
            // Slide to move the text cursor.
            gesture.cursor = Some(gesture.last);
        }
        if gesture.repeat.is_some_and(|at| at <= now) {
            gesture.repeat = pressed.filter(|key| key.repeats()).map(|key| {
                gesture.repeated = true;
                if let Action::Control(name) = key.action { typing.control_key(name) } else { typing.backspace() }
                now + NEXT_REPEAT
            });
        }
        self.gesture = Some(gesture);
    }

    /// The best word first; the others go to the strip.
    fn match_swipe<S: TextSink>(&self, gesture: &Gesture, typing: &Typing<S>) -> Vec<String> {
        let mut trace = Trace { points: gesture.points.clone(), times: gesture.times.clone(), ..Trace::default() };
        trace.centers = self.letters().map(|(letter, area)| (letter, area.center())).collect();
        // On a phone a key is narrower than it is tall; on a tablet it is much wider. Measuring in the smaller side
        // keeps the frequency bonuses from drowning out row changes.
        let mut sizes: Vec<f64> = self.letters().map(|(_, area)| area.width.min(area.height)).collect();
        sizes.sort_by(f64::total_cmp);
        trace.key_width = sizes.get(sizes.len() / 2).copied().unwrap_or(60.0);
        trace.previous_word = typing.previous_word().into();
        trace.context_words = typing.context_words().to_vec();
        trace.personal_words = typing.personal.all_words();
        trace.next_prob = typing.pair_prob_for(typing.previous_word());
        let words = match_shapes(&trace, &typing.dictionary, 3);
        log_swipe(&trace, &words);
        if !words.is_empty() {
            return words;
        }
        // The letters crossed, when the shape alone isn't convincing
        let crossed: String = gesture.visited.iter().collect();
        typing.dictionary.best_swipe_match(&crossed, &trace.personal_words).into_iter().collect()
    }

    // ---- What it looks like

    /// Sizes of letters are meant for keys that are 60 points tall, and follow the real height.
    fn letter_size(&self, size: f64) -> f64 {
        let height = self.keys.first().map_or(60.0, |key| key.area.height);
        (size * (height / 60.0).clamp(0.7, 1.2)).round()
    }

    fn accents_left(&self, key: Rect, count: usize) -> f64 {
        let total = key.width * count as f64;
        (key.center().x - total / 2.0).clamp(0.0, (self.size.0 - total).max(0.0))
    }

    /// The keys, then what is above them
    pub fn parts<S: TextSink>(&self, palette: &Palette, radius: f64, typing: &Typing<S>) -> Vec<Part> {
        let radius = radius.min(6.0);
        let mut parts: Vec<Part> = (0..self.keys.len()).map(|index| self.key_part(index, palette, radius, typing)).collect();
        if let Some(gesture) = &self.gesture {
            parts.extend(trail(gesture, palette.accent));
            parts.extend(self.popup(gesture, palette, radius, typing));
        }
        parts
    }

    fn key_part<S: TextSink>(&self, index: usize, palette: &Palette, radius: f64, typing: &Typing<S>) -> Part {
        let key = &self.keys[index];
        let area = key.area;
        let gesture = self.gesture.as_ref().filter(|gesture| gesture.pressed == Some(index));
        let moves_cursor = gesture.is_some_and(|gesture| gesture.cursor.is_some());
        let pressed = (gesture.is_some() && !moves_cursor) || self.others.values().any(|other| other.0 == index);
        let pull = gesture.map_or(0.0, |gesture| gesture.pull);
        let plain = matches!(key.action, Action::Char | Action::Space);
        // A modifier that waits for the next key lights up like Shift does.
        let lit = match key.action {
            Action::Shift => typing.shift_on(),
            Action::Modifier(modifier) => typing.modifiers() & modifier != 0,
            _ => false,
        };
        let accent = palette.accent;
        let (top, bottom, text) = match (lit, pressed) {
            (true, true) => (accent, accent.darker(1.25), palette.accent_text),
            (true, false) => (accent.lighter(1.12), accent.darker(1.08), palette.accent_text),
            (_, true) => (palette.pressed_top, palette.pressed_bottom, palette.label),
            _ if plain => (palette.key_top, palette.key_bottom, palette.label),
            _ => (palette.action_top, palette.action_bottom, palette.label),
        };
        // A darker edge under each key gives it depth; a pressed key sinks.
        let lower = |by: f64| rect(area.x, area.y + by, area.width, area.height);
        let face = lower(if pressed { 1.5 + 4.0 * pull } else { 0.0 });
        let mut shapes = vec![Shape::solid(lower(2.0), radius, palette.key_edge), Shape::Box { area: face, radius, top, bottom, only_top: false }];
        if palette.gloss != Color::NONE && !pressed {
            shapes.push(Shape::solid(rect(face.x + radius / 2.0, face.y, face.width - radius, 1.0), 0.0, palette.gloss));
        }

        let size = match key.action {
            Action::Char if self.page == Page::Emoji => 26.0,
            _ if key.label.encode_utf16().count() > 2 => 15.0,
            Action::Page(_) | Action::Language => 20.0,
            _ => 22.0,
        };
        let size = self.letter_size(size);
        let write = |text: &str, area, size, color| Text { bold: !plain, ..Text::new(text, area, size, color) };
        let symbol = self.letter(Some(index)).and_then(secondary_of);
        match symbol {
            _ if moves_cursor => shapes.push(Shape::Text(write("◂  ▸", face, size, accent))),
            // The symbol in the corner slides into the middle.
            Some(symbol) if pressed && pull > 0.0 => {
                let (corner, center) = (point(face.right() - 10.0, face.y + 12.0), face.center());
                let at = corner + (center - corner) * pull;
                let leaving = rect(face.x, face.y + area.height * 0.65 * pull, face.width, face.height);
                shapes.push(Shape::Text(write(&key.label, leaving, size, text.alpha(1.0 - pull))));
                shapes.push(Shape::Text(write(symbol, rect(at.x - 20.0, at.y - 16.0, 40.0, 32.0), self.letter_size(11.0 + 11.0 * pull), palette.hint.mix(text, pull))));
            }
            symbol => {
                shapes.push(Shape::Text(write(&key.label, face, size, text)));
                if let Some(symbol) = symbol {
                    let corner = rect(face.x, face.y + 4.0, face.width - 6.0, face.height);
                    shapes.push(Shape::Text(Text { align: Align::TopRight, ..Text::new(symbol, corner, self.letter_size(11.0), palette.hint) }));
                }
            }
        }
        Part { area: rect(area.x, area.y, area.width, area.height + 5.5), shapes }
    }

    fn popup<S: TextSink>(&self, gesture: &Gesture, palette: &Palette, radius: f64, typing: &Typing<S>) -> Option<Part> {
        let key = &self.keys[gesture.pressed?];
        if gesture.cursor.is_some() || gesture.visited.len() > 1 {
            return None;
        }
        if let Some((accents, chosen)) = gesture.accents {
            // A row of accents above the key; the one under the finger lights up.
            let area = self.keys[gesture.landed?].area;
            let row = rect(self.accents_left(area, accents.len()), (area.y - area.height - 8.0).max(2.0), area.width * accents.len() as f64, area.height);
            let shadow = Color::BLACK.alpha(90.0 / 255.0);
            let mut shapes = vec![Shape::solid(rect(row.x, row.y + 3.0, row.width, row.height), radius, shadow), Shape::solid(row, radius, palette.pressed_top)];
            for (i, accent) in accents.iter().enumerate() {
                let cell = rect(row.x + i as f64 * area.width, row.y, area.width, row.height);
                if i == chosen {
                    shapes.push(Shape::solid(cell.inset(3.0, 3.0), radius, palette.accent));
                }
                let accent = if typing.shift_on() { accent.to_uppercase() } else { accent.to_string() };
                shapes.push(Shape::Text(Text::new(accent, cell, self.letter_size(24.0), if i == chosen { palette.accent_text } else { palette.label })));
            }
            return Some(Part { area: rect(row.x, row.y, row.width, row.height + 3.0), shapes });
        }

        // The iPhone-style bubble: wider than the key, rising above it, joined to it by a neck
        let area = key.area;
        let label = gesture.flick.unwrap_or(&key.label);
        let width = (area.width * 1.4).max(area.width + 16.0);
        let x = (area.center().x - width / 2.0).clamp(2.0, (self.size.0 - width - 2.0).max(2.0));
        let y = (area.y - area.height * 1.15 + 4.0).max(2.0);
        let bubble = rect(x, y, width, (area.y + 4.0 - y).max(area.height * 0.8));
        let emoji = self.page == Page::Emoji && key.action == Action::Char;
        let size = if emoji { 34.0 } else if label.encode_utf16().count() > 2 { 18.0 } else { 32.0 };
        let color = if gesture.flick.is_some() { palette.accent } else { palette.label };
        let shapes = vec![
            Shape::Popup { bubble, key: area, radius, top: palette.pressed_top, bottom: palette.pressed_bottom },
            Shape::Text(Text::new(label, bubble, self.letter_size(size), color)),
        ];
        let around = bubble.with(area);
        Some(Part { area: rect(around.x, around.y, around.width, around.height + 3.0), shapes })
    }
}

/// The line that a glide leaves; its last stretch is brighter.
fn trail(gesture: &Gesture, accent: Color) -> Option<Part> {
    if gesture.points.len() < 2 || gesture.visited.len() < 2 {
        return None;
    }
    let bounds = gesture.points.iter().map(|at| rect(at.x, at.y, 0.0, 0.0)).reduce(Rect::with)?;
    let end = gesture.points[gesture.points.len().saturating_sub(BRIGHT_POINTS)..].to_vec();
    let shapes = vec![
        Shape::Line { points: gesture.points.clone(), width: 5.0, color: accent.alpha(0.45) },
        Shape::Line { points: end, width: 6.0, color: accent },
    ];
    Some(Part { area: bounds.inset(-4.0, -4.0), shapes })
}

/// Opt-in glide log, for turning real misses into tests: only when ~/.local/state/keyboardpop/swipes.jsonl already
/// exists (touch it to start, delete it to stop). One line of JSON per glide: the touch points with times, the centers
/// of the letters, and the words that were found. Nothing else is recorded, and nothing leaves the machine.
fn log_swipe(trace: &Trace, words: &[String]) {
    let path = user_folder("XDG_STATE_HOME", ".local/state").join("keyboardpop/swipes.jsonl");
    let Ok(mut file) = OpenOptions::new().append(true).open(path) else { return };
    let tenth = |number: f64| Json::Number((number * 10.0).round() / 10.0);
    let points = trace.points.iter().zip(&trace.times).map(|(at, time)| Json::List(vec![tenth(at.x), tenth(at.y), Json::Number(*time as f64)]));
    let centers = trace.centers.iter().map(|(letter, at)| (letter.to_string(), Json::List(vec![at.x.into(), at.y.into()])));
    let line = object([
        ("time", Json::Text(timestamp())),
        ("points", Json::List(points.collect())),
        ("centers", Json::Object(centers.collect())),
        ("keyWidth", trace.key_width.into()),
        ("previous", trace.previous_word.as_str().into()),
        ("picked", Json::List(words.iter().map(|word| word.as_str().into()).collect())),
    ]);
    let _ = writeln!(file, "{line}");
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
