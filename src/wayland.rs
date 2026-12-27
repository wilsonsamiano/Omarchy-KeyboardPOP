//! The part of the Wayland protocol that every program needs which talks to the desktop by itself

use crate::system::runtime_dir;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{c_int, c_void};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

pub const DISPLAY: u32 = 1;
pub const REGISTRY: u32 = 2;

/// Reads the parts of a message; None when it is shorter than it should be.
pub struct Reader<'a>(pub &'a [u8]);

impl Reader<'_> {
    pub fn number(&mut self) -> Option<u32> {
        let (number, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(u32::from_ne_bytes(*number))
    }

    pub fn signed(&mut self) -> Option<i32> {
        self.number().map(|number| number as i32)
    }

    /// A position, in 256ths
    pub fn fraction(&mut self) -> Option<f64> {
        self.signed().map(|number| f64::from(number) / 256.0)
    }

    pub fn text(&mut self) -> Option<String> {
        let size = self.number()? as usize;
        let bytes = self.0.get(..size)?;
        self.0 = self.0.get(size.next_multiple_of(4)..).unwrap_or_default();
        Some(String::from_utf8_lossy(bytes.strip_suffix(b"\0").unwrap_or(bytes)).into_owned())
    }
}

/// Text as it is written into a message
pub fn text(text: &str) -> Vec<u8> {
    let mut content = (text.len() as u32 + 1).to_ne_bytes().to_vec();
    content.extend(text.as_bytes());
    content.resize(4 + (text.len() + 1).next_multiple_of(4), 0);
    content
}

/// Numbers as they are written into a message
pub fn numbers(numbers: &[u32]) -> Vec<u8> {
    numbers.iter().flat_map(|number| number.to_ne_bytes()).collect()
}

/// Object, event and content
pub type Message = (u32, u16, Vec<u8>);

/// The connection to the desktop. Messages wait until flush(), which receive() also does.
pub struct Connection {
    socket: UnixStream,
    received: Vec<u8>,
    waiting: Vec<u8>,
    next_id: u32,
    /// Numbers of objects that are gone, which can be used again
    free: Vec<u32>,
}

pub type Desktop = Rc<RefCell<Connection>>;

impl Connection {
    /// Asks for the registry at once.
    pub fn open() -> Option<Self> {
        let name = std::env::var_os("WAYLAND_DISPLAY").filter(|name| !name.is_empty()).map_or_else(|| "wayland-0".into(), PathBuf::from);
        // join() keeps a name that is already a full path.
        Some(Self::with(UnixStream::connect(runtime_dir().join(name)).ok()?))
    }

    pub fn with(socket: UnixStream) -> Self {
        let mut connection = Self { socket, received: Vec::new(), waiting: Vec::new(), next_id: REGISTRY + 1, free: Vec::new() };
        connection.send(DISPLAY, 1, &numbers(&[REGISTRY]));
        connection
    }

    /// receive() ends the connection after waiting this long.
    pub fn give_up_after(&self, time: Duration) {
        let _ = self.socket.set_read_timeout(Some(time));
    }

    pub fn new_id(&mut self) -> u32 {
        self.free.pop().unwrap_or_else(|| {
            self.next_id += 1;
            self.next_id - 1
        })
    }

    pub fn send(&mut self, object: u32, request: u16, content: &[u8]) {
        self.waiting.extend(message(object, request, content));
    }

    /// A failure to send shows up in receive(), as the connection has ended then.
    pub fn flush(&mut self) {
        let _ = self.socket.write_all(&self.waiting);
        self.waiting.clear();
    }

    /// The same, with an open file
    pub fn send_file(&mut self, object: u32, request: u16, content: &[u8], file: RawFd) -> bool {
        self.flush();
        let mut message = message(object, request, content);
        let mut part = Part { start: message.as_mut_ptr().cast(), size: message.len() };
        // One control message: its size (16 bytes and the file), SOL_SOCKET, SCM_RIGHTS, the file, and a gap
        let mut control = Control { size: 20, level: 1, kind: 1, file, gap: 0 };
        let head = Head {
            name: std::ptr::null_mut(),
            name_size: 0,
            parts: &mut part,
            count: 1,
            control: (&raw mut control).cast(),
            control_size: size_of::<Control>(),
            flags: 0,
        };
        // SAFETY: the structs have the layout of msghdr, iovec and cmsghdr, and live until the call is done.
        unsafe { sendmsg(self.socket.as_raw_fd(), &head, 0) == message.len() as isize }
    }

