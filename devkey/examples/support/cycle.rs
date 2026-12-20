//! Compare three local metadata snapshots from one manually locked session.
//! Not an MCP endpoint. A partial cycle must never print a report.
use super::{SigningProbe, keychain::State, locked, pause};
use serde_json::{Value, json};
use std::time::Duration;

const INTERRUPTED: &str = "无法持续确认原桌面，请检查是否睡眠、切换用户或采样中断。没有生成报告。";
const CHANGED: &str = "检测期间锁屏状态变化。请从原桌面重新开始，延长锁屏时间并只解锁一次。";
const INVALID: &str = "独立签名钥匙串无效或文件已变化。请检查 DEVKEY_SIGNING_KEYCHAIN。";
const TIMEOUT: &str = "没有在规定时间内观察到锁屏和原会话恢复。没有生成报告。";

#[derive(Clone, Copy)]
struct Keys {
    default: Option<bool>,
    signing: State,
}

impl Keys {
    fn report(self) -> Value {
        let default = match self.default {
            Some(true) => "unlocked",
            Some(false) => "locked",
            None => "unknown",
        };
        json!({"defaultFileKeychain":default,"signingKeychain":self.signing})
    }
}

fn compare(
    hold: Duration,
    mut now: impl FnMut() -> Option<Duration>,
    mut sample: impl FnMut() -> pause::Sample,
    mut keys: impl FnMut() -> Keys,
    prompt: impl FnOnce(),
    mut sleep: impl FnMut(Duration),
) -> Result<Value, &'static str> {
    let start = now().ok_or(INTERRUPTED)?;
    let mut last_start = start;
    let mut last_end = start;
    let mut session = None;
    let deadline = |at: Duration, span| at.checked_add(span).ok_or(INTERRUPTED);
    // Bracket the file queries with *both* console and continuous-clock
    // reads. Never label a result from a different session or phase.
    let mut read = |limit: Duration, measure: Option<bool>| {
        let begin = now().ok_or(INTERRUPTED)?;
        if begin >= limit {
            return Err(TIMEOUT);
        }
        if begin < last_end || begin - last_start > pause::GAP {
            return Err(INTERRUPTED);
        }
        let current = sample().ok_or(INTERRUPTED)?;
        if *session.get_or_insert(current.0) != current.0 {
            return Err(INTERRUPTED);
        }
        let snapshot = if let Some(expected) = measure {
            if current.1 != expected {
                return Err(CHANGED);
            }
            let value = keys();
            if sample() != Some(current) {
                return Err(CHANGED);
            }
            if value.signing == State::Invalid {
                return Err(INVALID);
            }
            Some(value)
        } else {
            None
        };
        let end = now().ok_or(INTERRUPTED)?;
        if end >= limit {
            return Err(TIMEOUT);
        }
        if end < begin || end - last_start > pause::GAP {
            return Err(INTERRUPTED);
        }
        last_start = begin;
        last_end = end;
        Ok((begin, end, current.1, snapshot))
    };
    let (_, ready, _, before) = read(deadline(start, pause::GAP)?, Some(false))?;
    prompt();
    let enter = deadline(ready, Duration::from_secs(45))?;
    let locked_at = loop {
        sleep(pause::POLL);
        let (_, end, locked, _) = read(enter, None)?;
        if locked {
            break end;
        }
    };
    let target = deadline(locked_at, hold)?;
    let limit = deadline(target, Duration::from_secs(300))?;
    loop {
        sleep(pause::POLL);
        let (begin, _, locked, _) = read(limit, None)?;
        if !locked {
            return Err(CHANGED);
        }
        if begin >= target {
            break;
        }
    }
    let (_, _, _, during) = read(limit, Some(true))?;
    let mut cleared = None;
    loop {
        sleep(pause::POLL);
        let (begin, end, locked, _) = read(limit, None)?;
        if !locked {
            if begin.saturating_sub(*cleared.get_or_insert(end)) >= pause::STABLE {
                break;
            }
        } else if cleared.is_some() {
            return Err(CHANGED);
        }
    }
    let (_, _, _, after) = read(limit, Some(false))?;
    Ok(json!({
        "beforeLock":before.ok_or(INTERRUPTED)?.report(),
        "whileLocked":during.ok_or(INTERRUPTED)?.report(),
        "afterClear":after.ok_or(INTERRUPTED)?.report(),
        "signingTested":false, "uiTested":false, "resumeAllowed":false
    }))
}

// Only describe observations. The active signing identity might live elsewhere.
fn guidance(report: &Value, field: &str) -> &'static str {
    let states = ["beforeLock", "whileLocked", "afterClear"]
        .map(|stage| report[stage][field].as_str().unwrap_or("unknown"));
    match states {
        ["notSelected", "notSelected", "notSelected"] => {
            "未指定独立文件。如有专用钥匙串，请核对构建环境后再测。"
        }
        [_, _, "locked"] => "原会话锁屏信号已消失，但文件仍锁定。请本人检查钥匙串访问。",
        ["locked", _, _] => "锁屏前文件已锁定。先检查打包用户和钥匙串设置。",
        ["unlocked", "locked", "unlocked"] => {
            "仅在锁屏期间的采样看到文件锁定。请核对自动锁定设置和实际签名时间。"
        }
        ["unlocked", "unlocked", "unlocked"] => {
            "三次均未见文件锁定。如签名失败，请核对私钥访问提示和构建用户。"
        }
        _ => "读数不完整，无法判断锁定变化。请人工核对。",
    }
}

