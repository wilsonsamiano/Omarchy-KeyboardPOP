//! The running keyboard: it waits for touches, text fields, and commands, and shows the window when it is wanted.

use crate::dictionary::Dictionary;
use crate::focus::{self, FocusWatcher};
use crate::geometry::Point;
use crate::hyprland;
use crate::input::{self, Input, Mode};
use crate::language::{CAN_NOT_TYPE, Language, VIRTUAL_KEYBOARD};
use crate::panel::{Panel, Request, Size};
use crate::personal::Personal;
use crate::settings::Settings;
use crate::system::{self, Waiting, asked_to_stop, debug, give_memory_back, home, user_folder};
use crate::tapgate::{FieldChange, Next, TapGate, quarter_turns, turned, turned_way};
use crate::taps::TouchModel;
use crate::terminal;
use crate::theme::Theme;
use crate::touch::{self, TouchWatcher};
use crate::typing::Typing;
use crate::view::Page;
use crate::wayland::{Connection, DISPLAY, Desktop, Offers, REGISTRY, Reader, numbers};
use crate::window::{self, Window};
use std::cell::RefCell;
use std::io::{ErrorKind, Read};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

/// The news that a tap opened another window can be read just after that window's field answers, so a tapped field
/// waits a moment for it, and longer when the answer doesn't look like a tapped field's.
const SETTLE: i64 = 40;
const UNSURE: i64 = 700;
/// How often the theme and the language are looked at while the keyboard shows
const LOOK: i64 = 1000;
/// The tap that put the keyboard away doesn't bring it back.
const JUST_HIDDEN: i64 = 600;

pub fn settings() -> Settings {
    Settings::new(user_folder("XDG_CONFIG_HOME", ".config").join("keyboardpop/keyboardpop.conf"))
}

pub fn personal_file() -> PathBuf {
    user_folder("XDG_DATA_HOME", ".local/share").join("keyboardpop/personal.json")
}

pub fn typing_log_file() -> PathBuf {
    user_folder("XDG_STATE_HOME", ".local/state").join("keyboardpop/typing_log.txt")
}


/// The screen's rotation, from autorotate
fn turns() -> u32 {
    quarter_turns(&std::fs::read_to_string(home(".local/state/autorotate/transform")).unwrap_or_default())
}

/// A drag that follows the finger on the touchscreen
struct FingerDrag {
    start: Point,
    offset: (f64, f64),
    turns: u32,
}

pub struct App {
    desktop: Desktop,
    offers: Offers,
    /// Answers when the desktop has said everything that it offers
    known: Option<u32>,
    started: bool,
    show_at_start: bool,
    quit: bool,
    clock: Instant,
    settings: Settings,
    theme: Theme,
    language: Language,
    typing: Typing<Input>,
    panel: Panel,
    window: Window,
    touch: TouchWatcher,
    focus: Option<FocusWatcher>,
    gate: TapGate,
    change: FieldChange,
    /// The panel that the last finger landed on, on Hyprland: read when it lands, since the tap may close the panel. A
    /// panel opening or closing moves the focus, and a terminal or browser then reports a field nobody tapped.
    landed_on: Option<String>,
    settle_at: Option<i64>,
    hidden_at: Option<i64>,
    look_at: Option<i64>,
    finger_drag: Option<FingerDrag>,
    server: UnixListener,
    clients: Vec<(UnixStream, Vec<u8>)>,
}

