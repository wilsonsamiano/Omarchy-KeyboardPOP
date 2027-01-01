//! Everything in the keyboard's window: the strip with suggestions and buttons, by which a card is dragged, and the keys.
//! It never takes the keyboard focus, so everything here is touched.

use crate::draw::{Part, Shape, Text};
use crate::geometry::{Point, Rect, point, rect};
use crate::language::{Language, SPACE};
use crate::theme::{Palette, Theme};
use crate::typing::{TextSink, Typing};
use crate::view::{Layout, Page, View, number_pad_height};
use std::collections::BTreeMap;

/// A finger that goes this far on the strip of a card (about 6 mm) drags the card. Before that it is a tap: a fingertip
/// slips a few millimeters while it taps a word, and with 12 points the card moved instead of typing it.
const DRAG: f64 = 32.0;
/// From this width on there is room for a layout like that of a real keyboard, and for a split one.
const WIDE: f64 = 1000.0;
/// How long the status shows
const STATUS_TIME: i64 = 7000;

/// Docked, the keyboard spans the screen, and split it has a half for each thumb there; floating it is a smaller card, and micro a much smaller one, mainly for
/// gliding.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Size {
    Docked,
    Split,
    Floating,
    Micro,
}

impl Size {
    pub fn name(self) -> &'static str {
        match self {
            Size::Docked => "docked",
            Size::Split => "split",
            Size::Floating => "floating",
            Size::Micro => "micro",
        }
    }

    /// The one that the button leads to. An upright screen is too narrow for a split keyboard.
    fn next(self, wide: bool) -> Self {
        match self {
            Size::Docked if wide => Size::Split,
            Size::Docked | Size::Split => Size::Floating,
            Size::Floating => Size::Micro,
            Size::Micro => Size::Docked,
        }
    }

    /// A card that can be dragged around
    pub fn floats(self) -> bool {
        matches!(self, Size::Floating | Size::Micro)
    }

    /// How high the strip is
    fn strip(self) -> f64 {
        match self {
            Size::Docked | Size::Split => 40.0,
            Size::Floating => 44.0,
            Size::Micro => 46.0,
        }
    }

    fn layout(self, width: f64) -> Layout {
        match self {
            Size::Docked if width >= WIDE => Layout::Wide,
            Size::Split if width >= WIDE => Layout::Split,
            _ => Layout::Phone,
        }
    }

    /// Width and height on a screen of this size. Docked it stays compact so that the space above it still fits apps
    /// with a tall minimum height (Grok Bot won't go under 562; on a screen of 853 this leaves 578 for windows).
    /// With the number pad even the smallest one is as tall as the floating one: a PIN is typed without looking.
    pub fn on(self, screen: (f64, f64), number_pad: bool) -> (f64, f64) {
        let (width, part) = match self {
            Size::Docked | Size::Split => (screen.0, 1.1),
            Size::Floating => ((screen.0 - 24.0).min(700.0), 1.185),
            Size::Micro => ((screen.0 - 24.0).min(420.0), if number_pad { 1.185 } else { 0.76 }),
        };
        let keys = (screen.1 * 0.25).clamp(170.0, 260.0) * part;
        let keys = if number_pad && self == Size::Micro { keys.min(number_pad_height(width)) } else { keys };
        (width, self.strip() + keys.round())
    }
}

/// The empty space beside a word, on both sides together
const WORD_EDGES: f64 = 14.0;

/// About how wide a word is in the largest letters of the strip
fn letters_width(word: &str) -> f64 {
    let width = |c: char| match c {
        'i' | 'j' | 'l' | 'I' | '\'' | '.' | ',' | '!' => 5.0,
        'f' | 'r' | 't' | ' ' => 7.0,
        'm' | 'w' | 'M' | 'W' => 16.0,
        c if c.is_uppercase() => 13.0,
        _ => 10.5,
    };
    word.chars().map(width).sum::<f64>().max(1.0)
}

fn word_width(word: &str) -> f64 {
    if word.is_empty() { 0.0 } else { letters_width(word) + WORD_EDGES }
}

