//! Difference between a clock that advances in sleep and an awake-only
//! clock. Neither clock is the user-adjustable calendar clock.
use anyhow::{Result, bail, ensure};
use std::time::Duration;

#[cfg(target_os = "macos")]
const CLOCKS: (libc::clockid_t, libc::clockid_t) =
    (libc::CLOCK_MONOTONIC_RAW, libc::CLOCK_UPTIME_RAW);
#[cfg(target_os = "linux")]
const CLOCKS: (libc::clockid_t, libc::clockid_t) = (libc::CLOCK_BOOTTIME, libc::CLOCK_MONOTONIC);

fn sample(id: libc::clockid_t) -> Result<Duration> {
    let mut ts = std::mem::MaybeUninit::<libc::timespec>::uninit();
    // SAFETY: clock_gettime initializes the timespec on success.
    ensure!(
        unsafe { libc::clock_gettime(id, ts.as_mut_ptr()) } == 0,
        "clock unavailable"
    );
    let ts = unsafe { ts.assume_init() };
    Ok(Duration::new(ts.tv_sec.try_into()?, ts.tv_nsec.try_into()?))
}

/// Monotonic elapsed time including sleep, for ephemeral diagnostics.
pub fn continuous_time() -> Result<Duration> {
    sample(CLOCKS.0)
}

pub(crate) fn suspended() -> Result<Duration> {
    // Bracket the awake sample so scheduling delays between the two
    // reads cannot be mistaken for a wake event.
    for _ in 0..3 {
        let before = sample(CLOCKS.0)?;
        let awake = sample(CLOCKS.1)?;
        let after = sample(CLOCKS.0)?;
        if matches!(after.checked_sub(before), Some(span) if span < Duration::from_millis(100)) {
            return Ok(after.saturating_sub(awake));
        }
    }
    bail!("unstable suspend clock")
}

pub(crate) fn changed(a: Duration, b: Duration) -> bool {
    a.abs_diff(b) > Duration::from_secs(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_clock_pair_is_readable_and_stable() {
        let a = suspended().unwrap();
        std::thread::sleep(Duration::from_millis(10));
        let b = suspended().unwrap();
        assert!(!changed(a, b));
        assert!(changed(a, a + Duration::from_secs(3)));
        assert!(changed(a + Duration::from_secs(3), a));
    }
}
