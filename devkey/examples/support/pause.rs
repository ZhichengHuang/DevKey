//! Diagnostic output for a paused build or UI test. Never handles input,
//! credentials, screen contents, target commands or approval decisions.
use super::locked;
use serde_json::{Value, json};
use std::time::Duration;

pub(super) const GAP: Duration = Duration::from_secs(2);
pub(super) const STABLE: Duration = Duration::from_secs(2);
pub(super) const POLL: Duration = Duration::from_millis(250);
const LOST: &str = "无法持续确认原控制台会话，请人工核对桌面。";
const TIMEOUT: &str = "等待已超时，请保持测试暂停并检查原桌面。";
const BASELINE: &str = "未观察到明确的初始锁屏标志，请人工核对桌面。";
const CLOCK: &str = "无法核对等待时间。";

pub(super) type Sample = Option<(u32, bool)>;

pub(super) fn operator() -> Result<u32, &'static str> {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        return Err("此工具需要 Apple Silicon Mac。");
    }
    // SAFETY: neither call takes pointers or mutates the process identity.
    let (uid, effective) = unsafe { (libc::getuid(), libc::geteuid()) };
    if uid == 0 || uid != effective {
        return Err("请用测试进程的普通用户运行，不要使用 sudo。");
    }
    Ok(uid)
}

#[cfg(target_os = "macos")]
pub(super) fn default_keychain() -> Option<bool> {
    use security_framework::os::macos::keychain::SecKeychain;
    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecKeychainGetStatus(chain: *const std::ffi::c_void, status: *mut u32) -> i32;
    }
    let _no_ui = SecKeychain::disable_user_interaction().ok()?;
    let mut flags = 0u32;
    // SAFETY: NULL selects the default file keychain. The out pointer is
    // valid for the call. No item lookups, unlocks or signing attempts.
    let code = unsafe { SecKeychainGetStatus(std::ptr::null(), &mut flags) };
    const UNLOCKED: u32 = 1; // kSecUnlockStateStatus
    (code == 0).then_some(flags & UNLOCKED != 0)
}

#[cfg(not(target_os = "macos"))]
pub(super) fn default_keychain() -> Option<bool> {
    None
}

fn screen_label(before: Sample, after: Sample) -> &'static str {
    match after {
        Some((_, true)) if before == after => "locked",
        Some((_, false)) if before == after => "noLockSignal",
        _ => "unknown",
    }
}

pub(super) fn screen_snapshot(before: Sample, after: Sample) -> Value {
    json!({"screen":screen_label(before,after),"uiTested":false,"resumeAllowed":false})
}

pub(super) fn snapshot(before: Sample, unlocked: Option<bool>, after: Sample) -> Value {
    let screen = screen_label(before, after);
    let chain = match unlocked {
        Some(true) => "unlocked",
        Some(false) => "locked",
        None => "unknown",
    };
    json!({"screen":screen, "defaultFileKeychain":chain, "signingTested":false, "uiTested":false})
}

pub(super) fn status() -> Result<(), &'static str> {
    let uid = operator()?;
    let before = locked::current(uid);
    let chain = default_keychain();
    println!("{}", snapshot(before, chain, locked::current(uid)));
    Ok(())
}

// Time brackets include every OS query. Do not carry a partial clear
// interval across a re-lock, a sleep gap or an audit session change.
pub(super) struct Tracker {
    deadline: Duration,
    last_start: Duration,
    last_end: Duration,
    session: Option<u32>,
    clear: Option<Duration>,
}