    pub fn bind(&mut self, name: u32, interface: &str, version: u32) -> u32 {
        let id = self.new_id();
        let content = [numbers(&[name]), text(interface), numbers(&[version, id])].concat();
        self.send(REGISTRY, 0, &content);
        id
    }

    /// Everything that has arrived. None when the connection has ended.
    pub fn receive(&mut self) -> Option<Vec<Message>> {
        let mut chunk = [0; 16384];
        let Ok(size @ 1..) = self.socket.read(&mut chunk) else { return None };
        self.received.extend(&chunk[..size]);
        let (mut rest, mut messages) = (&self.received[..], Vec::new());
        while rest.len() >= 8 {
            let mut head = Reader(rest);
            let (object, word) = (head.number()?, head.number()?);
            let size = (word >> 16) as usize;
            if size < 8 || rest.len() < size {
                break;
            }
            messages.push((object, word as u16, rest[8..size].to_vec()));
            rest = &rest[size..];
        }
        self.received = rest.to_vec();
        Some(messages)
    }

    /// The desktop has forgotten an object.
    pub fn deleted(&mut self, id: u32) {
        self.free.push(id);
    }
}

impl AsRawFd for Connection {
    fn as_raw_fd(&self) -> RawFd {
        self.socket.as_raw_fd()
    }
}

/// What the desktop offers: the interface, with its number and version
pub type Offers = HashMap<String, (u32, u32)>;

fn message(object: u32, request: u16, content: &[u8]) -> Vec<u8> {
    let size = 8 + content.len() as u32;
    let mut message = numbers(&[object, (size << 16) | u32::from(request)]);
    message.extend(content);
    message
}

#[repr(C)]
struct Part {
    start: *mut c_void,
    size: usize,
}

#[repr(C)]
struct Control {
    size: usize,
    level: c_int,
    kind: c_int,
    file: c_int,
    gap: c_int,
}

#[repr(C)]
struct Head {
    name: *mut c_void,
    name_size: u32,
    parts: *mut Part,
    count: usize,
    control: *mut c_void,
    control_size: usize,
    flags: c_int,
}

unsafe extern "C" {
    fn sendmsg(socket: c_int, message: *const Head, flags: c_int) -> isize;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_reads_the_same() {
        let content = [text("wl_shm"), numbers(&[7]), text("abc"), numbers(&[-384_i32 as u32])].concat();
        assert_eq!(content.len(), 4 + 8 + 4 + 4 + 4 + 4);
        let mut reader = Reader(&content);
        assert_eq!((reader.text(), reader.number(), reader.text(), reader.fraction()), (Some("wl_shm".into()), Some(7), Some("abc".into()), Some(-1.5)));
        assert_eq!(reader.number(), None);
    }

    #[test]
    fn puts_messages_together_and_uses_numbers_again() {
        let (here, mut there) = UnixStream::pair().unwrap();
        let mut connection = Connection::with(here);
        assert_eq!((connection.new_id(), connection.new_id()), (3, 4));
        connection.deleted(3);
        assert_eq!((connection.new_id(), connection.new_id()), (3, 5));
        connection.flush();
        let mut bytes = [0; 64];
        assert_eq!(there.read(&mut bytes).unwrap(), 12);
        let two = [message(7, 1, &numbers(&[9])), message(8, 0, &[])].concat();
        there.write_all(&two[..14]).unwrap();
        assert_eq!(connection.receive().unwrap(), [(7, 1, numbers(&[9]))]);
        there.write_all(&two[14..]).unwrap();
        assert_eq!(connection.receive().unwrap(), [(8, 0, vec![])]);
        drop(there);
        assert_eq!(connection.receive(), None);
    }
}
