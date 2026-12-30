//! The keyboard's window: a layer surface, not a regular window, so it never takes the focus from the app that is typed
//! into. While it is hidden there is no surface and no picture.

use crate::draw::{Part, Pen, changes};
use crate::geometry::{Point, Rect, point, rect};
use crate::panel::Size;
use crate::system::{Shared, memory_file};
use crate::wayland::{Desktop, Offers, Reader, numbers, text};
use std::os::fd::AsRawFd;

/// Room kept clear at the top and bottom of the screen. Margins count from the edge of the area that other layers leave
/// free, so the keyboard keeps this much away from the edges and its handle always stays on the screen.
const EDGE_RESERVE: f64 = 48.0;

/// Something that a finger or the mouse did, in points of the window. The mouse is finger -1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    Down(i32, Point),
    Moved(i32, Point),
    Up(i32, Point),
    /// The desktop took the touches away.
    Cancelled,
    /// The screen has another size.
    Screen,
    /// The desktop closed the window.
    Closed,
}

/// A picture in memory that the desktop reads
struct Buffer {
    id: u32,
    memory: Shared,
    pixels: (usize, usize),
    /// The desktop is still reading it.
    busy: bool,
    /// What changed since it was drawn
    old: Vec<Rect>,
}

struct Surface {
    id: u32,
    layer: u32,
    viewport: Option<u32>,
    scaling: Option<u32>,
    /// Width and height that the desktop agreed to
    size: Option<(f64, f64)>,
    buffers: Vec<Buffer>,
    parts: Vec<Part>,
    /// The desktop tells when it is time for the next picture.
    frame: Option<u32>,
    /// The position is another one than the desktop knows.
    moved: bool,
}

struct Output {
    /// The number that the desktop gave it
    name: u32,
    id: u32,
    described: Option<u32>,
    size: Option<(f64, f64)>,
}

#[derive(Default)]
struct Globals {
    compositor: Option<u32>,
    memory: Option<u32>,
    layers: Option<u32>,
    viewporter: Option<u32>,
    scalings: Option<u32>,
    descriptions: Option<u32>,
    cursors: Option<u32>,
    seat: Option<u32>,
}

pub struct Window {
    desktop: Desktop,
    globals: Globals,
    outputs: Vec<Output>,
    touch: Option<u32>,
    pointer: Option<u32>,
    cursor: Option<u32>,
    /// Where the mouse is, whether its button is down, and where each finger is
    mouse: Option<(Point, bool)>,
    fingers: Vec<(i32, Point)>,
    /// How many pixels are a point, in 120ths
    scale: u32,
    surface: Option<Surface>,
    pub size: Size,
    number_pad: bool,
    /// How far a floating keyboard is from the left and from the bottom
    pub offset: (f64, f64),
    /// It has been dragged somewhere.
    pub placed: bool,
}

impl Window {
    pub fn new(desktop: Desktop, size: Size, offset: Option<(f64, f64)>) -> Self {
        Self {
            desktop,
            globals: Globals::default(),
            outputs: Vec::new(),
            touch: None,
            pointer: None,
            cursor: None,
            mouse: None,
            fingers: Vec::new(),
            scale: 120,
            surface: None,
            size,
            number_pad: false,
            offset: offset.unwrap_or((0.0, 24.0)),
            placed: offset.is_some(),
        }
    }

    /// Everything that the desktop offers is known now. Gives the seat.
    pub fn start(&mut self, offers: &Offers) -> Option<u32> {
        let mut desktop = self.desktop.borrow_mut();
        let mut bind = |name: &str, most: u32| offers.get(name).map(|(number, version)| desktop.bind(*number, name, most.min(*version)));
        self.globals = Globals {
            compositor: bind("wl_compositor", 4),
            memory: bind("wl_shm", 1),
            layers: bind("zwlr_layer_shell_v1", 1),
            viewporter: bind("wp_viewporter", 1),
            scalings: bind("wp_fractional_scale_manager_v1", 1),
            descriptions: bind("zxdg_output_manager_v1", 2),
            cursors: bind("wp_cursor_shape_manager_v1", 1),
            seat: bind("wl_seat", 5),
        };
        // Without this there is no way to show a picture that fits a scaled screen.
        if self.globals.viewporter.is_none() {
            self.globals.scalings = None;
        }
        drop(desktop);
        for i in 0..self.outputs.len() {
            self.describe(i);
        }
        self.globals.seat
    }

