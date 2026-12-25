//! Generic password items in the macOS Keychain.
//!
//! An app signed with an application identifier uses the Data Protection keychain. Its items stay
//! on this Mac, out of backups, and can be read only while the Mac is unlocked. A build without
//! that identifier can't use it, so it gets the user's login keychain, where macOS may ask before
//! a rebuilt copy reads an item. The signature alone decides. A failed call never tries the other.
use core_foundation_sys::{
    base::{CFGetTypeID, CFRelease, CFTypeRef, OSStatus, kCFAllocatorDefault},
    data::{CFDataCreate, CFDataGetBytePtr, CFDataGetLength, CFDataGetTypeID},
    dictionary::{
        CFDictionaryCreate, kCFTypeDictionaryKeyCallBacks, kCFTypeDictionaryValueCallBacks,
    },
    number::{kCFBooleanFalse, kCFBooleanTrue},
    string::{CFStringCreateWithBytes, CFStringRef, kCFStringEncodingUTF8},
};
use spoke_plan::{SecretBytes, SecretStore, StoreError};
use std::ptr;

const SERVICE: &str = "org.spoke.mail.chatgpt.v1";
/// Shown by Keychain Access, and by macOS if it asks for permission.
const LABEL: &str = "Spoke ChatGPT sign-in";

type Result<T> = std::result::Result<T, StoreError>;

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecClass: CFStringRef;
    static kSecClassGenericPassword: CFStringRef;
    static kSecAttrService: CFStringRef;
    static kSecAttrAccount: CFStringRef;
    static kSecAttrLabel: CFStringRef;
    static kSecAttrSynchronizable: CFStringRef;
    static kSecAttrAccessible: CFStringRef;
    static kSecAttrAccessibleWhenUnlockedThisDeviceOnly: CFStringRef;
    static kSecUseDataProtectionKeychain: CFStringRef;
    static kSecMatchLimit: CFStringRef;
    static kSecMatchLimitOne: CFStringRef;
    static kSecReturnData: CFStringRef;
    static kSecValueData: CFStringRef;

    fn SecItemCopyMatching(query: CFTypeRef, result: *mut CFTypeRef) -> OSStatus;
    fn SecItemAdd(attributes: CFTypeRef, result: *mut CFTypeRef) -> OSStatus;
    fn SecItemUpdate(query: CFTypeRef, changes: CFTypeRef) -> OSStatus;
    fn SecItemDelete(query: CFTypeRef) -> OSStatus;

    fn SecTaskCreateFromSelf(allocator: CFTypeRef) -> CFTypeRef;
    fn SecTaskCopyValueForEntitlement(
        task: CFTypeRef,
        entitlement: CFStringRef,
        error: *mut CFTypeRef,
    ) -> CFTypeRef;
}

const NOT_FOUND: OSStatus = -25300;
const DUPLICATE: OSStatus = -25299;

/// Whether waiting or asking the user could help.
fn check(status: OSStatus) -> Result<()> {
    match status {
        0 => Ok(()),
        // Canceled or refused prompt, no keychain yet, and three ways to say it is locked.
        -128 | -25293 | -25291 | -25308 | -25315 | -25320 => Err(StoreError::Locked),
        _ => Err(StoreError::Failed),
    }
}

/// A CoreFoundation object this code must release.
struct Owned(CFTypeRef);

impl Owned {
    fn new(object: CFTypeRef) -> Result<Self> {
        if object.is_null() {
            Err(StoreError::Failed)
        } else {
            Ok(Self(object))
        }
    }

    fn text(text: &str) -> Result<Self> {
        // SAFETY: the pointer and length describe `text`, which is UTF-8 and is copied.
        Self::new(unsafe {
            CFStringCreateWithBytes(
                kCFAllocatorDefault,
                text.as_ptr(),
                text.len() as isize,
                kCFStringEncodingUTF8,
                0,
            )
        } as CFTypeRef)
    }

    fn data(bytes: &[u8]) -> Result<Self> {
        // SAFETY: the pointer and length describe `bytes`, which are copied.
        Self::new(
            unsafe { CFDataCreate(kCFAllocatorDefault, bytes.as_ptr(), bytes.len() as isize) }
                as CFTypeRef,
        )
    }

    /// The dictionary retains its keys and values.
    fn dictionary(pairs: &[(CFStringRef, CFTypeRef)]) -> Result<Self> {
        let keys: Vec<_> = pairs.iter().map(|pair| pair.0 as CFTypeRef).collect();
        let values: Vec<_> = pairs.iter().map(|pair| pair.1).collect();
        // SAFETY: both arrays hold `pairs.len()` live CoreFoundation objects, and the callbacks
        // are the ones for such objects.
        Self::new(unsafe {
            CFDictionaryCreate(
                kCFAllocatorDefault,
                keys.as_ptr(),
                values.as_ptr(),
                pairs.len() as isize,
                &kCFTypeDictionaryKeyCallBacks,
                &kCFTypeDictionaryValueCallBacks,
            )
        } as CFTypeRef)
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: `new` rejected null, and this is the one reference this value owns.
        unsafe { CFRelease(self.0) }
    }
}

pub(crate) struct Keychain {
    data_protection: bool,
    #[cfg(test)]
    only: tests::Private,
}

