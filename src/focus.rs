//! On Wayfire: tells when the keyboard focus goes to another window, and whether a tap was on the window that has
//! it. (On Hyprland, `hyprland` does it.)

use crate::geometry::{Point, Rect, rect};
use crate::json::Json;
use crate::system::runtime_dir;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::{env, fs, io};

#[derive(Debug, PartialEq)]
pub enum Event {
    Moved,
    ActiveWindowTapped,
}

pub struct FocusWatcher {
    socket: UnixStream,
    received: Vec<u8>,
    focused: Option<f64>,
    tap: Point,
    /// The program of the window with the focus
    pub process: Option<u32>,
}

fn socket_path() -> Option<PathBuf> {
    if let Some(path) = env::var_os("WAYFIRE_SOCKET").filter(|path| !path.is_empty()) {
        return Some(path.into());
    }
    let start = format!("wayfire-{}-", env::var("WAYLAND_DISPLAY").ok().filter(|name| !name.is_empty())?);
    let files = fs::read_dir(runtime_dir()).ok()?.flatten().map(|entry| entry.path());
    files.into_iter().find(|path| path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(&start) && name.to_string_lossy().ends_with(".socket")))
}

fn area(of: Option<&Json>) -> Rect {
    let number = |name| of.and_then(|of| of.number(name)).unwrap_or(0.0);
    rect(number("x"), number("y"), number("width"), number("height"))
}

/// The point is in the window with the focus, and not on something above it.
fn on_active_window(views: &[Json], at: Point) -> bool {
    let mut inside = false;
    for view in views.iter().filter(|view| view.flag("mapped", false)) {
        match view.text("layer") {
            "workspace" if view.flag("activated", false) && !view.flag("minimized", false) => inside = area(view.get("base-geometry")).contains(at),
            "workspace" | "background" | "bottom" => {}
            _ if area(view.get("bbox")).contains(at) => return false,
            _ => {}
        }
    }
    inside
}

impl FocusWatcher {
    pub fn new() -> Option<Self> {
        let socket = UnixStream::connect(socket_path()?).ok()?;
        let mut watcher = Self { socket, received: Vec::new(), focused: None, tap: Point::default(), process: None };
        watcher.send(r#"{"method":"window-rules/events/watch","data":{"events":["view-focused"]}}"#).ok()?;
        watcher.send(r#"{"method":"window-rules/get-focused-view","data":{}}"#).ok()?;
        watcher.socket.set_nonblocking(true).ok()?;
        Some(watcher)
    }

    /// Messages are a little-endian 32-bit length followed by that much JSON.
    fn send(&mut self, request: &str) -> io::Result<()> {
        self.socket.write_all(&[&(request.len() as u32).to_le_bytes(), request.as_bytes()].concat())
    }

    /// `ActiveWindowTapped` follows if this is where the active window is.
    pub fn check_tap(&mut self, at: Point) {
        self.tap = at;
        // A failure shows when reading.
        let _ = self.send(r#"{"method":"window-rules/list-views","data":{}}"#);
    }

    /// What has arrived; None when Wayfire is gone
    pub fn read(&mut self) -> Option<Vec<Event>> {
        let mut chunk = [0; 16384];
        loop {
            match self.socket.read(&mut chunk) {
                Ok(0) => return None,
                Ok(size) => self.received.extend(&chunk[..size]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return None,
            }
        }
        let mut events = Vec::new();
        while let Some(size) = self.received.first_chunk().map(|size| u32::from_le_bytes(*size) as usize) {
            let Some(message) = self.received.get(4..4 + size) else { break };
            let message = Json::parse(&String::from_utf8_lossy(message));
            self.received.drain(..4 + size);
            events.extend(message.and_then(|message| self.event(&message)));
        }
        Some(events)
    }

    fn event(&mut self, message: &Json) -> Option<Event> {
        // Only the window list is an array.
        if let Json::List(views) = message {
            return on_active_window(views, self.tap).then_some(Event::ActiveWindowTapped);
        }
        let process = |view: Option<&Json>| view.and_then(|view| view.number("pid")).filter(|process| *process > 0.0).map(|process| process as u32);
        if let Some(view) = message.get("info") {
            self.process = process(Some(view));
        }
        if message.text("event") != "view-focused" {
            return None;
        }
        self.process = process(message.get("view"));
        // The same window can be reported again; that is not a move.
        let window = message.get("view").and_then(|view| view.number("id")).unwrap_or(-1.0);
        (self.focused.replace(window) != Some(window)).then_some(Event::Moved)
    }
}

impl AsRawFd for FocusWatcher {
    fn as_raw_fd(&self) -> RawFd {
        self.socket.as_raw_fd()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::point;

    #[test]
    fn terminal_taps_count_only_inside_the_terminal() {
        let view = |layer: &str, active: bool, x: f64, width: f64| {
            let area = format!(r#"{{"x":{x},"y":0,"width":{width},"height":100}}"#);
            Json::parse(&format!(r#"{{"mapped":true,"layer":"{layer}","activated":{active},"minimized":false,"base-geometry":{area},"bbox":{area}}}"#)).unwrap()
        };
        let views = [view("background", false, 0.0, 1000.0), view("workspace", true, 0.0, 100.0), view("workspace", false, 100.0, 100.0), view("top", false, 90.0, 20.0)];
        assert!(on_active_window(&views, point(50.0, 50.0)));
        assert!(!on_active_window(&views, point(95.0, 50.0)), "a panel is above it");
        assert!(!on_active_window(&views, point(150.0, 50.0)), "another window");
        assert!(!on_active_window(&[], point(50.0, 50.0)));
    }

    #[test]
    fn reads_messages_in_parts() {
        let (here, mut there) = UnixStream::pair().unwrap();
        here.set_nonblocking(true).unwrap();
        let mut watcher = FocusWatcher { socket: here, received: Vec::new(), focused: None, tap: Point::default(), process: None };
        let message = |id: u32| {
            let text = format!(r#"{{"event":"view-focused","view":{{"id":{id}}}}}"#);
            [&(text.len() as u32).to_le_bytes(), text.as_bytes()].concat()
        };
        let bytes = [message(1), message(1), message(2)].concat();
        there.write_all(&bytes[..10]).unwrap();
        assert_eq!(watcher.read(), Some(vec![]));
        there.write_all(&bytes[10..]).unwrap();
        assert_eq!(watcher.read(), Some(vec![Event::Moved, Event::Moved]));
        drop(there);
        assert_eq!(watcher.read(), None);
    }
}
