//! Decides whether a tap landed on a text field.
//!
//! A focused field stays focused while the rest of its window is tapped, so "a field has focus and the screen
//! was tapped" says nothing about where the finger was. Apps do say it, though: when a field is tapped they
//! enable or commit their text input again as the finger lifts, which is how they ask for a keyboard. Taps on
//! blank space, buttons and lists send nothing.
//!
//! A window or menu that opens because of a tap may focus a field of its own. Nobody tapped that field, so a
//! focus change after the finger lifted rules the tap out. (Tapping a field in another window moves the focus
//! when the finger goes down, before the tap.)
//!
//! Some apps commit the old field again while such a window is still opening, before the focus moves. A field
//! that is really tapped also answers as the finger goes down, so an answer without that is worth holding for
//! longer (see `answered_press`).
//!
//! Times are milliseconds on any one steady clock.

use crate::geometry::{Point, point};

/// How long after the finger lifts an app may take to answer. A field getting focus can be slow the first time.
/// One that already has it answers at once; a later message is an app moving on to a field in a window that it is
/// still opening.
const FOCUS_ANSWER: i64 = 400;
const ANSWER: i64 = 100;
/// The app's answer and the tap come over different connections, so the answer can be read slightly ahead of the tap.
const EARLY: i64 = 15;

#[derive(Default)]
pub struct TapGate {
    tap: Option<i64>,
    signal: Option<i64>,
    down: bool,
    answered_press: bool,
}

impl TapGate {
    pub fn touch_down(&mut self) {
        (self.tap, self.down, self.answered_press) = (None, true, false);
    }

    /// The field answered between the finger going down and lifting.
    pub fn answered_press(&self) -> bool {
        self.answered_press
    }

    /// This and the next two say whether the keyboard should open.
    pub fn tapped(&mut self, now: i64) -> bool {
        (self.tap, self.down) = (Some(now), false);
        self.signal.is_some_and(|signal| now - signal <= EARLY)
    }

    pub fn field_focused(&mut self, now: i64) -> bool {
        self.answered(now, FOCUS_ANSWER)
    }

    pub fn field_signal(&mut self, now: i64) -> bool {
        self.answered(now, ANSWER)
    }

    /// The keyboard focus went to another window.
    pub fn focus_moved(&mut self) {
        self.tap = None;
    }

    pub fn field_gone(&mut self) {
        self.signal = None;
    }

    fn answered(&mut self, now: i64, limit: i64) -> bool {
        self.signal = Some(now);
        self.answered_press |= self.down;
        self.tap.is_some_and(|tap| now - tap <= limit)
    }
}

/// How long after a field lost the focus it is looked at whether another one has it, and how long one may take
const NEXT_FIELD: i64 = 60;
const NO_FIELD: i64 = 200;

#[derive(Debug, PartialEq)]
pub enum Next {
    Stay,
    Hide,
}

/// Decides what an open keyboard does when its field loses the focus. Going from one field to the next, such as from
/// a name to the password, an app gives up the first one as the finger goes down. Hiding right then would move the
/// window away under the finger, so the tap would miss. The keyboard waits a moment, and for the finger, and stays when
/// another field of the same window has the focus.
#[derive(Default)]
pub struct FieldChange {
    left: Option<i64>,
    pub look_at: Option<i64>,
    /// The focus last went to another window.
    moved: Option<i64>,
}

impl FieldChange {
    pub fn field_gone(&mut self, now: i64) {
        (self.left, self.look_at) = (Some(now), Some(now + NEXT_FIELD));
    }

    pub fn focus_moved(&mut self, now: i64) {
        self.moved = Some(now);
    }

    /// It was decided in another way: a field was tapped, or the keyboard was shown or put away. True when it was open.
    pub fn settled(&mut self) -> bool {
        self.look_at = None;
        self.left.take().is_some()
    }

    pub fn look(&mut self, now: i64, field_active: bool, finger_down: bool) -> Option<Next> {
        self.look_at.filter(|at| *at <= now)?;
        let left = self.left?;
        // The two come over different connections, so the news of the window can be a little ahead.
        let other_window = self.moved.is_some_and(|moved| moved >= left - NEXT_FIELD);
        let next = if field_active && !other_window {
            Next::Stay
        } else if finger_down || now - left < NO_FIELD {
            self.look_at = Some(now + NEXT_FIELD);
            return None;
        } else {
            Next::Hide
        };
        self.settled();
        Some(next)
    }
}

