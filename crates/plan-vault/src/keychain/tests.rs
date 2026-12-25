//! Runs the real calls against a throwaway keychain file. Every query names that file, so the
//! user's own keychains are never searched or changed.
//!
//! These still use this Mac's Keychain Services, so they only run when asked:
//! `cargo test -p spoke-plan-vault -- --ignored`
use super::*;
use core_foundation_sys::array::{CFArrayCreate, kCFTypeArrayCallBacks};
use std::{
    ffi::{CString, c_char, c_void},
    os::unix::ffi::OsStrExt,
    sync::Arc,
};

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecMatchSearchList: CFStringRef;
    static kSecUseKeychain: CFStringRef;

    fn SecKeychainSetUserInteractionAllowed(allowed: u8) -> OSStatus;
    fn SecKeychainCreate(
        path: *const c_char,
        length: u32,
        password: *const c_void,
        prompt: u8,
        access: CFTypeRef,
        keychain: *mut CFTypeRef,
    ) -> OSStatus;
    fn SecKeychainLock(keychain: CFTypeRef) -> OSStatus;
    fn SecKeychainUnlock(
        keychain: CFTypeRef,
        length: u32,
        password: *const c_void,
        use_password: u8,
    ) -> OSStatus;
}

const PASSWORD: &[u8] = b"synthetic";

/// A keychain file in a temporary directory.
#[derive(Clone)]
pub(super) struct Private(Arc<File>);

struct File {
    keychain: Owned,
    list: Owned,
    _dir: tempfile::TempDir,
}

// SAFETY: Security framework objects may be used from any thread.
unsafe impl Send for File {}
// SAFETY: as above.
unsafe impl Sync for File {}

impl Private {
    fn create() -> Self {
        let dir = tempfile::tempdir().unwrap();
        // The name must not look like a login keychain, or macOS would add it to the user's list.
        let path =
            CString::new(dir.path().join("private.keychain").as_os_str().as_bytes()).unwrap();
        let mut keychain = ptr::null();
        // SAFETY: every pointer is live for its call, and the lengths match. A null access list
        // selects the default.
        let list = unsafe {
            assert_eq!(SecKeychainSetUserInteractionAllowed(0), 0);
            assert_eq!(
                SecKeychainCreate(
                    path.as_ptr(),
                    PASSWORD.len() as u32,
                    PASSWORD.as_ptr().cast(),
                    0,
                    ptr::null(),
                    &mut keychain,
                ),
                0
            );
            CFArrayCreate(kCFAllocatorDefault, &keychain, 1, &kCFTypeArrayCallBacks)
        };
        Self(Arc::new(File {
            keychain: Owned::new(keychain).unwrap(),
            list: Owned::new(list.cast()).unwrap(),
            _dir: dir,
        }))
    }

    pub(super) fn search(&self) -> (CFStringRef, CFTypeRef) {
        // SAFETY: a constant exported by the framework.
        (unsafe { kSecMatchSearchList }, self.0.list.0)
    }

    pub(super) fn target(&self) -> (CFStringRef, CFTypeRef) {
        // SAFETY: as above.
        (unsafe { kSecUseKeychain }, self.0.keychain.0)
    }

    fn lock(&self) {
        // SAFETY: the keychain is live.
        assert_eq!(unsafe { SecKeychainLock(self.0.keychain.0) }, 0);
    }

    fn unlock(&self) {
        // SAFETY: the keychain is live, and the length matches the password.
        let status = unsafe {
            SecKeychainUnlock(
                self.0.keychain.0,
                PASSWORD.len() as u32,
                PASSWORD.as_ptr().cast(),
                1,
            )
        };
        assert_eq!(status, 0);
    }
}

impl Keychain {
    /// Tests can't reach the user's keychains by accident.
    pub(crate) fn system() -> Self {
        unreachable!("tests use a private keychain")
    }

    fn private() -> Self {
        Self {
            data_protection: false,
            only: Private::create(),
        }
    }
}

fn read(vault: &Keychain, key: &str) -> Result<Option<Vec<u8>>> {
    Ok(vault.load(key)?.map(|bytes| bytes.expose().to_vec()))
}

#[test]
#[ignore = "uses Keychain Services"]
fn records_are_replaced_whole_and_removed() {
    let vault = Keychain::private();
    assert_eq!(read(&vault, "a"), Ok(None));
    assert_eq!(vault.remove("a"), Ok(()), "removing nothing succeeds");

    // Larger than any token set, and not text.
    let first: Vec<u8> = (0..40_000u32).map(|n| n as u8).collect();
    vault.save("a", &SecretBytes::new(first.clone())).unwrap();
    vault
        .save("b", &SecretBytes::new(b"other".to_vec()))
        .unwrap();
    assert_eq!(read(&vault, "a"), Ok(Some(first)));

    vault
        .save("a", &SecretBytes::new(b"next".to_vec()))
        .unwrap();
    assert_eq!(read(&vault, "a"), Ok(Some(b"next".to_vec())));

    vault.remove("a").unwrap();
    assert_eq!(read(&vault, "a"), Ok(None));
    assert_eq!(read(&vault, "b"), Ok(Some(b"other".to_vec())));
}

#[test]
#[ignore = "uses Keychain Services"]
fn a_locked_keychain_is_an_error_and_loses_nothing() {
    let vault = Keychain::private();
    vault
        .save("a", &SecretBytes::new(b"kept".to_vec()))
        .unwrap();
    vault.only.lock();
    assert_eq!(read(&vault, "a"), Err(StoreError::Locked));
    assert_eq!(
        vault.save("a", &SecretBytes::new(b"lost".to_vec())),
        Err(StoreError::Locked)
    );
    assert_eq!(
        vault.save("new", &SecretBytes::new(b"lost".to_vec())),
        Err(StoreError::Locked)
    );
    vault.only.unlock();
    assert_eq!(read(&vault, "a"), Ok(Some(b"kept".to_vec())));
    assert_eq!(read(&vault, "new"), Ok(None));
}

#[test]
fn an_unsigned_test_binary_has_no_application_identifier() {
    assert!(!has_application_identifier());
}