pub(super) fn run(seconds: u64) -> Result<(), &'static str> {
    super::terminal::require_terminal()?;
    let uid = pause::operator()?;
    let mut probe = SigningProbe::configured();
    let report = compare(
        Duration::from_secs(seconds),
        || devkey::continuous_time().ok(),
        || locked::current(uid),
        || Keys {
            default: pause::default_keychain(),
            signing: probe.read(),
        },
        || {
            eprintln!(
                "请在 45 秒内按 Control + Command + Q，看到锁屏后等待约 {} 秒，再由本人解锁原会话。请保持唤醒，不要切换用户。",
                seconds + 5
            )
        },
        std::thread::sleep,
    )?;
    println!("{report}");
    eprintln!("默认文件 · {}", guidance(&report, "defaultFileKeychain"));
    eprintln!("独立签名文件 · {}", guidance(&report, "signingKeychain"));
    eprintln!("仅检查文件状态，未签名或验证窗口。请先核对实际使用的钥匙串和桌面。");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn simulate(
        mut sensor: impl FnMut(u64) -> pause::Sample,
        mut read: impl FnMut(u64, &Cell<u64>) -> Keys,
    ) -> Result<Value, &'static str> {
        let time = Cell::new(0);
        compare(
            Duration::from_secs(10),
            || Some(Duration::from_millis(time.get())),
            || sensor(time.get()),
            || read(time.get(), &time),
            || (),
            |delay| time.set(time.get() + delay.as_millis() as u64),
        )
    }

    const AVAILABLE: Keys = Keys {
        default: Some(true),
        signing: State::Unlocked,
    };
    fn console(ms: u64) -> pause::Sample {
        Some((908172, (1000..16000).contains(&ms)))
    }

    #[test]
    fn three_readings_distinguish_file_states_without_claiming_signing_or_ui_access() {
        let mut reads = Vec::new();
        let report = simulate(console, |ms, _| {
            reads.push(ms);
            Keys {
                default: Some(ms != 11000),
                signing: if ms == 0 {
                    State::Unlocked
                } else {
                    State::Locked
                },
            }
        })
        .unwrap();
        assert_eq!(reads, [0, 11000, 18000]);
        assert_eq!(
            report,
            json!({
                "beforeLock":{"defaultFileKeychain":"unlocked","signingKeychain":"unlocked"},
                "whileLocked":{"defaultFileKeychain":"locked","signingKeychain":"locked"},
                "afterClear":{"defaultFileKeychain":"unlocked","signingKeychain":"locked"},
                "signingTested":false, "uiTested":false, "resumeAllowed":false
            })
        );
        assert!(guidance(&report, "signingKeychain").contains("仍锁定"));
        assert!(guidance(&report, "defaultFileKeychain").contains("仅在锁屏期间"));
        let partial = simulate(console, |_, _| Keys {
            default: None,
            signing: State::NotSelected,
        })
        .unwrap();
        assert!(guidance(&partial, "signingKeychain").contains("未指定"));
        assert!(guidance(&partial, "defaultFileKeychain").contains("读数不完整"));
        assert_eq!(partial["whileLocked"]["defaultFileKeychain"], "unknown");
    }

    #[test]
    fn changed_session_short_lock_relock_and_timeouts_never_return_a_partial_report() {
        for at in [500, 1000, 7000, 11000, 15500, 16000, 18000] {
            for changed in [None, Some((123, true)), Some((123, false))] {
                assert_eq!(
                    simulate(
                        |ms| if ms == at { changed } else { console(ms) },
                        |_, _| AVAILABLE
                    ),
                    Err(INTERRUPTED)
                );
            }
        }
        for at in [0, 2500, 11000, 16750, 18000] {
            assert_eq!(
                simulate(
                    |ms| console(ms).map(|(id, v)| (id, v ^ (ms == at))),
                    |_, _| AVAILABLE
                ),
                Err(CHANGED)
            );
        }
        for lock_at in [45000, 1000] {
            assert_eq!(
                simulate(|ms| Some((908172, ms >= lock_at)), |_, _| AVAILABLE),
                Err(TIMEOUT)
            );
        }
    }

    #[test]
    fn each_metadata_read_is_bracketed_by_session_file_and_clock_checks() {
        for at in [0, 11000, 18000] {
            let changed = Cell::new(false);
            assert_eq!(
                simulate(
                    |ms| if changed.get() { None } else { console(ms) },
                    |ms, _| {
                        changed.set(at == ms);
                        AVAILABLE
                    }
                ),
                Err(CHANGED)
            );
            assert_eq!(
                simulate(console, |ms, _| if ms == at {
                    Keys {
                        signing: State::Invalid,
                        ..AVAILABLE
                    }
                } else {
                    AVAILABLE
                }),
                Err(INVALID)
            );
            for jump in [0, 3000] {
                if at == 0 && jump == 0 {
                    continue;
                }
                // Alter only the clock, not the bracketed console reading.
                let frozen = Cell::new(None);
                let result = simulate(
                    |ms| console(frozen.get().unwrap_or(ms)),
                    |ms, clock| {
                        if ms == at {
                            frozen.set(Some(ms));
                            clock.set(if jump == 0 { 0 } else { ms + jump });
                        }
                        AVAILABLE
                    },
                );
                assert_eq!(result, Err(if at == 0 { TIMEOUT } else { INTERRUPTED }));
            }
        }
    }
}