    /// False when the desktop can't show a keyboard.
    pub fn possible(&self) -> bool {
        self.globals.compositor.is_some() && self.globals.memory.is_some() && self.globals.layers.is_some()
    }

    pub fn add_screen(&mut self, name: u32) {
        let id = self.desktop.borrow_mut().bind(name, "wl_output", 1);
        self.outputs.push(Output { name, id, described: None, size: None });
        self.describe(self.outputs.len() - 1);
    }

    fn describe(&mut self, at: usize) {
        if let (Some(manager), None) = (self.globals.descriptions, self.outputs[at].described) {
            let mut desktop = self.desktop.borrow_mut();
            let id = desktop.new_id();
            desktop.send(manager, 1, &numbers(&[id, self.outputs[at].id]));
            self.outputs[at].described = Some(id);
        }
    }

    pub fn remove_screen(&mut self, name: u32) {
        if let Some(at) = self.outputs.iter().position(|output| output.name == name)
            && let Some(described) = self.outputs.remove(at).described
        {
            self.send(described, 0, &[]);
        }
    }

    fn send(&self, object: u32, request: u16, content: &[u8]) {
        self.desktop.borrow_mut().send(object, request, content);
    }

    /// Width and height of the screen in points, as it is turned now
    pub fn screen(&self) -> (f64, f64) {
        self.outputs.first().and_then(|output| output.size).unwrap_or((1280.0, 800.0))
    }

    pub fn visible(&self) -> bool {
        self.surface.is_some()
    }

    /// Width and height that it should have
    pub fn wanted(&self) -> (f64, f64) {
        self.size.on(self.screen(), self.number_pad)
    }

    pub fn show(&mut self) {
        let (Some(compositor), Some(layers), None) = (self.globals.compositor, self.globals.layers, &self.surface) else { return };
        let mut desktop = self.desktop.borrow_mut();
        let (id, layer) = (desktop.new_id(), desktop.new_id());
        desktop.send(compositor, 0, &numbers(&[id]));
        // Layer 3 is above everything, so password dialogs (polkit) don't cover it: they sit there too, and the
        // keyboard shows after them.
        let output = self.outputs.first().map_or(0, |output| output.id);
        desktop.send(layers, 0, &[numbers(&[layer, id, output, 3]), text("keyboardpop")].concat());
        desktop.send(layer, 4, &numbers(&[0])); // no keyboard focus
        let mut extra = |manager: Option<u32>| {
            manager.map(|manager| {
                let object = desktop.new_id();
                desktop.send(manager, 1, &numbers(&[object, id]));
                object
            })
        };
        let (viewport, scaling) = (extra(self.globals.viewporter), extra(self.globals.scalings));
        drop(desktop);
        self.surface = Some(Surface { id, layer, viewport, scaling, size: None, buffers: Vec::new(), parts: Vec::new(), frame: None, moved: false });
        self.place();
        self.commit();
    }

    pub fn hide(&mut self) {
        let Some(surface) = self.surface.take() else { return };
        (self.mouse, self.fingers) = (None, Vec::new());
        for object in [surface.scaling, surface.viewport].into_iter().flatten() {
            self.send(object, 0, &[]);
        }
        self.send(surface.layer, 7, &[]);
        self.send(surface.id, 0, &[]);
        for buffer in surface.buffers {
            self.send(buffer.id, 0, &[]);
        }
    }

    fn commit(&self) {
        if let Some(surface) = &self.surface {
            self.send(surface.id, 6, &[]);
        }
    }

