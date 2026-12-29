//! Everything in the keyboard's window: the handle to drag it by, the strip with suggestions and buttons, and the keys.
//! It never takes the keyboard focus, so everything here is touched.

use crate::draw::{Part, Shape, Text};
use crate::geometry::{Point, Rect, point, rect};
use crate::language::{Language, SPACE};
use crate::theme::Theme;
use crate::typing::{TextSink, Typing};
use crate::view::{Page, View, number_pad_height};
use std::collections::BTreeMap;

const STRIP: f64 = 44.0;
const HANDLE: f64 = 36.0;
/// How long the status shows
const STATUS_TIME: i64 = 7000;

/// Docked, the keyboard spans the screen; floating it is a smaller card, and micro a much smaller one, mainly for
/// gliding.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Size {
    Docked,
    Floating,
    Micro,
}

impl Size {
    pub fn name(self) -> &'static str {
        match self {
            Size::Docked => "docked",
            Size::Floating => "floating",
            Size::Micro => "micro",
        }
    }

    fn next(self) -> Self {
        match self {
            Size::Docked => Size::Floating,
            Size::Floating => Size::Micro,
            Size::Micro => Size::Docked,
        }
    }

    fn handle(self) -> f64 {
        if self == Size::Docked { 0.0 } else { HANDLE }
    }

    /// Width and height on a screen of this size. Docked it stays compact so that the space above it still fits apps
    /// with a tall minimum height (Grok Bot won't go under 562; on a screen of 864 this leaves 565 for windows).
    /// With the number pad even the smallest one is as tall as the floating one: a PIN is typed without looking.
    pub fn on(self, screen: (f64, f64), number_pad: bool) -> (f64, f64) {
        let (width, part) = match self {
            Size::Docked => (screen.0, 0.94),
            Size::Floating => ((screen.0 - 24.0).min(700.0), 1.015),
            Size::Micro => ((screen.0 - 24.0).min(420.0), if number_pad { 1.015 } else { 0.6 }),
        };
        let keys = (screen.1 * 0.25).clamp(170.0, 260.0) * part;
        let keys = if number_pad && self == Size::Micro { keys.min(number_pad_height(width)) } else { keys };
        (width, self.handle() + STRIP + keys.round())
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
        self.view.set_size(width, height, size.handle() + STRIP, typing);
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
    fn buttons(&self, mirrored: bool) -> Vec<(Target, Rect)> {
        let edge = if self.size == Size::Docked { 0.0 } else { 1.0 };
        let (top, width) = (self.size.handle() + edge, self.width - 2.0 * edge);
        let info = if self.status.text.is_empty() { 0.0 } else { 48.0 };
        let words = (width - 64.0 - info - 52.0 - 64.0) / 3.0;
        let mut left = 0.0;
        let mut buttons = Vec::new();
        for (target, wide) in [
            (Target::Language, 64.0),
            (Target::Suggestion(0), words),
            (Target::Suggestion(1), words),
            (Target::Suggestion(2), words),
            (Target::Info, info),
            (Target::Size, 52.0),
            (Target::Hide, 64.0),
        ] {
            let x = if mirrored { width - left - wide } else { left };
            buttons.push((target, rect(edge + x, top, wide, STRIP)));
            left += wide;
        }
        buttons.retain(|button| button.1.width > 0.0);
        buttons
    }

    fn target<S: TextSink>(&self, at: Point, mirrored: bool, typing: &Typing<S>) -> Option<Target> {
        if at.y >= self.size.handle() + STRIP {
            return Some(Target::Keys);
        }
        if at.y < self.size.handle() {
            return Some(Target::Handle);
        }
        let target = self.buttons(mirrored).into_iter().find(|button| button.1.contains(at))?.0;
        match target {
            Target::Suggestion(index) if self.status.visible || typing.suggestions()[index].is_empty() => None,
            target => Some(target),
        }
    }

    pub fn down<S: TextSink>(&mut self, finger: i32, at: Point, now: i64, mirrored: bool, typing: &mut Typing<S>) -> Option<Request> {
        let target = self.target(at, mirrored, typing)?;
        // The handle is for one finger.
        if target == Target::Handle && self.touches.values().any(|touch| touch.0 == target) {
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
            _ => {}
        }
        None
    }

    pub fn up<S: TextSink>(&mut self, finger: i32, at: Point, now: i64, mirrored: bool, typing: &mut Typing<S>) -> Option<Request> {
        let (target, _) = self.touches.remove(&finger)?;
        match target {
            Target::Keys => {
                // Whoever types needs the suggestions, which are in the same place.
                self.status.visible &= self.status.error;
                self.view.up(finger, at, now, typing);
            }
            Target::Handle => return Some(Request::DragEnd),
            // Lifting somewhere else does nothing.
            _ if self.target(at, mirrored, typing) != Some(target) => {}
            Target::Language => {
                typing.cycle_language();
                self.view.follow_shift(typing);
                return Some(Request::Language);
            }
            Target::Suggestion(index) => typing.pick_suggestion(index),
            Target::Info if self.status.visible => self.status.visible = false,
            Target::Info => self.show_status(now),
            Target::Size => return Some(Request::Resize(self.size.next())),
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

    /// The solid part of the window, if it has square corners
    pub fn is_solid(&self) -> bool {
        self.size == Size::Docked
    }

    pub fn parts<S: TextSink>(&self, theme: &Theme, language: &Language, typing: &Typing<S>) -> Vec<Part> {
        let palette = &theme.palette;
        let window = rect(0.0, 0.0, self.width, self.height);
        let floating = self.size != Size::Docked;
        let radius = if floating { theme.radius.max(12.0) } else { 0.0 };
        let holds = |target| self.touches.values().any(|touch| touch.0 == target);
        let buttons = self.buttons(language.right_to_left());

        // Floating: a rounded card, with an edge so that it reads over any window
        let mut card = vec![Shape::solid(window, radius, palette.background)];
        let strip = rect(buttons[0].1.x.min(buttons[buttons.len() - 1].1.x), buttons[0].1.y, 0.0, STRIP);
        let strip = rect(strip.x, strip.y, self.width - 2.0 * strip.x, STRIP);
        if floating {
            card.push(Shape::Box { area: rect(1.0, 1.0, self.width - 2.0, HANDLE), radius: radius - 1.0, top: palette.strip, bottom: palette.strip, only_top: true });
            card.push(Shape::Frame { area: window, radius, width: 1.0, color: palette.divider });
        }
        card.push(Shape::solid(strip, 0.0, palette.strip));
        let mut parts = vec![Part { area: window, shapes: card }];
        if floating {
            let area = rect(self.width / 2.0 - 28.0, 1.0 + HANDLE / 2.0 - 2.5, 56.0, 5.0);
            parts.push(Part { area, shapes: vec![Shape::solid(area, 2.5, if holds(Target::Handle) { palette.accent } else { palette.hint })] });
        }

        let mut words: Option<Rect> = None;
        for (target, area) in buttons {
            let mut shapes = Vec::new();
            if holds(target) {
                shapes.push(Shape::solid(area, 0.0, palette.pressed_bottom));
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
                            shapes.push(Shape::solid(rect(area.x, center.y - STRIP / 4.0, 1.0, STRIP / 2.0), 0.0, palette.divider));
                        }
                        let first = index == 1;
                        let text = Text::new(&typing.suggestions()[index], area.inset(8.0, 0.0), 18.0, if first { palette.accent } else { palette.label });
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
                        Size::Docked => (boxed(5.0, 5.0, 12.0, 7.0), 1.5),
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
                Target::Keys | Target::Handle => {}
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
    fn has_the_sizes_it_always_had() {
        let landscape = (1280.0, 853.0);
        assert_eq!(Size::Docked.on(landscape, false), (1280.0, 44.0 + 200.0));
        assert_eq!(Size::Floating.on(landscape, false), (700.0, 36.0 + 44.0 + 216.0));
        assert_eq!(Size::Micro.on(landscape, false), (420.0, 36.0 + 44.0 + 128.0));
        assert_eq!(Size::Micro.on(landscape, true), (420.0, 36.0 + 44.0 + 216.0));
        assert_eq!(Size::Micro.on((853.0, 1280.0), true), (420.0, 36.0 + 44.0 + 239.0));
        assert_eq!(Size::Docked.on((853.0, 1280.0), false), (853.0, 44.0 + 244.0));
        assert_eq!(Size::Floating.on((400.0, 300.0), false), (376.0, 80.0 + 173.0));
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
        panel.resize(Size::Docked, 1280.0, 244.0, typing);
        panel.set_status("hello", false, 0);
        // The status is where the suggestions are; the info button puts it away.
        assert_eq!(panel.down(0, point(400.0, 20.0), 0, false, typing), None);
        assert!(panel.touches.is_empty());
        assert_eq!(tap(&mut panel, point(1280.0 - 64.0 - 52.0 - 20.0, 20.0), 0, typing), None);
        assert!(!panel.status.visible);
        assert_eq!(tap(&mut panel, point(1270.0, 20.0), 0, typing), Some(Request::Hide));
        assert_eq!(tap(&mut panel, point(1200.0, 20.0), 0, typing), Some(Request::Resize(Size::Floating)));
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
        panel.resize(Size::Floating, 700.0, 296.0, &mut kb.typing);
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
}