/// The screen's rotation as quarter turns, from what autorotate writes: 0-3 (Hyprland), or "normal", "90", "180",
/// "270" (Wayfire)
pub fn quarter_turns(text: &str) -> u32 {
    let value: u32 = text.trim().parse().unwrap_or(0);
    (if value >= 90 { value / 90 } else { value }) & 3
}

/// A point on the touch panel to where that is on the rotated screen, both as fractions of width and height
pub fn turned(at: Point, turns: u32) -> Point {
    match turns & 3 {
        1 => point(1.0 - at.y, at.x),
        2 => point(1.0 - at.x, 1.0 - at.y),
        3 => point(at.y, 1.0 - at.x),
        _ => at,
    }
}

/// The same for how far a finger moved
pub fn turned_way(way: Point, turns: u32) -> Point {
    turned(way, turns) - turned(point(0.0, 0.0), turns)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_taps_on_fields_open_the_keyboard() {
        let mut gate = TapGate::default();
        // A field gets focus because it was tapped: down, up, then the app's answer.
        gate.touch_down();
        assert!(!gate.tapped(1000));
        assert!(gate.field_focused(1300));
        // The rest of the window is tapped: no answer.
        gate.touch_down();
        assert!(!gate.tapped(5000));
        assert!(!gate.field_signal(5101), "too late to be about the tap");
        // The field that has focus is tapped again.
        gate.touch_down();
        assert!(!gate.field_signal(9000));
        assert!(gate.answered_press());
        assert!(!gate.tapped(9080));
        assert!(gate.field_signal(9100));
        // The answer is read just before the tap.
        gate.touch_down();
        assert!(!gate.field_signal(12_000));
        assert!(gate.tapped(12_010));
        gate.field_gone();
        gate.touch_down();
        assert!(!gate.tapped(12_020));
        // Clicked with the mouse: no tap at all.
        let mut gate = TapGate::default();
        assert!(!gate.field_focused(1000) && !gate.field_signal(1010));
    }

    #[test]
    fn fields_focused_by_a_new_window_stay_quiet() {
        let mut gate = TapGate::default();
        gate.touch_down();
        assert!(!gate.tapped(1000));
        gate.focus_moved();
        assert!(!gate.field_focused(1050));
        // The tap moves the focus itself as the finger goes down.
        gate.touch_down();
        gate.focus_moved();
        assert!(!gate.field_focused(2000));
        assert!(!gate.tapped(2060));
        assert!(gate.field_signal(2070) && gate.answered_press());
        // The old field is committed again while a window opens: it did not answer the press.
        gate.touch_down();
        assert!(!gate.tapped(3000));
        assert!(gate.field_signal(3020) && !gate.answered_press());
    }

    #[test]
    fn stays_open_from_one_field_to_the_next() {
        // Another field of the window takes over.
        let mut change = FieldChange::default();
        change.focus_moved(100);
        change.field_gone(1000);
        assert_eq!(change.look(1010, true, true), None, "too early");
        assert_eq!(change.look(1060, true, true), Some(Next::Stay));
        assert_eq!((change.look_at, change.settled()), (None, false));
        // None does: it goes, but not under a finger.
        change.field_gone(2000);
        assert_eq!(change.look(2060, false, false), None);
        assert_eq!(change.look(2200, false, true), None);
        assert_eq!(change.look(2260, false, false), Some(Next::Hide));
        // A field of another window: only a tap on it keeps the keyboard, whichever news comes first.
        for moved in [2990, 3010] {
            change.field_gone(3000);
            change.focus_moved(moved);
            assert_eq!(change.look(3060, true, false), None);
            assert_eq!(change.look(3200, true, false), Some(Next::Hide));
        }
        change.field_gone(4000);
        assert!(change.settled() && change.look(4300, false, false).is_none());
    }

    #[test]
    fn follows_the_rotation() {
        assert_eq!(["0", "1", "3\n", "normal\n", "90", "180", "270", ""].map(quarter_turns), [0, 1, 3, 0, 1, 2, 3, 0]);
        let corner = point(0.1, 0.2);
        let near = |a: Point, b: Point| a.to(b) < 1e-9;
        for (turns, to, way) in [(0, (0.1, 0.2), (0.1, 0.2)), (1, (0.8, 0.1), (-0.2, 0.1)), (2, (0.9, 0.8), (-0.1, -0.2)), (3, (0.2, 0.9), (0.2, -0.1))] {
            assert!(near(turned(corner, turns), point(to.0, to.1)));
            assert!(near(turned_way(corner, turns), point(way.0, way.1)));
        }
    }
}