/// How wide the places of the three words are: the same, so that they stay where they are, unless one needs more. Then
/// it gets what the others can spare.
fn shares(needed: [f64; 3], width: f64) -> [f64; 3] {
    let all: f64 = needed.iter().sum();
    if needed.iter().all(|needed| *needed <= width / 3.0) {
        [width / 3.0; 3]
    } else if all <= width {
        needed.map(|needed| needed + (width - all) / 3.0)
    } else {
        needed.map(|needed| needed / all * width)
    }
}

/// What a touch is on
#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    Keys,
    Handle,
    Language,
    Suggestion(usize),
    Info,
    Size,
    Hide,
}

/// What the window has to do
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Request {
    Hide,
    Resize(Size),
    /// The language is another one.
    Language,
    /// The handle: where the finger or mouse landed on it, how far it is from there, and that it let go
    DragStart,
    DragBy(Point),
    DragEnd,
}

#[derive(Default)]
struct Status {
    text: String,
    error: bool,
    /// Shown until then; an error stays.
    until: Option<i64>,
    visible: bool,
}

pub struct Panel {
    pub view: View,
    pub size: Size,
    width: f64,
    height: f64,
    status: Status,
    /// Fingers (-1 is the mouse), with where they landed
    touches: BTreeMap<i32, (Target, Point)>,
}

impl Panel {
    pub fn new(size: Size) -> Self {
        Self { view: View::new(), size, width: 0.0, height: 0.0, status: Status::default(), touches: BTreeMap::new() }
    }

    pub fn resize<S: TextSink>(&mut self, size: Size, width: f64, height: f64, typing: &mut Typing<S>) {
        if size != self.size {
            self.cancel();
        }
        (self.size, self.width, self.height) = (size, width, height);
        self.view.set_layout(size.layout(width), typing);
        self.view.set_size(width, height, size.strip(), typing);
    }

    /// Each field opens on the page that suits it: the number pad for passwords, PINs, and numbers, letters otherwise.
    pub fn open_field<S: TextSink>(&mut self, typing: &mut Typing<S>, now: i64) {
        typing.reset();
        self.view.set_page(if typing.sink.wants_numbers() { Page::Numpad } else { Page::Letters }, typing);
        self.view.follow_shift(typing);
        self.show_status(now);
    }

    fn show_status(&mut self, now: i64) {
        self.status.visible = !self.status.text.is_empty();
        self.status.until = Some(now + STATUS_TIME);
    }

    /// How KeyboardPOP is typing, or what's wrong: shows for a moment, and again from the info button.
    pub fn set_status(&mut self, text: &str, error: bool, now: i64) {
        if text != self.status.text {
            (self.status.text, self.status.error) = (text.into(), error);
            self.show_status(now);
        }
    }

    // ---- Touches

    /// Where the buttons of the strip are, from left to right; mirrored in languages that are written from right to
    /// left. The keys are not, since QWERTY reads the same everywhere.
    fn buttons<S: TextSink>(&self, mirrored: bool, typing: &Typing<S>) -> Vec<(Target, Rect)> {
        let floats = self.size.floats();
        let edge = if floats { 1.0 } else { 0.0 };
        let width = self.width - 2.0 * edge;
        let info = if self.status.text.is_empty() { 0.0 } else { 44.0 };
        // A card is moved by its strip, and has the language among the numbers instead: the room is for the words.
        let (handle, language, size, hide) = match self.size {
            Size::Docked | Size::Split => (0.0, 64.0, 56.0, 64.0),
            Size::Floating => (36.0, 0.0, 48.0, 52.0),
            Size::Micro => (24.0, 0.0, 38.0, 42.0),
        };
        let words = shares(typing.suggestions().each_ref().map(|word| word_width(word)), width - handle - language - info - size - hide);
        let mut left = 0.0;
        let mut buttons = Vec::new();
        for (target, wide) in [
            (Target::Handle, handle),
            (Target::Language, language),
            (Target::Suggestion(0), words[0]),
            (Target::Suggestion(1), words[1]),
            (Target::Suggestion(2), words[2]),
            (Target::Info, info),
            (Target::Size, size),
            (Target::Hide, hide),
        ] {
            let x = if mirrored { width - left - wide } else { left };
            buttons.push((target, rect(edge + x, edge, wide, self.size.strip() - edge)));
            left += wide;
        }
        buttons.retain(|button| button.1.width > 0.0);
        buttons
    }

