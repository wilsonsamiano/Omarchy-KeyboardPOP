//! Notices finger touches on the touchscreen, so the keyboard can pop up when a text field is tapped but stay away
//! when it is clicked with the mouse. Wayland doesn't tell one program about touches on another's windows, so this
//! reads the touchscreen itself; the packaged udev rule lets the logged-in user read touchscreens (and only
//! touchscreens). Without that access, `available()` is false.
//!
//! It also notices the signs of a hardware keyboard being used, so the on-screen one can get out of the way: a finger
//! on a touchpad (the rule covers touchpads too) and a keyboard being attached. Attaching is seen from udev's
//! database, which needs no access to the keyboard.
//!
//! Touchscreens often disappear and come back across suspend, so /dev/input is watched and the devices are opened
//! again when it changes.

use crate::geometry::{Point, point};
use crate::system::{FolderWatch, ask_device, debug};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A tap is shorter than this and slides less than this part of the screen.
const TAP: Duration = Duration::from_millis(450);
const SLOP: f64 = 0.03;
/// Device files come and go in bursts, and get their permissions a moment after they appear.
const SETTLE: Duration = Duration::from_millis(1500);

/// Points are fractions of the panel's width and height, before any rotation of the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    Down,
    /// Where that finger landed, just after `Down`
    Landed(Point),
    Moved,
    /// A finger went down and came up quickly without sliding: a tap, not a scroll, swipe, or long press. This is
    /// where it landed.
    Tapped(Point),
    Touchpad,
    KeyboardAttached,
}

struct Device {
    file: File,
    path: PathBuf,
    touchpad: bool,
    /// How far the axes go; None when the device doesn't say
    range: Option<(f64, f64)>,
    finger: Finger,
}

/// The touch that is going on, in the units of the device
#[derive(Default)]
struct Finger {
    at: (i32, i32),
    /// None until the report is complete: the position can come after the news that it is down.
    start: Option<(i32, i32)>,
    down: Option<Instant>,
    slid: bool,
}

#[derive(PartialEq)]
enum Kind {
    Touchscreen,
    Touchpad,
}

const ABS_MT_POSITION_X: usize = 0x35;

/// Both report the positions of several fingers. A touchscreen maps onto the screen; a touchpad moves a pointer.
fn kind_of(device: &File) -> Option<Kind> {
    // EVIOCGPROP(8) and EVIOCGBIT(EV_ABS, 8)
    let properties: u64 = ask_device(device, 0x8008_4509, 0)?;
    let axes: u64 = ask_device(device, 0x8008_4523, 0)?;
    match (axes >> ABS_MT_POSITION_X & 1, properties & 2, properties & 1) {
        (1, 2, _) => Some(Kind::Touchscreen),
        (1, 0, 1) => Some(Kind::Touchpad),
        _ => None,
    }
}

fn range_of(device: &File) -> Option<(f64, f64)> {
    // EVIOCGABS: value, minimum, maximum, fuzz, flat, resolution
    let range = |axis: u64| ask_device(device, 0x8018_4540 + axis, [0_i32; 6]).map(|info| f64::from(info[2] - info[1])).filter(|range| *range > 0.0);
    Some((range(0)?, range(1)?))
}

/// The keyboard port inside a laptop is there whether or not anything is plugged in, so only USB and Bluetooth count.
fn is_attached_keyboard(udev: &str) -> bool {
    let has = |wanted| udev.lines().any(|line| line == wanted);
    has("E:ID_INPUT_KEYBOARD=1") && (has("E:ID_BUS=usb") || has("E:ID_BUS=bluetooth"))
}

fn is_touchscreen(udev: &str) -> bool {
    udev.lines().any(|line| line == "E:ID_INPUT_TOUCHSCREEN=1")
}

/// The files of all input devices
fn event_files() -> Vec<PathBuf> {
    let files = fs::read_dir("/dev/input").into_iter().flatten().flatten().map(|entry| entry.path());
    files.filter(|path| path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("event"))).collect()
}

fn udev_entry(device: &Path) -> Option<String> {
    let number = fs::metadata(device).ok()?.rdev();
    let (major, minor) = ((number >> 8 & 0xfff) | (number >> 32 & !0xfff), (number & 0xff) | (number >> 12 & !0xff));
    fs::read_to_string(format!("/run/udev/data/c{major}:{minor}")).ok()
}

pub struct TouchWatcher {
    devices: Vec<Device>,
    keyboards: Option<Vec<PathBuf>>,
    pub changes: Option<FolderWatch>,
    /// When to look for devices again
    pub scan_at: Option<Instant>,
    /// Where the last touch was, after the finger lifted
    pub last: Point,
}