impl App {
    pub fn new(server: UnixListener) -> Option<Self> {
        let mut connection = Connection::open()?;
        let known = connection.new_id();
        connection.send(DISPLAY, 0, &numbers(&[known]));
        connection.flush();
        let desktop: Desktop = Rc::new(RefCell::new(connection));
        let settings = settings();
        let size = match (settings.on("floating"), settings.on("micro")) {
            (false, _) if settings.on("split") => Size::Split,
            (false, _) => Size::Docked,
            (_, false) => Size::Floating,
            _ => Size::Micro,
        };
        let offset = settings.number("floatLeft").zip(settings.number("floatBottom")).map(|(left, bottom)| (f64::from(left), f64::from(bottom)));
        let clock = Instant::now();
        let time = move || clock.elapsed().as_millis() as i64;
        let mut typing = Typing::new(Input::new(desktop.clone()), Dictionary::new(), Personal::open(personal_file()), Box::new(time));
        typing.set_language(settings.text("language").as_deref().unwrap_or("en"));
        typing.keyboard_size = size.name();
        typing.set_typing_log(settings.on("typingLog").then(typing_log_file));
        // Where this user's fingers land on each key, learned as they type
        if let Some(model) = settings.text("touchModel").and_then(|model| TouchModel::parse(&model)) {
            typing.set_touch_model(model);
        }
        let style = settings.text("style").unwrap_or_default();
        Some(Self {
            window: Window::new(desktop.clone(), size, offset),
            theme: Theme::new(vec![home(".config/ashlar/colors.toml"), user_folder("XDG_STATE_HOME", ".local/state").join("omarchy/current/theme/colors.toml")], &style),
            language: Language::new(home(".config/omarchy/language")),
            panel: Panel::new(size),
            desktop,
            offers: Offers::new(),
            known: Some(known),
            started: false,
            show_at_start: false,
            quit: false,
            clock,
            settings,
            typing,
            touch: TouchWatcher::new(),
            focus: FocusWatcher::new(),
            gate: TapGate::default(),
            change: FieldChange::default(),
            landed_on: None,
            settle_at: None,
            hidden_at: None,
            look_at: None,
            finger_drag: None,
            server,
            clients: Vec::new(),
        })
    }

    fn now(&self) -> i64 {
        self.clock.elapsed().as_millis() as i64
    }

    // ---- Showing and hiding

    fn open(&mut self) {
        if !self.started {
            self.show_at_start = true;
            return;
        }
        if self.window.visible() || !self.window.possible() {
            return;
        }
        self.look();
        let now = self.now();
        self.panel.open_field(&mut self.typing, now);
        self.window.show();
    }

    /// Asked for by hand: it starts from an empty, known text.
    fn show(&mut self) {
        self.change.settled();
        if !self.window.visible() {
            self.typing.sink.reset_context();
            self.open();
        }
    }

    /// A text field was tapped.
    fn pop_up(&mut self, why: &str) {
        if self.change.settled() && self.window.visible() {
            return self.next_field();
        }
        if self.window.visible() || self.hidden_at.is_some_and(|at| self.now() - at < JUST_HIDDEN) {
            return;
        }
        if debug() {
            eprintln!("keyboardpop: showing ({why})");
        }
        self.open();
    }

    /// It is open, and another field has the focus now.
    fn next_field(&mut self) {
        if debug() {
            eprintln!("keyboardpop: staying (next field)");
        }
        let now = self.now();
        self.panel.cancel();
        self.panel.open_field(&mut self.typing, now);
    }

    fn hide(&mut self) {
        self.show_at_start = false;
        self.change.settled();
        if !self.window.visible() {
            return;
        }
        self.end_drag();
        self.panel.cancel();
        self.window.hide();
        (self.hidden_at, self.look_at) = (Some(self.now()), None);
        give_memory_back();
    }

    /// The hardware keyboard is in use, so the one on the screen gets out of the way.
    fn hide_for_hardware(&mut self, why: &str) {
        if self.window.visible() && debug() {
            eprintln!("keyboardpop: hiding ({why})");
        }
        self.hide();
    }

    fn resize(&mut self, size: Size) {
        self.settings.set("floating", if size.floats() { "true" } else { "false" });
        self.settings.set("split", if size == Size::Split { "true" } else { "false" });
        self.settings.set("micro", if size == Size::Micro { "true" } else { "false" });
        self.typing.keyboard_size = size.name();
        self.window.resize(size);
    }