    /// Tells the desktop how large it is, and where. It counts from the next commit.
    fn place(&mut self) {
        let (width, height) = self.wanted();
        let screen = self.screen();
        // A saved place is left alone until the screen's size is known.
        if self.size.floats() && (!self.placed || self.outputs.first().is_some_and(|output| output.size.is_some())) {
            let (most_left, most_up) = ((screen.0 - width).max(0.0), (screen.1 - height - 2.0 * EDGE_RESERVE).max(0.0));
            // Until it is dragged somewhere, it is in the middle at the bottom.
            let (left, up) = if self.placed { self.offset } else { ((most_left / 2.0).floor(), 0.0) };
            self.offset = (left.clamp(0.0, most_left), up.clamp(0.0, most_up));
        }
        let Some(surface) = &mut self.surface else { return };
        surface.moved = false;
        let layer = surface.layer;
        // The edges that it is at (2: bottom, 4: left, 8: right), its margins (top, right, bottom, left), and the room
        // that windows leave for it
        let (size, edges, margins, room) = match self.size {
            Size::Docked | Size::Split => ((0.0, height), 2 | 4 | 8, [0.0; 4], height),
            _ => ((width, height), 2 | 4, [0.0, 0.0, self.offset.1, self.offset.0], 0.0),
        };
        self.send(layer, 0, &numbers(&[size.0 as u32, size.1 as u32]));
        self.send(layer, 1, &numbers(&[edges]));
        self.send(layer, 2, &numbers(&[room as u32]));
        self.send(layer, 3, &numbers(&margins.map(|margin| margin as i32 as u32)));
    }

    /// The screen is another one now.
    pub fn settle(&mut self) {
        if self.visible() {
            self.place();
            self.commit();
        }
    }

    /// The number pad may need another height.
    pub fn set_number_pad(&mut self, open: bool) {
        let before = self.wanted();
        self.number_pad = open;
        if self.wanted() != before {
            if let Some(surface) = &mut self.surface {
                surface.size = None;
            }
            self.settle();
        }
    }

    /// Becomes another kind of keyboard. There is no picture until the desktop has agreed to the size.
    pub fn resize(&mut self, size: Size) {
        let before = (self.wanted(), self.size.floats());
        self.size = size;
        // The desktop has nothing to say about the same size at the same place, so don't wait for it.
        if (self.wanted(), size.floats()) != before {
            if let Some(surface) = &mut self.surface {
                surface.size = None;
            }
            self.settle();
        }
    }

    /// Goes to another place, with the next picture.
    pub fn move_to(&mut self, offset: (f64, f64)) {
        (self.offset, self.placed) = ((offset.0.round(), offset.1.round()), true);
        if let Some(surface) = &mut self.surface {
            surface.moved = true;
        }
    }

    /// The last picture or position has not been shown yet.
    pub fn waiting(&self) -> bool {
        self.surface.as_ref().is_some_and(|surface| surface.frame.is_some() || surface.moved)
    }

    /// The desktop agreed to a size, so there can be a picture. Gives it.
    pub fn agreed(&self) -> Option<(f64, f64)> {
        self.surface.as_ref()?.size
    }

    /// An event from the desktop; None when it is not for this.
    pub fn handle(&mut self, object: u32, event: u16, content: &[u8]) -> Option<Option<Event>> {
        let mut content = Reader(content);
        if self.globals.seat == Some(object) {
            if event == 0 {
                self.set_devices(content.number()?);
            }
            return Some(None);
        }
        if self.touch == Some(object) {
            return Some(self.touched(event, content));
        }
        if self.pointer == Some(object) {
            return Some(self.pointed(event, content));
        }
        if let Some(output) = self.outputs.iter_mut().find(|output| output.described == Some(object)) {
            if event == 1 {
                let size = Some((f64::from(content.signed()?), f64::from(content.signed()?))).filter(|size| size.0 > 0.0 && size.1 > 0.0);
                if output.size != size {
                    output.size = size;
                    return Some(Some(Event::Screen));
                }
            }
            return Some(None);
        }
        let surface = self.surface.as_mut()?;
        if surface.layer == object {
            if event == 1 {
                return Some(Some(Event::Closed));
            }
            let (serial, width, height) = (content.number()?, content.number()?, content.number()?);
            let (wide, high) = self.size.on(self.outputs.first().and_then(|output| output.size).unwrap_or((1280.0, 800.0)), self.number_pad);
            let or = |given: u32, wanted: f64| if given == 0 { wanted } else { f64::from(given) };
            surface.size = Some((or(width, wide), or(height, high)));
            self.send(object, 6, &numbers(&[serial])); // ack_configure
        } else if surface.scaling == Some(object) {
            self.scale = content.number()?.max(120);
        } else if surface.frame == Some(object) {
            surface.frame = None;
        } else {
            let buffer = surface.buffers.iter_mut().find(|buffer| buffer.id == object)?;
            buffer.busy = false;
        }
        Some(None)
    }