    fn target<S: TextSink>(&self, at: Point, mirrored: bool, typing: &Typing<S>) -> Option<Target> {
        if at.y >= self.size.strip() {
            return Some(Target::Keys);
        }
        let otherwise = self.size.floats().then_some(Target::Handle);
        match self.buttons(mirrored, typing).into_iter().find(|button| button.1.contains(at)).map(|button| button.0) {
            Some(Target::Suggestion(index)) if self.status.visible || typing.suggestions()[index].is_empty() => otherwise,
            None => otherwise,
            target => target,
        }
    }

    fn dragged(&self) -> bool {
        self.touches.values().any(|touch| touch.0 == Target::Handle)
    }

    pub fn down<S: TextSink>(&mut self, finger: i32, at: Point, now: i64, mirrored: bool, typing: &mut Typing<S>) -> Option<Request> {
        let target = self.target(at, mirrored, typing)?;
        // The handle is for one finger.
        if target == Target::Handle && self.dragged() {
            return None;
        }
        self.touches.insert(finger, (target, at));
        match target {
            Target::Keys => self.view.down(finger, at, now, typing),
            Target::Handle => return Some(Request::DragStart),
            _ => {}
        }
        None
    }

    pub fn moved<S: TextSink>(&mut self, finger: i32, at: Point, now: i64, typing: &mut Typing<S>) -> Option<Request> {
        match self.touches.get(&finger)? {
            (Target::Keys, _) => self.view.moved(finger, at, now, typing),
            (Target::Handle, start) => return Some(Request::DragBy(at - *start)),
            (_, start) if self.size.floats() && at.to(*start) > DRAG && !self.dragged() => {
                self.touches.insert(finger, (Target::Handle, at));
                return Some(Request::DragStart);
            }
            _ => {}
        }
        None
    }

    pub fn up<S: TextSink>(&mut self, finger: i32, at: Point, now: i64, mirrored: bool, typing: &mut Typing<S>) -> Option<Request> {
        let (target, start) = self.touches.remove(&finger)?;
        let slipped = matches!(target, Target::Suggestion(_)) && at.to(start) <= DRAG;
        match target {
            Target::Keys => {
                // Whoever types needs the suggestions, which are in the same place.
                self.status.visible &= self.status.error;
                let language = typing.dictionary.language();
                self.view.up(finger, at, now, typing);
                if typing.dictionary.language() != language {
                    self.view.follow_shift(typing);
                    return Some(Request::Language);
                }
            }
            Target::Handle => return Some(Request::DragEnd),
            // Lifting somewhere else does nothing, unless the finger only slipped off a word.
            _ if !slipped && self.target(at, mirrored, typing) != Some(target) => {}
            Target::Language => {
                typing.cycle_language();
                self.view.follow_shift(typing);
                return Some(Request::Language);
            }
            Target::Suggestion(index) => typing.pick_suggestion(index),
            Target::Info if self.status.visible => self.status.visible = false,
            Target::Info => self.show_status(now),
            Target::Size => return Some(Request::Resize(self.size.next(self.width >= WIDE))),
            Target::Hide => return Some(Request::Hide),
        }
        self.view.follow_shift(typing);
        None
    }

    /// Forgets all touches; they do nothing.
    pub fn cancel(&mut self) {
        self.touches.clear();
        self.view.cancel();
    }

    /// When tick() has something to do
    pub fn next_time(&self) -> Option<i64> {
        [self.view.next_time(), self.status.until].into_iter().flatten().min()
    }

    pub fn tick<S: TextSink>(&mut self, now: i64, typing: &mut Typing<S>) {
        if self.status.until.take_if(|until| *until <= now).is_some() {
            self.status.visible = self.status.error;
        }
        self.view.tick(now, typing);
        self.view.follow_shift(typing);
    }

    // ---- What it looks like

    /// Nothing behind the window can be seen. A theme with a see-through keyboard has glass in every size.
    pub fn is_solid(&self, palette: &Palette) -> bool {
        !self.size.floats() && palette.background.0[3] >= 1.0
    }

