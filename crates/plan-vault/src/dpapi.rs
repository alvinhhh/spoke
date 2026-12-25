//! DPAPI-protected files in `%LOCALAPPDATA%\SpokeMail\chatgpt`.
//!
//! Only this Windows user on this PC can open a file, and only under its own name, so swapping two
//! files doesn't work either.
use spoke_plan::{SecretBytes, SecretStore, StoreError};
use std::{
    ffi::OsStr,
    fs::{self, OpenOptions},
    io::{self, ErrorKind, Write},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    ptr,
    sync::{Mutex, PoisonError},
};
use windows_sys::Win32::{
    Foundation::{ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION, LocalFree},
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
    Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW},
};
use zeroize::Zeroize;

type Result<T> = std::result::Result<T, StoreError>;

pub(crate) struct Files {
    dir: PathBuf,
    /// One write at a time.
    writing: Mutex<()>,
}

/// Another program, such as a virus scanner, may hold a file for a moment.
fn failure(error: &io::Error) -> StoreError {
    let code = error
        .raw_os_error()
        .and_then(|code| u32::try_from(code).ok());
    if matches!(code, Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)) {
        StoreError::Locked
    } else {
        StoreError::Failed
    }
}

fn delete(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(failure(&error)),
        _ => Ok(()),
    }
}

impl Files {
    pub(crate) fn system() -> Option<Self> {
        let root = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        root.is_absolute()
            .then(|| Self::at(root.join("SpokeMail").join("chatgpt")))
    }

    fn at(dir: PathBuf) -> Self {
        Self {
            dir,
            writing: Mutex::new(()),
        }
    }

    /// The record, and where its replacement is written first.
    fn paths(&self, key: &str) -> Result<(PathBuf, PathBuf)> {
        let plain = (1..=64).contains(&key.len())
            && key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if !plain {
            return Err(StoreError::Failed);
        }
        let path = self.dir.join(format!("{key}.dpapi"));
        let next = path.with_extension("new");
        Ok((path, next))
    }
}

/// Bytes allocated by DPAPI. Wiped and freed on drop.
struct Output(CRYPT_INTEGER_BLOB);

impl Output {
    fn empty() -> Self {
        Self(CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: ptr::null_mut(),
        })
    }

    fn bytes(&self) -> Result<Vec<u8>> {
        if self.0.pbData.is_null() || self.0.cbData == 0 {
            return Err(StoreError::Failed);
        }
        // SAFETY: DPAPI returned this many bytes at this address, and they live until drop.
        Ok(unsafe { std::slice::from_raw_parts(self.0.pbData, self.0.cbData as usize) }.to_vec())
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        if !self.0.pbData.is_null() {
            // SAFETY: as above. DPAPI requires LocalFree, and nothing else refers to the bytes.
            unsafe {
                std::slice::from_raw_parts_mut(self.0.pbData, self.0.cbData as usize).zeroize();
                LocalFree(self.0.pbData.cast());
            }
        }
    }
}

/// DPAPI reads through these and never writes, although the type says otherwise.
fn input(bytes: &[u8]) -> Result<CRYPT_INTEGER_BLOB> {
    Ok(CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(bytes.len()).map_err(|_| StoreError::Failed)?,
        pbData: bytes.as_ptr().cast_mut(),
    })
}

fn purpose(key: &str) -> Vec<u8> {
    format!("Spoke ChatGPT v1 {key}").into_bytes()
}

fn protect(key: &str, bytes: &[u8]) -> Result<Vec<u8>> {
    let purpose = purpose(key);
    let mut output = Output::empty();
    // SAFETY: the inputs describe live slices, the unused arguments may be null, and `output`
    // receives an allocation it then owns. Without a machine flag, only this user can decrypt.
    let done = unsafe {
        CryptProtectData(
            &input(bytes)?,
            ptr::null(),
            &input(&purpose)?,
            ptr::null(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output.0,
        )
    };
    if done == 0 {
        return Err(StoreError::Failed);
    }
    output.bytes()
}

fn unprotect(key: &str, bytes: &[u8]) -> Result<Vec<u8>> {
    let purpose = purpose(key);
    let mut output = Output::empty();
    // SAFETY: as in `protect`.
    let done = unsafe {
        CryptUnprotectData(
            &input(bytes)?,
            ptr::null_mut(),
            &input(&purpose)?,
            ptr::null(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output.0,
        )
    };
    if done == 0 {
        return Err(StoreError::Failed);
    }
    output.bytes()
}

fn wide(path: &OsStr) -> Vec<u16> {
    path.encode_wide().chain([0]).collect()
}

impl SecretStore for Files {
    fn load(&self, key: &str) -> Result<Option<SecretBytes>> {
        match fs::read(self.paths(key)?.0) {
            Ok(sealed) => unprotect(key, &sealed).map(|bytes| Some(SecretBytes::new(bytes))),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(failure(&error)),
        }
    }

    fn save(&self, key: &str, value: &SecretBytes) -> Result<()> {
        let (path, next) = self.paths(key)?;
        let sealed = protect(key, value.expose())?;
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let written = (|| {
            fs::create_dir_all(&self.dir)?;
            let mut file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .share_mode(0)
                .open(&next)?;
            file.write_all(&sealed)?;
            file.sync_all()
        })();
        written.map_err(|error| failure(&error))?;
        let (from, to) = (wide(next.as_os_str()), wide(path.as_os_str()));
        // The old record stays until this replaces it.
        // SAFETY: both are NUL-terminated and live for the call.
        let moved = unsafe {
            MoveFileExW(
                from.as_ptr(),
                to.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if moved == 0 {
            return Err(failure(&io::Error::last_os_error()));
        }
        Ok(())
    }

    fn remove(&self, key: &str) -> Result<()> {
        let (path, next) = self.paths(key)?;
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        delete(&next)?;
        delete(&path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(vault: &Files, key: &str) -> Result<Option<Vec<u8>>> {
        Ok(vault.load(key)?.map(|bytes| bytes.expose().to_vec()))
    }

    #[test]
    fn records_are_replaced_whole_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Files::at(dir.path().join("vault"));
        assert_eq!(read(&vault, "a"), Ok(None));
        assert_eq!(vault.remove("a"), Ok(()), "removing nothing succeeds");
        let first: Vec<u8> = (0..40_000u32).map(|n| n as u8).collect();
        for value in [first, b"next".to_vec()] {
            vault.save("a", &SecretBytes::new(value.clone())).unwrap();
            assert_eq!(read(&vault, "a"), Ok(Some(value)));
        }
        let sealed = fs::read(vault.paths("a").unwrap().0).unwrap();
        assert!(!sealed.windows(4).any(|part| part == b"next"));
        vault.remove("a").unwrap();
        assert_eq!(read(&vault, "a"), Ok(None));
    }

    #[test]
    fn a_file_opens_only_under_its_own_name() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Files::at(dir.path().to_owned());
        vault.save("a", &SecretBytes::new(b"one".to_vec())).unwrap();
        fs::copy(vault.paths("a").unwrap().0, vault.paths("b").unwrap().0).unwrap();
        assert_eq!(read(&vault, "b"), Err(StoreError::Failed));
        for key in ["", "../a", "A", "a.b", "a:b"] {
            assert_eq!(read(&vault, key), Err(StoreError::Failed), "{key}");
        }
    }
}