    /// Bit 0: there is a mouse. Bit 2: there is a touchscreen.
    fn set_devices(&mut self, kinds: u32) {
        let Some(seat) = self.globals.seat else { return };
        let mut desktop = self.desktop.borrow_mut();
        for (device, there, get, release) in [(&mut self.pointer, kinds & 1 != 0, 0, 1), (&mut self.touch, kinds & 4 != 0, 2, 0)] {
            match (*device, there) {
                (None, true) => {
                    let id = desktop.new_id();
                    desktop.send(seat, get, &numbers(&[id]));
                    *device = Some(id);
                }
                // Release is there since version 3; an older desktop keeps an object that nothing comes from.
                (Some(id), false) => {
                    desktop.send(id, release, &[]);
                    *device = None;
                }
                _ => {}
            }
        }
        match (self.pointer, self.cursor, self.globals.cursors) {
            (Some(pointer), None, Some(cursors)) => {
                let id = desktop.new_id();
                desktop.send(cursors, 1, &numbers(&[id, pointer]));
                self.cursor = Some(id);
            }
            (None, Some(cursor), _) => {
                desktop.send(cursor, 0, &[]);
                self.cursor = None;
            }
            _ => {}
        }
    }

    fn touched(&mut self, event: u16, mut content: Reader) -> Option<Event> {
        match event {
            0 => {
                let (_serial, _time, _surface) = (content.number()?, content.number()?, content.number()?);
                let (finger, at) = (content.signed()?, point(content.fraction()?, content.fraction()?));
                self.fingers.retain(|other| other.0 != finger);
                self.fingers.push((finger, at));
                Some(Event::Down(finger, at))
            }
            1 => {
                let (_serial, _time, finger) = (content.number()?, content.number()?, content.signed()?);
                let at = self.fingers.iter().position(|other| other.0 == finger)?;
                Some(Event::Up(finger, self.fingers.remove(at).1))
            }
            2 => {
                let (_time, finger, at) = (content.number()?, content.signed()?, point(content.fraction()?, content.fraction()?));
                self.fingers.iter_mut().find(|other| other.0 == finger)?.1 = at;
                Some(Event::Moved(finger, at))
            }
            4 => {
                self.fingers.clear();
                Some(Event::Cancelled)
            }
            _ => None,
        }
    }

    fn pointed(&mut self, event: u16, mut content: Reader) -> Option<Event> {
        match event {
            0 => {
                let (serial, _surface) = (content.number()?, content.number()?);
                self.mouse = Some((point(content.fraction()?, content.fraction()?), false));
                if let Some(cursor) = self.cursor {
                    self.send(cursor, 1, &numbers(&[serial, 1])); // the arrow
                }
                None
            }
            1 => self.mouse.take().filter(|mouse| mouse.1).map(|_| Event::Cancelled),
            2 => {
                let (_time, at) = (content.number()?, point(content.fraction()?, content.fraction()?));
                let mouse = self.mouse.as_mut()?;
                mouse.0 = at;
                mouse.1.then_some(Event::Moved(-1, at))
            }
            3 => {
                let (_serial, _time, button, state) = (content.number()?, content.number()?, content.number()?, content.number()?);
                let mouse = self.mouse.as_mut().filter(|_| button == 0x110)?; // the left one
                mouse.1 = state == 1;
                Some(if mouse.1 { Event::Down(-1, mouse.0) } else { Event::Up(-1, mouse.0) })
            }
            _ => None,
        }
    }

    /// The desktop is ready for a picture, and there may be something new to show.
    pub fn can_draw(&self) -> bool {
        self.surface.as_ref().is_some_and(|surface| surface.size.is_some() && surface.frame.is_none())
    }