    /// Whether the terminal with the focus has a chat in it, or commands. That changes when a program starts there.
    fn look_at_terminal(&mut self) {
        if self.typing.sink.is_terminal() {
            let process = if let Some(focus) = &self.focus { focus.process } else { hyprland::focused_process() };
            self.typing.sink.chat = process.is_some_and(terminal::chats);
        }
    }

    /// Follows the theme and the language of Omarchy, and Hyprland's corners.
    fn look(&mut self) {
        self.look_at_terminal();
        self.theme.look();
        self.language.look();
        self.panel.follow_language(&self.language, &mut self.typing);
        self.theme.radius = hyprland::rounding().unwrap_or(self.theme.radius);
        self.look_at = Some(self.now() + LOOK);
    }

    // ---- Commands

    fn run_command(&mut self, command: &str) {
        match command.split_once(' ').unwrap_or((command, "")) {
            ("show", _) => self.show(),
            ("hide", _) => self.hide(),
            ("toggle", _) if self.window.visible() => self.hide(),
            ("toggle", _) => self.show(),
            ("quit", _) => self.quit = true,
            // Keys that KeyboardPOP sent itself (Enter, Backspace, arrows) reach the desktop too, and don't count.
            ("physical-key", _) if !self.typing.sink.sent_key_within(500) => self.hide_for_hardware("hardware key"),
            ("float", _) => self.resize(Size::Floating),
            ("micro", _) => self.resize(Size::Micro),
            ("dock", _) => self.resize(Size::Docked),
            ("split", _) => self.resize(Size::Split),
            ("typing-log", on @ ("on" | "off")) => {
                self.settings.set("typingLog", if on == "on" { "true" } else { "false" });
                self.typing.set_typing_log((on == "on").then(typing_log_file));
            }
            ("style", style) => {
                self.theme.set_style(style);
                self.settings.set("style", self.theme.style());
            }
            _ => {}
        }
    }

    /// Commands come as lines; then the other side waits until this one ends the connection.
    fn read_commands(&mut self) {
        while let Ok((client, _)) = self.server.accept() {
            if client.set_nonblocking(true).is_ok() {
                self.clients.push((client, Vec::new()));
            }
        }
        let mut commands = Vec::new();
        self.clients.retain_mut(|(client, received)| {
            let mut chunk = [0; 1024];
            let open = loop {
                match client.read(&mut chunk) {
                    Ok(0) => break false,
                    Ok(size) => received.extend(&chunk[..size]),
                    Err(error) => break error.kind() == ErrorKind::WouldBlock && received.len() < 65536,
                }
            };
            let text = String::from_utf8_lossy(received);
            let Some((lines, _)) = text.rsplit_once('\n') else { return open };
            commands.extend(lines.lines().map(|line| line.trim().to_string()));
            false
        });
        for command in commands {
            self.run_command(&command);
        }
    }

    // ---- The desktop

    fn read_desktop(&mut self) -> bool {
        let messages = self.desktop.borrow_mut().receive();
        let Some(messages) = messages else { return false };
        for (object, event, content) in messages {
            if object == DISPLAY || object == REGISTRY {
                self.desktop_event(object, event, &mut Reader(&content));
            } else if self.known == Some(object) {
                self.known = None;
                self.start();
            } else if let Some(event) = self.typing.sink.handle(object, event, &content) {
                if let Some(event) = event {
                    self.field_event(event);
                }
            } else if let Some(Some(event)) = self.window.handle(object, event, &content) {
                self.window_event(event);
            }
        }
        true
    }