/// Whether the app's signature names it. If macOS can't say, assume it does: the wrong answer then
/// fails instead of choosing the weaker keychain.
fn has_application_identifier() -> bool {
    // SAFETY: a null allocator selects the default one.
    let task = Owned::new(unsafe { SecTaskCreateFromSelf(ptr::null()) });
    let (Ok(task), Ok(name)) = (task, Owned::text("com.apple.application-identifier")) else {
        return true;
    };
    // SAFETY: both arguments are live, and a null `error` declines the details.
    let value =
        unsafe { SecTaskCopyValueForEntitlement(task.0, name.0 as CFStringRef, ptr::null_mut()) };
    Owned::new(value).is_ok()
}

impl Keychain {
    #[cfg(not(test))]
    pub(crate) fn system() -> Self {
        Self {
            data_protection: has_application_identifier(),
        }
    }

    /// Name one item, plus whatever else the call needs.
    fn item(&self, key: &str, more: &[(CFStringRef, CFTypeRef)]) -> Result<Owned> {
        let (service, account) = (Owned::text(SERVICE)?, Owned::text(key)?);
        // SAFETY: these are constants exported by the system frameworks.
        let mut pairs = unsafe {
            vec![
                (kSecClass, kSecClassGenericPassword as CFTypeRef),
                (kSecAttrService, service.0),
                (kSecAttrAccount, account.0),
            ]
        };
        if self.data_protection {
            // SAFETY: as above.
            pairs.extend(unsafe {
                [
                    (kSecUseDataProtectionKeychain, kCFBooleanTrue as CFTypeRef),
                    (kSecAttrSynchronizable, kCFBooleanFalse as CFTypeRef),
                ]
            });
        }
        pairs.extend_from_slice(more);
        Owned::dictionary(&pairs)
    }

    /// Name one item that should already exist.
    fn find(&self, key: &str, more: &[(CFStringRef, CFTypeRef)]) -> Result<Owned> {
        #[cfg(test)]
        let more = &[more, &[self.only.search()]].concat();
        self.item(key, more)
    }

    fn update(&self, key: &str, data: &Owned) -> Result<OSStatus> {
        let query = self.find(key, &[])?;
        // SAFETY: a constant exported by the framework.
        let changes = Owned::dictionary(&[(unsafe { kSecValueData }, data.0)])?;
        // SAFETY: both dictionaries are live for the call.
        Ok(unsafe { SecItemUpdate(query.0, changes.0) })
    }

    fn add(&self, key: &str, data: &Owned) -> Result<OSStatus> {
        let label = Owned::text(LABEL)?;
        // SAFETY: constants exported by the framework.
        let mut more = unsafe { vec![(kSecValueData, data.0), (kSecAttrLabel, label.0)] };
        if self.data_protection {
            // SAFETY: as above.
            more.push(unsafe {
                (
                    kSecAttrAccessible,
                    kSecAttrAccessibleWhenUnlockedThisDeviceOnly as CFTypeRef,
                )
            });
        }
        #[cfg(test)]
        more.push(self.only.target());
        let attributes = self.item(key, &more)?;
        // SAFETY: the dictionary is live, and a null result declines a reference.
        Ok(unsafe { SecItemAdd(attributes.0, ptr::null_mut()) })
    }
}

impl SecretStore for Keychain {
    fn load(&self, key: &str) -> Result<Option<SecretBytes>> {
        // SAFETY: constants exported by the system frameworks.
        let query = self.find(key, &unsafe {
            [
                (kSecReturnData, kCFBooleanTrue as CFTypeRef),
                (kSecMatchLimit, kSecMatchLimitOne as CFTypeRef),
            ]
        })?;
        let mut found = ptr::null();
        // SAFETY: the query is live, and `found` receives one retained object on success.
        let status = unsafe { SecItemCopyMatching(query.0, &mut found) };
        if status == NOT_FOUND {
            return Ok(None);
        }
        check(status)?;
        let found = Owned::new(found)?;
        // SAFETY: `found` is live, and its type is checked before it is read as data. The bytes
        // are copied before it is released.
        let bytes = unsafe {
            if CFGetTypeID(found.0) != CFDataGetTypeID() {
                return Err(StoreError::Failed);
            }
            let length = usize::try_from(CFDataGetLength(found.0.cast())).unwrap_or_default();
            let start = CFDataGetBytePtr(found.0.cast());
            // Nothing empty is ever saved.
            if start.is_null() || length == 0 {
                return Err(StoreError::Failed);
            }
            std::slice::from_raw_parts(start, length).to_vec()
        };
        Ok(Some(SecretBytes::new(bytes)))
    }

    fn save(&self, key: &str, value: &SecretBytes) -> Result<()> {
        let data = Owned::data(value.expose())?;
        // Updating in place keeps the old record until the new one is committed.
        let mut status = self.update(key, &data)?;
        if status == NOT_FOUND {
            status = self.add(key, &data)?;
            if status == DUPLICATE {
                // Another process added it in between.
                status = self.update(key, &data)?;
            }
        }
        check(status)
    }

    fn remove(&self, key: &str) -> Result<()> {
        let query = self.find(key, &[])?;
        // SAFETY: the query is live, and names exactly one item.
        match unsafe { SecItemDelete(query.0) } {
            NOT_FOUND => Ok(()),
            status => check(status),
        }
    }
}

#[cfg(test)]
mod tests;
