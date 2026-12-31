//! Process-owned liveness only. No document text, timestamps or persisted session state.
use std::{io, path::Path};

#[cfg(windows)]
use std::os::windows::io::{FromRawHandle, OwnedHandle};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::ERROR_FILE_NOT_FOUND,
    System::Threading::{CreateEventW, OpenEventW, SYNCHRONIZATION_SYNCHRONIZE},
};

pub struct Activity(String);

#[cfg(windows)]
pub type Lease = OwnedHandle;
#[cfg(not(windows))]
pub type Lease = std::fs::File;

impl Activity {
    // A project tab and a standalone tab can refer to the same file.
    pub fn draft(path: &Path) -> Self {
        Self::new("draft", path, "", "")
    }

    pub fn turn(database: &Path, session: &str, turn: &str) -> Self {
        Self::new("turn", database, session, turn)
    }

    fn new(kind: &str, path: &Path, session: &str, turn: &str) -> Self {
        let path = path.to_string_lossy();
        #[cfg(windows)]
        let path = path.replace('/', "\\").to_lowercase();
        let key = crate::sha256_hex(format!("{path}\0{session}\0{turn}").as_bytes());
        Self(format!("Folio-{kind}-{key}"))
    }

    #[cfg(windows)]
    fn name(&self) -> Vec<u16> {
        format!("Local\\{}\0", self.0).encode_utf16().collect()
    }

    #[cfg(windows)]
    pub fn hold(&self) -> io::Result<Lease> {
        // The object exists until the last holder closes, including on process exit.
        let handle = unsafe { CreateEventW(std::ptr::null(), 1, 0, self.name().as_ptr()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
    }

    #[cfg(windows)]
    pub fn active(&self) -> io::Result<bool> {
        // Open only. A probe must never create a marker visible to another probe.
        let handle = unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, 0, self.name().as_ptr()) };
        if handle.is_null() {
            let error = io::Error::last_os_error();
            return match error.raw_os_error() {
                Some(code) if code == ERROR_FILE_NOT_FOUND as i32 => Ok(false),
                _ => Err(error),
            };
        }
        drop(unsafe { OwnedHandle::from_raw_handle(handle) });
        Ok(true)
    }

    #[cfg(not(windows))]
    pub fn hold(&self) -> io::Result<Lease> {
        let file = std::fs::File::options().read(true).write(true).create(true)
            .truncate(false).open(std::env::temp_dir().join(&self.0))?;
        file.lock_shared()?;
        Ok(file)
    }

    #[cfg(not(windows))]
    pub fn active(&self) -> io::Result<bool> {
        let file = match std::fs::File::open(std::env::temp_dir().join(&self.0)) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        match file.try_lock() {
            Ok(()) => Ok(false),
            Err(std::fs::TryLockError::WouldBlock) => Ok(true),
            Err(std::fs::TryLockError::Error(e)) => Err(e),
        }
    }
}