    fn desktop_event(&mut self, object: u32, event: u16, content: &mut Reader) -> Option<()> {
        match (object, event) {
            (DISPLAY, 0) => {
                let (object, code, message) = (content.number()?, content.number()?, content.text()?);
                eprintln!("keyboardpop: error {code} at {object}: {message}");
            }
            (DISPLAY, _) => self.desktop.borrow_mut().deleted(content.number()?),
            (_, 0) => {
                let (name, interface, version) = (content.number()?, content.text()?, content.number()?);
                if interface == "wl_output" {
                    self.window.add_screen(name);
                } else {
                    self.offers.entry(interface).or_insert((name, version));
                }
            }
            _ => self.window.remove_screen(content.number()?),
        }
        Some(())
    }

    /// Everything that the desktop offers is known.
    fn start(&mut self) {
        let seat = self.window.start(&self.offers);
        self.typing.sink.start(&self.offers, seat);
        self.offers.clear();
        self.started = true;
        if !self.window.possible() {
            eprintln!("keyboardpop: this desktop can't show an on-screen keyboard (it has no layer shell)");
        }
        self.show_mode();
        if std::mem::take(&mut self.show_at_start) {
            self.show();
        }
    }

    fn show_mode(&mut self) {
        let (text, error) = match self.typing.sink.mode {
            Mode::Connecting => return,
            Mode::InputMethod => ("", false),
            Mode::VirtualKeyboard => (VIRTUAL_KEYBOARD, false),
            Mode::Unavailable => (CAN_NOT_TYPE, true),
        };
        let now = self.now();
        self.panel.set_status(text, error, now);
    }

    // As the input method, the keyboard comes and goes with text fields, but only when the field itself was tapped with a
    // finger: clicking one with the mouse, or tapping elsewhere while one has focus, leaves it hidden (see `tapgate`).
    // Without access to the touchscreen there is no telling, so any focused field brings it up. On a PC without one it
    // comes only when it is asked for.
    fn field_event(&mut self, event: input::Event) {
        let now = self.now();
        match event {
            input::Event::ModeChanged => self.show_mode(),
            input::Event::FieldActivated => {
                self.look_at_terminal();
                self.touch.scan_if_needed();
                if debug() {
                    eprintln!("keyboardpop: field focused, touchscreen {}", if self.touch.available() { "watched" } else { "not readable" });
                }
                let answered = self.gate.field_focused(now);
                if answered && !self.typing.sink.is_terminal() && self.landed_on.is_none() {
                    self.settle_at = Some(now + SETTLE);
                } else if self.touch.is_blind() {
                    self.pop_up("field focused");
                }
            }
            input::Event::FieldDeactivated => {
                self.gate.field_gone();
                if self.window.visible() {
                    self.change.field_gone(now);
                } else {
                    self.hide();
                }
            }
            input::Event::ContextChanged => {
                // A terminal's messages follow its output, not taps on it.
                let sink = &self.typing.sink;
                if sink.field_active() && !sink.is_terminal() && self.gate.field_signal(now) && self.landed_on.is_none() {
                    self.settle_at = Some(now + if self.gate.answered_press() || self.focus.is_none() { SETTLE } else { UNSURE });
                }
                self.typing.context_changed();
                self.panel.view.follow_shift(&mut self.typing);
            }
        }
    }