    pub fn parts<S: TextSink>(&self, theme: &Theme, language: &Language, typing: &Typing<S>) -> Vec<Part> {
        let palette = &theme.palette;
        let window = rect(0.0, 0.0, self.width, self.height);
        let floating = self.size.floats();
        let radius = if floating { theme.radius.max(10.0) } else { 0.0 };
        let holds = |target| self.touches.values().any(|touch| touch.0 == target);
        let buttons = self.buttons(language.right_to_left(), typing);

        // Floating: a rounded card, with an edge so that it reads over any window
        let mut card = vec![Shape::solid(window, radius, palette.background)];
        let strip = self.size.strip();
        if floating {
            let area = rect(1.0, 1.0, self.width - 2.0, strip - 1.0);
            card.push(Shape::Box { area, radius: radius - 1.0, top: palette.strip, bottom: palette.strip, only_top: true });
            card.push(Shape::Frame { area: window, radius, width: 1.0, color: palette.divider });
        } else {
            card.push(Shape::solid(rect(0.0, 0.0, self.width, strip), 0.0, palette.strip));
        }
        let mut parts = vec![Part { area: window, shapes: card }];
        // The same size for all three, and only as small as the longest needs
        let small = self.size == Size::Micro;
        let fits = |(target, area): &(Target, Rect)| if let Target::Suggestion(index) = target { (area.width - WORD_EDGES) / letters_width(&typing.suggestions()[*index]) } else { 1.0 };
        let letters = (if small { 17.0 } else { 18.0 } * buttons.iter().map(fits).fold(1.0, f64::min)).max(14.0).round();

        let mut words: Option<Rect> = None;
        for (target, area) in buttons {
            let mut shapes = Vec::new();
            if holds(target) && target != Target::Handle {
                shapes.push(Shape::solid(area.inset(3.0, 4.0), 5.0, palette.pressed_bottom));
            }
            let center = area.center();
            let boxed = |x: f64, y: f64, width: f64, height: f64| rect(center.x - 11.0 + x, center.y - 9.0 + y, width, height);
            match target {
                Target::Language => {
                    let text = Text::new(typing.dictionary.language().to_uppercase(), area, 15.0, palette.label);
                    shapes.push(Shape::Text(Text { bold: true, ..text }));
                }
                Target::Suggestion(index) => {
                    words = Some(words.map_or(area, |words| words.with(area)));
                    if !self.status.visible {
                        if index > 0 {
                            shapes.push(Shape::solid(rect(area.x, center.y - strip / 4.0, 1.0, strip / 2.0), 0.0, palette.divider));
                        }
                        let first = index == 1;
                        let text = Text::new(&typing.suggestions()[index], area.inset(WORD_EDGES / 2.0, 0.0), letters, if first { palette.accent } else { palette.label });
                        shapes.push(Shape::Text(Text { bold: first, lines: 1, ..text }));
                    }
                }
                Target::Info => {
                    let color = if self.status.error { palette.error } else { palette.hint };
                    let circle = rect(center.x - 11.0, center.y - 11.0, 22.0, 22.0);
                    shapes.push(Shape::Frame { area: circle, radius: 11.0, width: 1.5, color });
                    shapes.push(Shape::Text(Text { bold: true, italic: true, ..Text::new("i", circle, 14.0, color) }));
                }
                // The icon shows where it goes next: a card lifted off the bottom, a smaller card, or a bar along it.
                Target::Size => {
                    shapes.push(Shape::Frame { area: boxed(0.0, 0.0, 22.0, 18.0), radius: 3.0, width: 1.5, color: palette.label });
                    let (inner, radius) = match self.size {
                        Size::Docked if self.width >= WIDE => {
                            shapes.push(Shape::solid(boxed(3.0, 9.0, 6.0, 6.0), 1.0, palette.label));
                            (boxed(13.0, 9.0, 6.0, 6.0), 1.0)
                        }
                        Size::Docked | Size::Split => (boxed(5.0, 5.0, 12.0, 7.0), 1.5),
                        Size::Floating => (boxed(8.0, 7.0, 7.0, 4.0), 1.0),
                        Size::Micro => (boxed(3.0, 11.0, 16.0, 4.0), 1.0),
                    };
                    shapes.push(Shape::solid(inner, radius, palette.label));
                }
                // An arrow that points down: put the keyboard away.
                Target::Hide => {
                    let points = [(-7.5, -3.2), (0.0, 3.2), (7.5, -3.2)].map(|(x, y)| center + point(x, y));
                    shapes.push(Shape::Line { points: points.to_vec(), width: 2.5, color: palette.label });
                }
                // Six dots: here it can be held.
                Target::Handle => {
                    let color = if holds(target) { palette.accent } else { palette.hint };
                    for (x, y) in [(-6.0, -8.0), (2.0, -8.0), (-6.0, -2.0), (2.0, -2.0), (-6.0, 4.0), (2.0, 4.0)] {
                        shapes.push(Shape::solid(rect(center.x + x, center.y + y, 4.0, 4.0), 2.0, color));
                    }
                }
                Target::Keys => {}
            }
            parts.push(Part { area, shapes });
        }
        if let Some(words) = words.filter(|_| self.status.visible) {
            let color = if self.status.error { palette.error } else { palette.hint };
            let text = Text { lines: 2, ..Text::new(language.say(&self.status.text), words.inset(8.0, 0.0), 14.0, color) };
            parts.push(Part { area: words, shapes: vec![Shape::Text(text)] });
        }
        parts.extend(self.view.parts(palette, theme.radius, typing));
        parts
    }