impl Tracker {
    pub(super) fn new(limit: Duration, start: Option<Duration>) -> Result<Self, &'static str> {
        let start = start.ok_or(CLOCK)?;
        Ok(Self {
            deadline: start.checked_add(limit).ok_or(CLOCK)?,
            last_start: start,
            last_end: start,
            session: None,
            clear: None,
        })
    }

    // Some(delay) requests another sample. None means stable absence of
    // the lock signal, never permission to send input to this desktop.
    pub(super) fn poll(
        &mut self,
        mut now: impl FnMut() -> Option<Duration>,
        mut sample: impl FnMut() -> Sample,
    ) -> Result<Option<Duration>, &'static str> {
        let begin = now().ok_or(CLOCK)?;
        if begin >= self.deadline {
            return Err(TIMEOUT);
        }
        let (id, locked) = sample().ok_or(LOST)?;
        let end = now().ok_or(CLOCK)?;
        if end >= self.deadline {
            return Err(TIMEOUT);
        }
        if begin < self.last_end || end < begin || end.saturating_sub(self.last_start) > GAP {
            return Err(LOST);
        }
        if self.session.is_none() && !locked {
            return Err(BASELINE);
        }
        if *self.session.get_or_insert(id) != id {
            return Err(LOST);
        }
        if locked {
            self.clear = None;
        } else if begin.saturating_sub(*self.clear.get_or_insert(end)) >= STABLE {
            return Ok(None);
        }
        self.last_start = begin;
        self.last_end = end;
        Ok(Some(POLL.min(self.deadline - end)))
    }
}

fn track(
    limit: Duration,
    mut now: impl FnMut() -> Option<Duration>,
    mut sample: impl FnMut() -> Sample,
    mut sleep: impl FnMut(Duration),
) -> Result<(), &'static str> {
    let mut tracker = Tracker::new(limit, now())?;
    while let Some(delay) = tracker.poll(&mut now, &mut sample)? {
        sleep(delay);
    }
    Ok(())
}

pub(super) fn wait(seconds: u64) -> Result<(), &'static str> {
    let uid = operator()?;
    track(
        Duration::from_secs(seconds),
        || devkey::continuous_time().ok(),
        || locked::current(uid),
        std::thread::sleep,
    )?;
    println!("{}", json!({"screen":"lockSignalCleared","uiTested":false}));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const LOCK: Sample = Some((918273, true));
    const CLEAR: Sample = Some((918273, false));

    #[test]
    fn independent_screen_and_keychain_reports_never_imply_readiness() {
        for (before, after, screen) in [
            (LOCK, LOCK, "locked"),
            (CLEAR, CLEAR, "noLockSignal"),
            (LOCK, CLEAR, "unknown"),
            (CLEAR, Some((2, false)), "unknown"),
            (None, None, "unknown"),
            (None, LOCK, "unknown"),
        ] {
            for (state, chain) in [
                (Some(false), "locked"),
                (Some(true), "unlocked"),
                (None, "unknown"),
            ] {
                assert_eq!(
                    snapshot(before, state, after),
                    json!({"screen":screen,"defaultFileKeychain":chain,"signingTested":false,"uiTested":false})
                );
            }
        }
    }

    fn run(mut sample: impl FnMut(u64) -> Sample) -> (Result<(), &'static str>, u64) {
        let time = Cell::new(Duration::ZERO);
        let elapsed = || time.get().as_millis() as u64;
        let result = track(
            Duration::from_secs(10),
            || Some(time.get()),
            || sample(elapsed()),
            |interval| time.set(time.get() + interval),
        );
        (result, elapsed())
    }

    #[test]
    fn wait_needs_initial_lock_and_stable_clear_in_the_same_session() {
        assert_eq!(run(|_| CLEAR), (Err(BASELINE), 0));
        assert_eq!(run(|_| LOCK), (Err(TIMEOUT), 10000));
        assert_eq!(
            run(|ms| if ms < 8000 { LOCK } else { CLEAR }).0,
            Err(TIMEOUT)
        );
        assert_eq!(
            run(|ms| if ms == 0 || ms == 2000 { LOCK } else { CLEAR }),
            (Ok(()), 4250)
        );
        for changed in [Some((2, false)), Some((2, true)), None] {
            assert_eq!(
                run(|ms| match ms {
                    0 => LOCK,
                    2250 => changed,
                    _ => CLEAR,
                }),
                (Err(LOST), 2250)
            );
        }
    }

    #[test]
    fn timeouts_include_os_calls_and_reject_suspension_or_clock_failure() {
        for (ms, error) in [
            (Some(11000), TIMEOUT),
            (Some(3001), LOST),
            (Some(999), LOST),
            (None, CLOCK),
        ] {
            let mut times = [Some(1000), Some(1000), ms].into_iter();
            assert_eq!(
                track(
                    Duration::from_secs(10),
                    || times.next().unwrap().map(Duration::from_millis),
                    || LOCK,
                    |_| panic!()
                ),
                Err(error)
            );
        }
    }
}