    fn window_event(&mut self, event: window::Event) {
        let (now, mirrored) = (self.now(), self.language.right_to_left());
        let request = match event {
            window::Event::Down(finger, at) => self.panel.down(finger, at, now, mirrored, &mut self.typing),
            window::Event::Moved(finger, at) => self.panel.moved(finger, at, now, &mut self.typing),
            window::Event::Up(finger, at) => self.panel.up(finger, at, now, mirrored, &mut self.typing),
            window::Event::Cancelled => {
                self.end_drag();
                self.panel.cancel();
                None
            }
            window::Event::Screen => {
                self.window.settle();
                None
            }
            window::Event::Closed => Some(Request::Hide),
        };
        match request {
            Some(Request::Hide) => self.hide(),
            Some(Request::Resize(size)) => self.resize(size),
            Some(Request::Language) => self.settings.set("language", self.typing.dictionary.language()),
            // With a finger on the touchscreen the window follows where the finger really is. That is not there for a
            // mouse, or without access to the touchscreen.
            Some(Request::DragStart) => {
                self.finger_drag = self.touch.finger().map(|start| FingerDrag { start, offset: self.window.offset, turns: turns() });
            }
            // The window moves along, so this counts from where it is now. Until a move is shown, positions are still those
            // of the old place; using them would add the same distance again and again.
            Some(Request::DragBy(way)) if self.finger_drag.is_none() && !self.window.waiting() => {
                self.window.move_to((self.window.offset.0 + way.x, self.window.offset.1 - way.y));
            }
            Some(Request::DragEnd) => self.end_drag(),
            _ => {}
        }
    }

    fn follow_finger(&mut self) {
        if let (Some(drag), Some(finger)) = (&self.finger_drag, self.touch.finger()) {
            let (way, screen) = (turned_way(finger - drag.start, drag.turns), self.window.screen());
            self.window.move_to((drag.offset.0 + way.x * screen.0, drag.offset.1 - way.y * screen.1));
        }
    }

    fn end_drag(&mut self) {
        self.finger_drag = None;
        if self.window.placed && self.window.size.floats() {
            self.settings.set("floatLeft", &self.window.offset.0.to_string());
            self.settings.set("floatBottom", &self.window.offset.1.to_string());
        }
    }

    // ---- The touchscreen and the focus

    fn touch_event(&mut self, event: touch::Event) {
        match event {
            touch::Event::Down => {
                self.gate.touch_down();
                self.settle_at = None;
            }
            touch::Event::Landed(at) => {
                self.landed_on = if self.focus.is_some() { None } else { hyprland::panel_under(at, turns()) };
                if let Some(panel) = self.landed_on.as_ref().filter(|_| debug()) {
                    eprintln!("keyboardpop: touch landed on {panel}");
                }
            }
            touch::Event::Moved => self.follow_finger(),
            touch::Event::Tapped(at) => self.tapped(at),
            touch::Event::Touchpad => self.hide_for_hardware("touchpad"),
            touch::Event::KeyboardAttached => self.hide_for_hardware("keyboard attached"),
        }
    }

    fn tapped(&mut self, at: Point) {
        let (now, sink) = (self.now(), &self.typing.sink);
        if debug() {
            eprintln!("keyboardpop: tap, field focused: {}", sink.field_active());
        }
        let on_field = self.gate.tapped(now);
        if !sink.field_active() {
            return;
        }
        // Terminals are a text field all over and don't answer taps, so there it goes by where the tap was.
        if sink.is_terminal() {
            if let Some(focus) = &mut self.focus {
                let (at, screen) = (turned(self.touch.last, turns()), self.window.screen());
                focus.check_tap(crate::geometry::point(at.x * screen.0, at.y * screen.1));
            } else if hyprland::tap_reaches_focused_window(at, turns()) {
                self.settle_at = Some(now + SETTLE);
            }
        } else if on_field && self.landed_on.is_none() {
            self.settle_at = Some(now + SETTLE);
        }
    }

    fn read_focus(&mut self) {
        let Some(events) = self.focus.as_mut().map(FocusWatcher::read) else { return };
        if events.is_none() {
            self.focus = None;
        }
        for event in events.into_iter().flatten() {
            match event {
                focus::Event::Moved => {
                    if debug() {
                        eprintln!("keyboardpop: focus moved");
                    }
                    self.gate.focus_moved();
                    self.change.focus_moved(self.now());
                    self.settle_at = None;
                }
                focus::Event::ActiveWindowTapped if self.typing.sink.is_terminal() => self.settle_at = Some(self.now() + SETTLE),
                focus::Event::ActiveWindowTapped => {}
            }
        }
    }

    // ---- The loop

