//! The few calls to the system that Rust's own library does not have

use std::ffi::{c_int, c_long, c_ulong, c_void};
use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, io};

pub fn home(path: &str) -> PathBuf {
    Path::new(&env::var_os("HOME").unwrap_or_else(|| "/".into())).join(path)
}

/// A folder of the user, which this variable may put somewhere else
pub fn user_folder(variable: &str, otherwise: &str) -> PathBuf {
    env::var_os(variable).filter(|path| !path.is_empty()).map_or_else(|| home(otherwise), PathBuf::from)
}

pub fn runtime_dir() -> PathBuf {
    // SAFETY: it has no conditions.
    let user = unsafe { getuid() };
    env::var_os("XDG_RUNTIME_DIR").filter(|path| !path.is_empty()).map_or_else(|| format!("/run/user/{user}").into(), PathBuf::from)
}

pub fn user() -> u32 {
    // SAFETY: it has no conditions.
    unsafe { getuid() }
}

pub fn debug() -> bool {
    env::var_os("KEYBOARDPOP_DEBUG").is_some()
}

/// The date and time in UTC, like 2026-12-27T08:30:00Z
pub fn timestamp() -> String {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs());
    let (days, rest) = ((seconds / 86400) as i64, seconds % 86400);
    // The usual way from a day number to a date, with years that begin in March
    let z = days + 719_468;
    let (era, day_of_era) = (z / 146_097, z % 146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let (day, month) = (day_of_year - (153 * shifted + 2) / 5 + 1, if shifted < 10 { shifted + 3 } else { shifted - 9 });
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rest / 3600, rest / 60 % 60, rest % 60)
}

#[repr(C)]
pub struct Waiting {
    fd: RawFd,
    events: i16,
    happened: i16,
}

impl Waiting {
    pub fn to_read(file: &impl AsRawFd) -> Self {
        Self { fd: file.as_raw_fd(), events: 1, happened: 0 }
    }

    /// Something can be read, or the other side is gone, which reading will tell.
    pub fn ready(&self) -> bool {
        self.happened != 0
    }
}

/// Waits until one of them has something to read, or for this many milliseconds (-1: for as long as it takes).
pub fn wait(files: &mut [Waiting], milliseconds: i32) {
    // SAFETY: Waiting has the layout of struct pollfd, and the count is that of the slice.
    unsafe { poll(files.as_mut_ptr(), files.len() as c_ulong, milliseconds) };
}

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: c_int) {
    STOP.store(true, Ordering::Relaxed);
}

/// Notes requests to stop, so that there is time to save what was learned. A wait() ends then.
pub fn catch_stop_signals() {
    for number in [1, 2, 15] {
        // SAFETY: the handler only stores to an atomic, which is allowed in a signal handler.
        unsafe { signal(number, on_signal as extern "C" fn(c_int) as usize) };
    }
}

pub fn asked_to_stop() -> bool {
    STOP.load(Ordering::Relaxed)
}

/// Gives memory back that is not in use.
pub fn give_memory_back() {
    // SAFETY: it only looks at memory that is free already.
    unsafe { malloc_trim(0) };
}

/// A file that is only in memory, to share with the desktop
pub fn memory_file(size: usize) -> io::Result<File> {
    // SAFETY: the name is a C string. The file is only this program's.
    let fd = unsafe { memfd_create(c"keyboardpop".as_ptr(), 1) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the number is that of a file which was just opened.
    let file = unsafe { File::from_raw_fd(fd) };
    file.set_len(size as u64)?;
    Ok(file)
}

/// A file as memory that both this program and the desktop see
pub struct Shared {
    start: *mut c_void,
    size: usize,
}

impl Shared {
    pub fn new(file: &File, size: usize) -> Option<Self> {
        // SAFETY: the file has this size, and nobody makes it smaller.
        let start = unsafe { mmap(std::ptr::null_mut(), size, 1 | 2, 1, file.as_raw_fd(), 0) };
        (start as isize != -1).then_some(Self { start, size })
    }

    pub fn start(&self) -> *mut u8 {
        self.start.cast()
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        // SAFETY: this is the memory that mmap() gave, and nothing uses it any more.
        unsafe { munmap(self.start, self.size) };
    }
}

/// Tells when files in folders come, go, or change.
pub struct FolderWatch(File);

impl FolderWatch {
    pub fn new(folder: &std::ffi::CStr) -> Option<Self> {
        // SAFETY: the path is a C string, and the number that is checked is that of a new file.
        unsafe {
            let fd = inotify_init1(0o4000 | 0o2000000); // without waiting, not for programs that are started
            if fd < 0 {
                return None;
            }
            let file = File::from_raw_fd(fd);
            // Permissions, came by moving, went by moving, made, deleted
            (inotify_add_watch(fd, folder.as_ptr(), 0x4 | 0x40 | 0x80 | 0x100 | 0x200) >= 0).then_some(Self(file))
        }
    }

    pub fn empty(&mut self) {
        let mut bytes = [0; 4096];
        while matches!(io::Read::read(&mut self.0, &mut bytes), Ok(1..)) {}
    }
}

impl AsRawFd for FolderWatch {
    fn as_raw_fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

/// Asks a device something, and gives the answer. None when it doesn't know the question.
pub fn ask_device<T: Copy>(device: &File, question: c_ulong, mut answer: T) -> Option<T> {
    // SAFETY: the callers ask for exactly as many bytes as T has.
    (unsafe { ioctl(device.as_raw_fd(), question, &raw mut answer) } >= 0).then_some(answer)
}

unsafe extern "C" {
    fn getuid() -> u32;
    fn poll(files: *mut Waiting, count: c_ulong, milliseconds: c_int) -> c_int;
    fn signal(number: c_int, handler: usize) -> usize;
    fn malloc_trim(keep: usize) -> c_int;
    fn memfd_create(name: *const std::ffi::c_char, flags: u32) -> c_int;
    fn mmap(at: *mut c_void, size: usize, protection: c_int, flags: c_int, file: c_int, offset: c_long) -> *mut c_void;
    fn munmap(at: *mut c_void, size: usize) -> c_int;
    fn inotify_init1(flags: c_int) -> c_int;
    fn inotify_add_watch(watch: c_int, path: *const std::ffi::c_char, what: u32) -> c_int;
    fn ioctl(file: c_int, question: c_ulong, ...) -> c_int;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_date() {
        let now = timestamp();
        assert_eq!(now.len(), 20);
        let date = std::process::Command::new("date").args(["-u", "+%Y-%m-%dT%H:%M"]).output().unwrap();
        assert!(now.starts_with(String::from_utf8_lossy(&date.stdout).trim()) || now.contains(":00Z"));
    }
}
