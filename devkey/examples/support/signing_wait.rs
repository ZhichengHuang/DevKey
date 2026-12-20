//! Wait only on the operator-selected file. There is no desktop, credential,
//! identity, signing or subprocess access here. A successful wait is a
//! metadata observation, never a reason to replay an interrupted operation.
use super::{SigningProbe, keychain::State, pause};
use serde_json::{Value, json};
use std::time::Duration;

const POLL: Duration = Duration::from_millis(500);
const LOST: &str = "无法持续核实独立签名钥匙串。请检查构建用户、配置和文件状态。";
const TIMEOUT: &str = "等待签名钥匙串超时。请由本人核对原构建会话，勿自动重试签名。";

pub(super) struct SigningWait {
    deadline: Duration,
    last_start: Duration,
    last_end: Duration,
    clear: Option<Duration>,
}

pub(super) fn report() -> Value {
    json!({"signingKeychain":"unlocked","signingTested":false,"resumeAllowed":false})
}

fn now() -> Option<Duration> {
    devkey::continuous_time().ok()
}

impl SigningWait {
    pub(super) fn start(seconds: u64) -> Result<Self, &'static str> {
        Self::new(seconds, now())
    }
    fn new(seconds: u64, start: Option<Duration>) -> Result<Self, &'static str> {
        let start = start.ok_or(LOST)?;
        Ok(Self {
            deadline: start
                .checked_add(Duration::from_secs(seconds))
                .ok_or(LOST)?,
            last_start: start,
            last_end: start,
            clear: None,
        })
    }

    pub(super) fn poll(
        &mut self,
        probe: &mut SigningProbe,
    ) -> Result<Option<Duration>, &'static str> {
        self.step(now, || probe.read())
    }

    fn step(
        &mut self,
        mut clock: impl FnMut() -> Option<Duration>,
        read: impl FnOnce() -> State,
    ) -> Result<Option<Duration>, &'static str> {
        let begin = clock().ok_or(LOST)?;
        if begin >= self.deadline {
            return Err(TIMEOUT);
        }
        if begin < self.last_end || begin.saturating_sub(self.last_start) > pause::GAP {
            return Err(LOST);
        }
        let state = read();
        let end = clock().ok_or(LOST)?;
        if end >= self.deadline {
            return Err(TIMEOUT);
        }
        if end < begin || end.saturating_sub(self.last_start) > pause::GAP {
            return Err(LOST);
        }
        match state {
            State::Locked => self.clear = None,
            State::Unlocked => {
                // Do not count time spent inside either boundary read.
                if begin.saturating_sub(*self.clear.get_or_insert(end)) >= pause::STABLE {
                    return Ok(None);
                }
            }
            State::Unavailable | State::NotSelected | State::Invalid => return Err(LOST),
        }
        self.last_start = begin;
        self.last_end = end;
        Ok(Some(POLL.min(self.deadline - end)))
    }
}

pub(super) fn run(seconds: u64) -> Result<(), &'static str> {
    pause::operator()?;
    let mut wait = SigningWait::start(seconds)?;
    let mut probe = SigningProbe::configured();
    while let Some(delay) = wait.poll(&mut probe)? {
        std::thread::sleep(delay);
    }
    println!("{}", report());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn step(
        w: &mut SigningWait,
        begin: u64,
        end: u64,
        state: State,
    ) -> Result<Option<Duration>, &'static str> {
        let mut ticks = [begin, end].into_iter();
        w.step(|| ticks.next().map(Duration::from_millis), || state)
    }
    fn wait() -> SigningWait {
        SigningWait::new(10, Some(Duration::ZERO)).unwrap()
    }

    #[test]
    fn relock_restarts_stability_without_extending_the_deadline() {
        let mut w = wait();
        for (time, state) in [
            (0, State::Locked),
            (500, State::Unlocked),
            (1500, State::Unlocked),
            (2000, State::Locked),
            (2500, State::Unlocked),
            (3500, State::Unlocked),
            (4500, State::Unlocked),
        ] {
            assert_eq!(step(&mut w, time, time + 10, state), Ok(Some(POLL)));
        }
        assert_eq!(step(&mut w, 4510, 4530, State::Unlocked), Ok(None));
        assert_eq!(
            report(),
            json!({"signingKeychain":"unlocked","signingTested":false,"resumeAllowed":false})
        );
        let mut w = wait();
        for time in (0..=9000).step_by(1000) {
            assert_eq!(step(&mut w, time, time, State::Locked), Ok(Some(POLL)));
        }
        assert_eq!(
            step(&mut w, 9700, 9800, State::Unlocked),
            Ok(Some(Duration::from_millis(200)))
        );
        assert_eq!(step(&mut w, 9930, 10000, State::Unlocked), Err(TIMEOUT));
        assert_eq!(
            w.step(|| Some(Duration::from_secs(10)), || panic!()),
            Err(TIMEOUT)
        );
    }

    #[test]
    fn failures_and_sleep_never_count_as_a_stable_keychain() {
        for state in [State::Unavailable, State::Invalid, State::NotSelected] {
            let mut w = wait();
            assert_eq!(step(&mut w, 0, 0, State::Unlocked), Ok(Some(POLL)));
            assert_eq!(step(&mut w, 500, 530, state), Err(LOST));
        }
        for (a, b) in [(2001, 2001), (500, 2001), (700, 699), (109, 111)] {
            let mut w = wait();
            assert!(step(&mut w, 0, 110, State::Unlocked).is_ok());
            assert_eq!(step(&mut w, a, b, State::Unlocked), Err(LOST));
        }
        assert_eq!(wait().step(|| None, || panic!()), Err(LOST));
        assert!(SigningWait::new(10, Some(Duration::MAX)).is_err());
    }
}