    /// How long to wait for something to happen
    fn patience(&self) -> i32 {
        let now = self.now();
        let mine = [self.settle_at, self.change.look_at, self.look_at, self.panel.next_time().filter(|_| self.window.visible())];
        let theirs = [self.touch.scan_at, self.typing.personal.save_at()].into_iter().flatten().map(|at| at.saturating_duration_since(Instant::now()).as_millis() as i64 + 1);
        let next = mine.into_iter().flatten().map(|at| at - now).chain(theirs).min();
        next.map_or(-1, |next| next.clamp(0, 3_600_000) as i32)
    }

    fn do_what_is_due(&mut self) {
        let now = self.now();
        if self.window.visible() {
            self.panel.tick(now, &mut self.typing);
        }
        if self.settle_at.take_if(|at| *at <= now).is_some() && self.typing.sink.field_active() {
            self.pop_up("field tapped");
        }
        match self.change.look(now, self.typing.sink.field_active(), self.touch.touched()) {
            Some(Next::Stay) => self.next_field(),
            Some(Next::Hide) => {
                self.hide();
                // Only a tap that puts the keyboard away must not bring it back.
                self.hidden_at = None;
            }
            None => {}
        }
        if self.look_at.is_some_and(|at| at <= now) {
            self.look();
        }
        let clock = Instant::now();
        if self.touch.scan_at.is_some_and(|at| at <= clock) && self.touch.scan() {
            self.touch_event(touch::Event::KeyboardAttached);
        }
        if self.typing.personal.save_at().is_some_and(|at| at <= clock) {
            self.typing.personal.flush();
        }
        if std::mem::take(&mut self.typing.touches_learned) {
            self.save_touch_model();
        }
    }

    fn save_touch_model(&self) {
        let model = self.typing.touch_model().serialize();
        if !model.is_empty() {
            self.settings.set("touchModel", &model);
        }
    }

    fn draw(&mut self) {
        self.window.set_number_pad(self.panel.view.page == Page::Numpad);
        let Some((width, height)) = self.window.agreed().filter(|_| self.window.can_draw()) else { return };
        self.panel.resize(self.window.size, width, height, &mut self.typing);
        let parts = self.panel.parts(&self.theme, &self.language, &self.typing);
        self.window.draw(parts, self.panel.is_solid(&self.theme.palette));
    }

    pub fn run(&mut self, first: &str) {
        self.run_command(first);
        // Loading the words leaves memory free inside the program. It runs all day, so give that back.
        give_memory_back();
        while !self.quit && !asked_to_stop() {
            self.draw();
            self.desktop.borrow_mut().flush();
            let desktop = self.desktop.borrow();
            let mut files = vec![Waiting::to_read(&*desktop), Waiting::to_read(&self.server)];
            drop(desktop);
            files.extend(self.clients.iter().map(|client| Waiting::to_read(&client.0)));
            let touch_at = files.len();
            files.extend(self.touch.files().map(Waiting::to_read));
            let changes_at = files.len();
            files.extend(self.touch.changes.iter().map(Waiting::to_read));
            let focus_at = files.len();
            files.extend(self.focus.iter().map(Waiting::to_read));
            system::wait(&mut files, self.patience());
            let ready = |from: usize, to: usize| files[from..to].iter().any(Waiting::ready);

            self.do_what_is_due();
            if ready(touch_at, changes_at) {
                for event in self.touch.read() {
                    self.touch_event(event);
                }
            }
            if ready(changes_at, focus_at) {
                self.touch.changed();
            }
            if ready(focus_at, files.len()) {
                self.read_focus();
            }
            if ready(0, 1) && !self.read_desktop() {
                break;
            }
            if ready(1, touch_at) {
                self.read_commands();
            }
        }
        self.window.hide();
        self.desktop.borrow_mut().flush();
        self.typing.personal.flush();
        self.save_touch_model();
    }
}
