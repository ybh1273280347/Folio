//! A named auto-reset event lives as long as the file is open in a reader.
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
};
use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{CreateEventW, SetEvent, WaitForSingleObject},
    },
    core::HSTRING,
};

pub struct FileEvent(OwnedHandle);

impl FileEvent {
    pub fn open(path: &Path) -> io::Result<(Self, bool)> {
        let mut hash = DefaultHasher::new();
        std::path::absolute(crate::storage::data_directory()?)?.hash(&mut hash);
        path.hash(&mut hash);
        let name = HSTRING::from(format!(r"Local\Folio-{:016x}", hash.finish()));
        unsafe {
            let handle = CreateEventW(None, false, false, &name).map_err(io::Error::other)?;
            let existing = GetLastError() == ERROR_ALREADY_EXISTS;
            Ok((Self(OwnedHandle::from_raw_handle(handle.0)), existing))
        }
    }

    pub fn activate(&self) -> io::Result<()> {
        unsafe { SetEvent(HANDLE(self.0.as_raw_handle())) }.map_err(io::Error::other)
    }

    pub fn requested(&self) -> bool {
        match unsafe { WaitForSingleObject(HANDLE(self.0.as_raw_handle()), 0) } {
            WAIT_OBJECT_0 => true,
            WAIT_TIMEOUT => false,
            _ => panic!("Folio file event: {}", io::Error::last_os_error()),
        }
    }
}