impl TouchWatcher {
    pub fn new() -> Self {
        let mut watcher = Self { devices: Vec::new(), keyboards: None, changes: FolderWatch::new(c"/dev/input"), scan_at: None, last: Point::default() };
        watcher.scan();
        watcher
    }

    /// At least one touchscreen could be opened.
    pub fn available(&self) -> bool {
        self.devices.iter().any(|device| !device.touchpad)
    }

    /// There is a touchscreen, but it can't be read, so nobody knows whether a field was tapped or clicked. A PC
    /// without a touchscreen is different: there nothing can be tapped.
    pub fn is_blind(&self) -> bool {
        !self.available() && event_files().iter().any(|path| udev_entry(path).is_some_and(|entry| is_touchscreen(&entry)))
    }

    pub fn files(&self) -> impl Iterator<Item = &File> {
        self.devices.iter().map(|device| &device.file)
    }

    /// Something in /dev/input changed.
    pub fn changed(&mut self) {
        if let Some(changes) = &mut self.changes {
            changes.empty();
        }
        self.scan_at = Some(Instant::now() + SETTLE);
    }

    /// Looks for touchscreens again if none were open (e.g. the udev rule was installed after KeyboardPOP started).
    pub fn scan_if_needed(&mut self) {
        if self.devices.is_empty() {
            self.scan();
        }
    }

    /// Opens what is new. True when a hardware keyboard was attached since the last time.
    pub fn scan(&mut self) -> bool {
        self.scan_at = None;
        let paths = event_files();
        self.devices.retain(|device| paths.contains(&device.path));
        for path in &paths {
            if self.devices.iter().any(|device| device.path == *path) {
                continue;
            }
            // 0o4000: without waiting
            let Ok(file) = OpenOptions::new().read(true).custom_flags(0o4000).open(path) else { continue };
            let Some(kind) = kind_of(&file) else { continue };
            let touchpad = kind == Kind::Touchpad;
            if debug() {
                eprintln!("keyboardpop: watching {} {}", if touchpad { "touchpad" } else { "touchscreen" }, path.display());
            }
            self.devices.push(Device { range: range_of(&file), file, path: path.clone(), touchpad, finger: Finger::default() });
        }
        let keyboards: Vec<PathBuf> = paths.into_iter().filter(|path| udev_entry(path).is_some_and(|entry| is_attached_keyboard(&entry))).collect();
        let before = self.keyboards.replace(keyboards);
        before.is_some_and(|before| self.keyboards.iter().flatten().any(|keyboard| !before.contains(keyboard)))
    }

    /// Everything that the devices have reported
    pub fn read(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        let (last, scan_at) = (&mut self.last, &mut self.scan_at);
        self.devices.retain_mut(|device| {
            let mut bytes = [0; 24 * 64];
            loop {
                match device.file.read(&mut bytes) {
                    Ok(size @ 1..) => device.take(&bytes[..size], last, &mut events),
                    Err(error) if error.kind() == ErrorKind::WouldBlock => return true,
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    _ => {
                        // The device went away (e.g. on suspend); it is opened again when it comes back.
                        *scan_at = Some(Instant::now() + SETTLE);
                        return false;
                    }
                }
            }
        });
        events
    }

    /// A finger is on the touchscreen.
    pub fn touched(&self) -> bool {
        self.devices.iter().any(|device| !device.touchpad && device.finger.down.is_some())
    }

    /// Where a finger is on the touchscreen right now. Unlike the positions that the desktop reports, this doesn't
    /// depend on where the keyboard's window is, so a drag that moves the window can follow the finger exactly.
    pub fn finger(&self) -> Option<Point> {
        let down = self.devices.iter().find(|device| !device.touchpad && device.finger.down.is_some() && device.range.is_some())?;
        down.part(down.finger.at)
    }
}

impl Device {
    fn part(&self, at: (i32, i32)) -> Option<Point> {
        self.range.map(|(width, height)| point(f64::from(at.0) / width, f64::from(at.1) / height))
    }