    pub fn follow_language<S: TextSink>(&mut self, language: &Language, typing: &mut Typing<S>) {
        self.view.set_space_label(language.say(SPACE), typing);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::typing::tests::Keyboard;

    #[test]
    fn leaves_room_for_apps() {
        let landscape = (1280.0, 853.0);
        assert_eq!(Size::Docked.on(landscape, false), (1280.0, 40.0 + 235.0));
        assert_eq!(Size::Split.on(landscape, false), Size::Docked.on(landscape, true));
        // As large as with the separate handle that they had before; the keys got its place.
        assert_eq!(Size::Floating.on(landscape, false), (700.0, 44.0 + 253.0));
        assert_eq!(Size::Micro.on(landscape, false), (420.0, 46.0 + 162.0));
        assert_eq!(Size::Micro.on(landscape, true), (420.0, 46.0 + 239.0));
        assert_eq!(Size::Docked.on((853.0, 1280.0), false), (853.0, 40.0 + 286.0));
        assert_eq!(Size::Floating.on((400.0, 300.0), false), (376.0, 44.0 + 201.0));
    }

    fn tap(panel: &mut Panel, at: Point, now: i64, typing: &mut Typing<crate::typing::tests::Field>) -> Option<Request> {
        assert_eq!(panel.down(0, at, now, false, typing), None);
        panel.up(0, at, now + 50, false, typing)
    }

    #[test]
    fn buttons_do_what_they_say() {
        let mut kb = Keyboard::new();
        let typing = &mut kb.typing;
        let mut panel = Panel::new(Size::Docked);
        panel.resize(Size::Docked, 1280.0, 275.0, typing);
        panel.set_status("hello", false, 0);
        // The status is where the suggestions are; the info button puts it away.
        assert_eq!(panel.down(0, point(400.0, 20.0), 0, false, typing), None);
        assert!(panel.touches.is_empty());
        assert_eq!(tap(&mut panel, point(1280.0 - 64.0 - 56.0 - 20.0, 20.0), 0, typing), None);
        assert!(!panel.status.visible);
        assert_eq!(tap(&mut panel, point(1270.0, 20.0), 0, typing), Some(Request::Hide));
        assert_eq!(tap(&mut panel, point(1200.0, 20.0), 0, typing), Some(Request::Resize(Size::Split)));
        assert_eq!(tap(&mut panel, point(10.0, 20.0), 0, typing), Some(Request::Language));
        assert_eq!(typing.dictionary.language(), "tl");
        typing.set_language("en");
        for letter in ["h", "e", "l"] {
            typing.type_character(letter);
        }
        let second = typing.suggestions()[1].clone();
        assert!(!second.is_empty());
        tap(&mut panel, point(640.0 - 82.0, 20.0), 0, typing);
        assert_eq!(typing.sink.text.trim_end().to_lowercase(), second.to_lowercase());
        // Mirrored
        assert_eq!(panel.target(point(10.0, 20.0), true, typing), Some(Target::Hide));
        // Lifting somewhere else does nothing.
        panel.down(0, point(1270.0, 20.0), 0, false, typing);
        assert_eq!(panel.up(0, point(1200.0, 20.0), 0, false, typing), None);
    }

    #[test]
    fn the_status_shows_for_a_moment() {
        let mut kb = Keyboard::new();
        let mut panel = Panel::new(Size::Docked);
        panel.set_status("works", false, 1000);
        assert_eq!((panel.status.visible, panel.next_time()), (true, Some(8000)));
        panel.tick(8000, &mut kb.typing);
        assert_eq!((panel.status.visible, panel.next_time()), (false, None));
        panel.set_status("broken", true, 9000);
        panel.tick(20_000, &mut kb.typing);
        assert!(panel.status.visible, "an error stays");
    }

    #[test]
    fn password_fields_open_on_the_number_pad() {
        let mut kb = Keyboard::new();
        let mut panel = Panel::new(Size::Floating);
        panel.resize(Size::Floating, 700.0, 297.0, &mut kb.typing);
        kb.typing.sink.secret = true;
        panel.open_field(&mut kb.typing, 0);
        assert_eq!(panel.view.page, Page::Numpad);
        kb.typing.sink.secret = false;
        panel.open_field(&mut kb.typing, 0);
        assert_eq!(panel.view.page, Page::Letters);
        assert_eq!(panel.down(3, point(300.0, 10.0), 0, false, &mut kb.typing), Some(Request::DragStart));
        assert_eq!(panel.moved(3, point(290.0, 15.0), 0, &mut kb.typing), Some(Request::DragBy(point(-10.0, 5.0))));
        assert_eq!(panel.up(3, point(290.0, 15.0), 0, false, &mut kb.typing), Some(Request::DragEnd));
    }

    #[test]
    fn a_card_is_dragged_by_its_strip_and_words_are_still_tapped() {
        let mut kb = Keyboard::new();
        let typing = &mut kb.typing;
        let mut panel = Panel::new(Size::Micro);
        panel.resize(Size::Micro, 420.0, 208.0, typing);
        for letter in ["h", "e", "l"] {
            typing.type_character(letter);
        }
        let at = panel.buttons(false, typing).into_iter().find(|button| button.0 == Target::Suggestion(1)).unwrap().1.center();
        assert_eq!(panel.down(0, at, 0, false, typing), None);
        assert_eq!(panel.moved(0, at + point(5.0, 0.0), 0, typing), None, "a finger is never quite still");
        assert_eq!(panel.moved(0, at + point(40.0, 0.0), 0, typing), Some(Request::DragStart));
        assert_eq!(panel.moved(0, at + point(45.0, 0.0), 0, typing), Some(Request::DragBy(point(5.0, 0.0))));
        assert_eq!(panel.up(0, at, 0, false, typing), Some(Request::DragEnd));
        assert_eq!(typing.sink.text.to_lowercase(), "hel", "no word was picked");
        // A fingertip slips while it taps, also down onto the keys.
        assert_eq!(panel.down(0, at, 0, false, typing), None);
        assert_eq!(panel.moved(0, at + point(8.0, 26.0), 0, typing), None);
        assert_eq!(panel.up(0, at + point(8.0, 26.0), 0, false, typing), None);
        assert!(typing.sink.text.len() > 3);
    }

    #[test]
    fn long_words_get_the_room_of_short_ones() {
        assert_eq!(shares([50.0, 90.0, 20.0], 300.0), [100.0; 3]);
        let [a, b, c] = shares([word_width("I"), word_width("congratulations"), word_width("the")], 314.0);
        assert!(b >= word_width("congratulations") && a > 30.0 && (a + b + c - 314.0).abs() < 0.01);
        assert!((shares([200.0, 200.0, 200.0], 300.0).iter().sum::<f64>() - 300.0).abs() < 0.01);
        assert_eq!(shares([0.0, 200.0, 0.0], 300.0)[1], 200.0 + 100.0 / 3.0);
    }
}