    /// Shows this, by drawing what is different from the picture before.
    pub fn draw(&mut self, parts: Vec<Part>, solid: bool) {
        if self.surface.as_ref().is_some_and(|surface| surface.moved) {
            self.place();
            self.request_frame();
            self.commit();
        }
        let Some((Some(size), memory)) = self.surface.as_ref().map(|surface| surface.size).zip(self.globals.memory) else { return };
        let Some(surface) = &mut self.surface else { return };
        let scale = if surface.viewport.is_some() { f64::from(self.scale) / 120.0 } else { 1.0 };
        let pixels = ((size.0 * scale).round() as usize, (size.1 * scale).round() as usize);
        let whole = rect(0.0, 0.0, size.0, size.1);
        // Pictures of another size are of no use any more. The desktop keeps what it is still showing.
        let resized = surface.buffers.iter().any(|buffer| buffer.pixels != pixels);
        let areas = if resized || surface.buffers.is_empty() { vec![whole] } else { changes(&surface.parts, &parts) };
        if areas.is_empty() {
            surface.parts = parts;
            return;
        }
        let mut desktop = self.desktop.borrow_mut();
        if resized {
            for buffer in surface.buffers.drain(..) {
                desktop.send(buffer.id, 0, &[]);
            }
        }
        let free = match surface.buffers.iter().position(|buffer| !buffer.busy) {
            Some(free) => free,
            None if surface.buffers.len() == 3 => return, // the next event brings it back here
            None => {
                let bytes = pixels.0 * pixels.1 * 4;
                let Some((file, shared)) = memory_file(bytes).ok().and_then(|file| Shared::new(&file, bytes).map(|shared| (file, shared))) else { return };
                let (pool, id) = (desktop.new_id(), desktop.new_id());
                desktop.send_file(memory, 0, &numbers(&[pool, bytes as u32]), file.as_raw_fd());
                // Format 0: blue, green, red and how solid
                desktop.send(pool, 0, &numbers(&[id, 0, pixels.0 as u32, pixels.1 as u32, pixels.0 as u32 * 4, 0]));
                desktop.send(pool, 1, &[]);
                surface.buffers.push(Buffer { id, memory: shared, pixels, busy: false, old: vec![whole] });
                surface.buffers.len() - 1
            }
        };
        for buffer in &mut surface.buffers {
            buffer.old.extend(&areas);
        }
        let buffer = &mut surface.buffers[free];
        let old = std::mem::take(&mut buffer.old);
        // SAFETY: the memory has the size of the picture, and the pen is gone before it.
        let pen = unsafe { Pen::new(buffer.memory.start(), pixels.0, pixels.1, scale) };
        pen.draw(&parts, &old, scale);
        drop(pen);
        buffer.busy = true;

        desktop.send(surface.id, 1, &numbers(&[buffer.id, 0, 0])); // attach
        for area in &areas {
            // In pixels
            let (x, y) = ((area.x * scale).floor().max(0.0), (area.y * scale).floor().max(0.0));
            let (right, bottom) = ((area.right() * scale).ceil(), (area.bottom() * scale).ceil());
            desktop.send(surface.id, 9, &numbers(&[x as u32, y as u32, (right - x).max(0.0) as u32, (bottom - y).max(0.0) as u32]));
        }
        if resized || surface.parts.is_empty() {
            if let Some(viewport) = surface.viewport {
                desktop.send(viewport, 2, &numbers(&[size.0 as u32, size.1 as u32]));
            }
            // What is behind a solid keyboard doesn't have to be drawn.
            let region = desktop.new_id();
            if let Some(compositor) = self.globals.compositor {
                desktop.send(compositor, 1, &numbers(&[region]));
                if solid {
                    desktop.send(region, 1, &numbers(&[0, 0, size.0 as u32, size.1 as u32]));
                }
                desktop.send(surface.id, 4, &numbers(&[region]));
                desktop.send(region, 0, &[]);
            }
        }
        surface.parts = parts;
        drop(desktop);
        self.request_frame();
        self.commit();
    }

    fn request_frame(&mut self) {
        if let Some(surface) = self.surface.as_mut().filter(|surface| surface.frame.is_none()) {
            let mut desktop = self.desktop.borrow_mut();
            let id = desktop.new_id();
            desktop.send(surface.id, 3, &numbers(&[id]));
            surface.frame = Some(id);
        }
    }
}