    /// Reports of 24 bytes: the time (16), what kind (2), which one (2), and its value (4)
    fn take(&mut self, bytes: &[u8], last: &mut Point, events: &mut Vec<Event>) {
        for report in bytes.chunks_exact(24) {
            let (kind, code) = (u16::from_ne_bytes([report[16], report[17]]), u16::from_ne_bytes([report[18], report[19]]));
            let value = i32::from_ne_bytes([report[20], report[21], report[22], report[23]]);
            match (kind, code, value) {
                (3, 0, x) => self.finger.at.0 = x,
                (3, 1, y) => self.finger.at.1 = y,
                (1, 0x14a, 1) if self.touchpad => events.push(Event::Touchpad),
                (1, 0x14a, 1) => {
                    self.finger = Finger { at: self.finger.at, start: None, down: Some(Instant::now()), slid: false };
                    events.push(Event::Down);
                }
                (1, 0x14a, 0) if !self.touchpad => {
                    let quick = self.finger.down.take().is_some_and(|since| since.elapsed() <= TAP);
                    *last = self.part(self.finger.at).unwrap_or(*last);
                    if let Some(start) = self.finger.start.filter(|_| quick && !self.finger.slid).and_then(|start| self.part(start)) {
                        events.push(Event::Tapped(start));
                    }
                }
                (0, 0, _) if self.finger.down.is_some() => {
                    self.tap_or_slide(events);
                    events.push(Event::Moved);
                }
                _ => {}
            }
        }
    }

    /// Takes where a touch starts, and notes when it slides far enough that it is no longer a tap.
    fn tap_or_slide(&mut self, events: &mut Vec<Event>) {
        let at = self.finger.at;
        let start = *self.finger.start.get_or_insert_with(|| {
            events.extend(self.range.map(|(width, height)| Event::Landed(point(f64::from(at.0) / width, f64::from(at.1) / height))));
            at
        });
        if let (Some(at), Some(start)) = (self.part(at), self.part(start)) {
            self.finger.slid |= (at.x - start.x).abs() > SLOP || (at.y - start.y).abs() > SLOP;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reports(device: &mut Device, reports: &[(u16, u16, i32)]) -> Vec<Event> {
        let bytes: Vec<u8> = reports.iter().flat_map(|(kind, code, value)| [&[0; 16][..], &kind.to_ne_bytes(), &code.to_ne_bytes(), &value.to_ne_bytes()].concat()).collect();
        let (mut last, mut events) = (Point::default(), Vec::new());
        device.take(&bytes, &mut last, &mut events);
        events
    }

    #[test]
    fn tells_taps_from_slides() {
        let file = File::open("/dev/null").unwrap();
        let mut device = Device { file, path: PathBuf::new(), touchpad: false, range: Some((1000.0, 500.0)), finger: Finger::default() };
        // The position comes after the news that the finger is down.
        let down = [(1, 0x14a, 1), (3, 0, 100), (3, 1, 250), (0, 0, 0)];
        assert_eq!(reports(&mut device, &down), [Event::Down, Event::Landed(point(0.1, 0.5)), Event::Moved]);
        assert_eq!(reports(&mut device, &[(3, 0, 120), (0, 0, 0), (1, 0x14a, 0), (0, 0, 0)]), [Event::Moved, Event::Tapped(point(0.1, 0.5))]);
        // One that slides, even if it comes back
        reports(&mut device, &down);
        assert_eq!(reports(&mut device, &[(3, 1, 300), (0, 0, 0), (3, 1, 250), (0, 0, 0), (1, 0x14a, 0)]), [Event::Moved, Event::Moved]);
        // One that takes long
        reports(&mut device, &down);
        device.finger.down = Instant::now().checked_sub(TAP * 2);
        assert_eq!(reports(&mut device, &[(1, 0x14a, 0)]), []);
        device.touchpad = true;
        assert_eq!(reports(&mut device, &down), [Event::Touchpad]);
    }

    #[test]
    fn knows_touchscreens() {
        assert!(is_touchscreen("I:12\nE:ID_INPUT=1\nE:ID_INPUT_TOUCHSCREEN=1\n"));
        assert!(!is_touchscreen("E:ID_INPUT=1\nE:ID_INPUT_TOUCHPAD=1\nE:ID_INPUT_MOUSE=1\n"));
        assert!(!is_touchscreen("E:ID_INPUT_KEYBOARD=1\nE:ID_BUS=i8042\n"));
    }

    #[test]
    fn knows_attached_keyboards() {
        assert!(is_attached_keyboard("I:12\nE:ID_INPUT_KEYBOARD=1\nE:ID_BUS=usb\n"));
        assert!(is_attached_keyboard("E:ID_BUS=bluetooth\nE:ID_INPUT_KEYBOARD=1\n"));
        assert!(!is_attached_keyboard("E:ID_INPUT_KEYBOARD=1\nE:ID_BUS=i8042\n"));
        assert!(!is_attached_keyboard("E:ID_INPUT_MOUSE=1\nE:ID_BUS=usb\n"));
    }
}
