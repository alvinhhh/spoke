//! Profile startup spans several connections. Report where an open stopped
//! without returning filesystem paths, query text or database error messages.
use std::cell::Cell;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Step {
    Input = 1,
    Directory = 2,
    LockFile = 3,
    InUse = 4,
    Catalog = 5,
    Mailbox = 6,
    Schema = 7,
    Recovery = 8,
    Sample = 9,
    Startup = 10,
    Readers = 11,
    Internal = 12,
}

#[derive(Clone, Copy)]
pub struct Failure {
    pub step: Step,
    pub sqlite_code: i32,
}

thread_local! {
    // Only the synchronous open call observes this slot. No error, key or
    // handle is carried to a later request on the same worker.
    static ACTIVE: Cell<Option<Failure>> = const { Cell::new(None) };
}

pub fn capture<T>(open: impl FnOnce() -> Option<T>) -> Result<T, Failure> {
    struct Restore(Option<Failure>);
    impl Drop for Restore {
        fn drop(&mut self) {
            ACTIVE.set(self.0);
        }
    }
    let start = Failure {
        step: Step::Input,
        sqlite_code: 0,
    };
    let _scope = Restore(ACTIVE.replace(Some(start)));
    open().ok_or_else(|| ACTIVE.get().unwrap_or(start))
}

pub fn at(step: Step) {
    if ACTIVE.get().is_some() {
        ACTIVE.set(Some(Failure {
            step,
            sqlite_code: 0,
        }));
    }
}

pub(crate) fn database(error: &rusqlite::Error) {
    if let Some(failure) = ACTIVE.get() {
        ACTIVE.set(Some(Failure {
            sqlite_code: error.sqlite_error().map_or(0, |sql| sql.extended_code),
            ..failure
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capture_is_local_to_each_call_and_thread_even_after_unwinding() {
        assert!(ACTIVE.get().is_none());
        let failure = capture::<()>(|| {
            at(Step::Catalog);
            std::thread::spawn(|| {
                assert!(ACTIVE.get().is_none());
                let failure = capture::<()>(|| None).unwrap_err();
                assert_eq!(failure.step, Step::Input);
            })
            .join()
            .unwrap();
            let _ = std::panic::catch_unwind(|| {
                capture::<()>(|| {
                    at(Step::Mailbox);
                    panic!("test");
                })
            });
            None
        })
        .unwrap_err();
        assert_eq!(failure.step, Step::Catalog);
        assert!(ACTIVE.get().is_none());
    }
}
