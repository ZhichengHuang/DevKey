//! Shared monotonic sampling window for signing observers and opt-in packaging.
//! Only the caller may read a file or look up an identity.
use super::State;
use std::time::Duration;

const STABLE: Duration = Duration::from_secs(2);
const GAP: Duration = Duration::from_secs(2);
pub(super) const POLL: Duration = Duration::from_millis(500);
pub(super) const LOST: &str = "无法持续核实所选签名钥匙串。请检查构建用户、配置和文件状态。";
pub(crate) const TIMEOUT: &str = "等待签名钥匙串超时。请由本人核对原构建会话，勿自动重试签名。";

pub(crate) struct SigningWait {
    deadline: Duration,
    last_start: Duration,
    last_end: Duration,
    clear: Option<Duration>,
}

impl SigningWait {
    pub(crate) fn new(seconds: u64, start: Option<Duration>) -> Result<Self, &'static str> {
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

    pub(crate) fn step(
        &mut self,
        mut clock: impl FnMut() -> Option<Duration>,
        read: impl FnOnce() -> State,
    ) -> Result<Option<Duration>, &'static str> {
        let begin = clock().ok_or(LOST)?;
        if begin >= self.deadline {
            return Err(TIMEOUT);
        }
        if begin < self.last_end || begin.saturating_sub(self.last_start) > GAP {
            return Err(LOST);
        }
        let state = read();
        let end = clock().ok_or(LOST)?;
        if end >= self.deadline {
            return Err(TIMEOUT);
        }
        if end < begin || end.saturating_sub(self.last_start) > GAP {
            return Err(LOST);
        }
        match state {
            State::Locked => self.clear = None,
            State::Unlocked => {
                // Do not count time spent inside either boundary read.
                if begin.saturating_sub(*self.clear.get_or_insert(end)) >= STABLE {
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
