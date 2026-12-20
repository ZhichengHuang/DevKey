// Shared read-only console sensor. Include in ordinary-user clients only.
#[derive(Clone, Copy, PartialEq)]
struct Console {
    uid: u32,
    session: u32,
}
#[derive(Clone, Copy)]
struct Reading {
    console: Console,
    locked: bool,
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use core_foundation::{
        base::{CFType, TCFType},
        boolean::CFBoolean,
        dictionary::{CFDictionary, CFDictionaryRef},
        number::CFNumber,
        string::CFString,
    };

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGSessionCopyCurrentDictionary() -> CFDictionaryRef;
    }

    fn decode(session: &CFDictionary<CFString, CFType>) -> Option<Reading> {
        let number = |name: &str| -> Option<u32> {
            let n = session.find(CFString::new(name))?.downcast::<CFNumber>()?;
            n.to_i64()?.try_into().ok()
        };
        let flag = |name: &str| -> Option<bool> {
            Some(
                session
                    .find(CFString::new(name))?
                    .downcast::<CFBoolean>()?
                    .into(),
            )
        };
        if !flag("kCGSSessionOnConsoleKey")? || !flag("kCGSSessionLoginDoneKey")? {
            return None;
        }
        // The screen-lock hint is commonly absent on an unlocked desktop.
        // Never infer a lock from a missing value, screen blanking or logout.
        let key = "CGSSessionScreenIsLocked";
        let locked = if session.contains_key(&CFString::new(key)) {
            flag(key)?
        } else {
            false
        };
        Some(Reading {
            console: Console {
                uid: number("kCGSSessionUserIDKey")?,
                session: number("kCGSSessionAuditIDKey")?,
            },
            locked,
        })
    }

    pub(super) fn read() -> Option<Reading> {
        // SAFETY: the public CoreGraphics Copy function returns either a null
        // pointer or an owned CF dictionary with CFString keys and CF values.
        let raw = unsafe { CGSessionCopyCurrentDictionary() };
        if raw.is_null() {
            return None;
        }
        let session = unsafe { CFDictionary::wrap_under_create_rule(raw) };
        decode(&session)
    }

    #[test]
    fn session_dictionary_requires_explicit_typed_lock_and_console() {
        let pairs = [
            ("kCGSSessionUserIDKey", CFNumber::from(501).as_CFType()),
            ("kCGSSessionAuditIDKey", CFNumber::from(1001).as_CFType()),
            (
                "kCGSSessionOnConsoleKey",
                CFBoolean::true_value().as_CFType(),
            ),
            (
                "kCGSSessionLoginDoneKey",
                CFBoolean::true_value().as_CFType(),
            ),
        ];
        let mut values = pairs.map(|(k, v)| (CFString::new(k), v)).to_vec();
        let parse = |rows: &[_]| decode(&CFDictionary::from_CFType_pairs(rows));
        assert!(!parse(&values).unwrap().locked);
        values.push((
            CFString::new("CGSSessionScreenIsLocked"),
            CFBoolean::true_value().as_CFType(),
        ));
        assert!(parse(&values).unwrap().locked);
        for i in 0..4 {
            let mut invalid = values.clone();
            invalid.remove(i);
            assert!(parse(&invalid).is_none());
        }
        values[4].1 = CFNumber::from(1).as_CFType();
        assert!(parse(&values).is_none());
        values[4].1 = CFBoolean::true_value().as_CFType();
        values[2].1 = CFBoolean::false_value().as_CFType();
        assert!(parse(&values).is_none());
    }
}

#[cfg(target_os = "macos")]
use mac::read;
#[cfg(not(target_os = "macos"))]
fn read() -> Option<Reading> {
    None
}

// Do not expose another user's state. The audit session identifier stays
// in memory so the caller can reject switches even within the same account.
fn owned(reading: Option<Reading>, uid: u32) -> Option<(u32, bool)> {
    let r = reading?;
    (uid != 0 && r.console.uid == uid && r.console.session != 0)
        .then_some((r.console.session, r.locked))
}

pub(super) fn current(uid: u32) -> Option<(u32, bool)> {
    owned(read(), uid)
}

#[test]
fn owner_check_hides_foreign_and_invalid_consoles() {
    let sample = |uid, session| {
        Some(Reading {
            console: Console { uid, session },
            locked: true,
        })
    };
    assert_eq!(owned(sample(501, 7), 501), Some((7, true)));
    assert_eq!(owned(sample(502, 7), 501), None);
    assert_eq!(owned(sample(501, 0), 501), None);
    assert_eq!(owned(sample(0, 7), 0), None);
    assert_eq!(owned(None, 501), None);
}
