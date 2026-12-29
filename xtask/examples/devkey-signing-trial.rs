//! One operator-initiated codesign dry run. Deliberately separate from MCP,
//! unattended packaging, the privileged helper and the visibility probe.
#[allow(dead_code)]
#[path = "../../devkey/src/clock.rs"]
mod clock;
#[path = "../../devkey/console.rs"]
mod console;
#[allow(dead_code)]
#[path = "../src/signing.rs"]
mod signing;

use serde::Serialize;
use signing::{IdentityIssue, Keychain, QueryIssue, State, failure::Diagnostic};
use std::{
    env,
    io::{self, BufRead, IsTerminal, Read},
    process::ExitCode,
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

const HELP: &str = "DevKey · 由本人在 Apple Silicon Mac 的构建账户前台终端试签一次
./devkey-signing-trial mac [--on-lock]  使用 DEVKEY_MAC_IDENTITY
./devkey-signing-trial ios [--on-lock]  使用 DEVKEY_IOS_IDENTITY
先设置 DEVKEY_SIGNING_KEYCHAIN 绝对路径与完整身份名称。仅使用指定文件。
默认在未观察到锁屏时测试。--on-lock 在提示后等你按 Control-Command-Q 锁屏。
codesign --dryrun 会请求使用真实私钥，可能显示系统提示。仅测试固定临时文本。
不会解锁、修改钥匙串配置、保存签名或启动打包。不要在此输入密码。";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Issue {
    Unsupported,
    ForegroundRequired,
    InvalidLabel,
    KeychainNotSelected,
    KeychainUnavailable,
    KeychainLocked,
    IdentityMissing,
    IdentityAmbiguous,
    LookupFailed,
    LookupTimeout,
    InteractionBlocked,
    Cancelled,
    SessionLost,
    UnexpectedLock,
    LockCleared,
    LockTimeout,
    ObservationLost,
    TrialTimeout,
    TrialUnavailable,
    CodesignFailed,
}

type Check<T> = Result<T, Issue>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Plan {
    target: &'static str,
    on_lock: bool,
}

impl Plan {
    fn parse(args: &[String]) -> Option<Self> {
        let on_lock = match args {
            [_] => false,
            [_, flag] if flag == "--on-lock" => true,
            _ => return None,
        };
        let target = match args[0].as_str() {
            "mac" => "mac",
            "ios" => "ios",
            _ => return None,
        };
        Some(Self { target, on_lock })
    }

    fn confirm(self) -> Check<()> {
        let phrase = format!(
            "TRY {}{}",
            self.target.to_uppercase(),
            if self.on_lock { " LOCK" } else { "" }
        );
        eprintln!(
            "将用指定的 {} 身份对固定文本调用一次 codesign --dryrun。可能弹出私钥访问提示。\n请核对本机配置，暂停自动输入和录屏。不要输入密码。确认请输入 {phrase}，其他输入取消。",
            self.target
        );
        let expected = format!("{phrase}\n");
        let mut response = Vec::new();
        io::stdin()
            .lock()
            .take(256)
            .read_until(b'\n', &mut response)
            .map_err(|_| Issue::Cancelled)?;
        if response != expected.as_bytes() {
            return Err(Issue::Cancelled);
        }
        Ok(())
    }
}

fn foreground() -> Check<u32> {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        return Err(Issue::Unsupported);
    }
    // A local confirmation step, not an authentication boundary. macOS alone
    // decides whether this user and codesign can use the key.
    let uid = unsafe { libc::getuid() };
    if uid == 0
        || uid != unsafe { libc::geteuid() }
        || ["SSH_TTY", "SSH_CLIENT", "SSH_CONNECTION"]
            .iter()
            .any(|k| env::var_os(k).is_some())
        || !io::stdin().is_terminal()
        || !io::stdout().is_terminal()
        || !io::stderr().is_terminal()
        || !(0..=2).all(|fd| unsafe { libc::tcgetpgrp(fd) == libc::getpgrp() })
    {
        return Err(Issue::ForegroundRequired);
    }
    Ok(uid)
}

fn ready(state: State) -> Check<()> {
    match state {
        State::Unlocked => Ok(()),
        State::NotSelected => Err(Issue::KeychainNotSelected),
        State::Locked => Err(Issue::KeychainLocked),
        _ => Err(Issue::KeychainUnavailable),
    }
}

fn lookup_issue(e: anyhow::Error) -> Issue {
    match e.downcast_ref::<IdentityIssue>() {
        Some(IdentityIssue::Missing) => Issue::IdentityMissing,
        Some(IdentityIssue::Ambiguous) => Issue::IdentityAmbiguous,
        None => match e.downcast_ref::<QueryIssue>() {
            Some(QueryIssue::Locked) => Issue::KeychainLocked,
            Some(QueryIssue::IdentityTimeout) => Issue::LookupTimeout,
            Some(QueryIssue::InteractionBlocked) => Issue::InteractionBlocked,
            Some(QueryIssue::Cancelled) => Issue::Cancelled,
            _ => Issue::LookupFailed,
        },
    }
}

fn now() -> Check<Duration> {
    clock::continuous_time().map_err(|_| Issue::ObservationLost)
}

fn session(uid: u32) -> Check<(u32, bool)> {
    console::current(uid).ok_or(Issue::SessionLost)
}

const GAP: Duration = Duration::from_secs(2);

struct Window {
    original: u32,
    last: Duration,
    first_lock: Option<Duration>,
    deadline: Duration,
    testing: bool,
}

impl Window {
    fn new(original: u32, start: Duration, on_lock: bool) -> Self {
        Self {
            original,
            last: start,
            first_lock: None,
            deadline: start + Duration::from_secs(if on_lock { 120 } else { 30 }),
            testing: !on_lock,
        }
    }

    fn observe(
        &mut self,
        begin: Duration,
        end: Duration,
        (session, locked): (u32, bool),
        state: State,
    ) -> Check<bool> {
        if session != self.original {
            return Err(Issue::SessionLost);
        }
        ready(state)?;
        if end >= self.deadline {
            return Err(if self.testing {
                Issue::TrialTimeout
            } else {
                Issue::LockTimeout
            });
        }
        if begin < self.last || end < begin || end - self.last > GAP {
            return Err(Issue::ObservationLost);
        }
        self.last = end;
        if self.testing {
            return match (self.first_lock.is_some(), locked) {
                (true, false) => Err(Issue::LockCleared),
                (false, true) => Err(Issue::UnexpectedLock),
                _ => Ok(true),
            };
        }
        if !locked {
            return if self.first_lock.is_some() {
                Err(Issue::LockCleared)
            } else {
                Ok(false)
            };
        }
        if begin.saturating_sub(*self.first_lock.get_or_insert(end)) < Duration::from_secs(2) {
            return Ok(false);
        }
        self.testing = true;
        self.deadline = end + Duration::from_secs(30);
        Ok(true)
    }
}

// Keep blocking platform calls off the child supervision loop. Each sample
// is requested afresh. Never consume a backlogged "good" observation.
fn sampler(uid: u32, chain: Arc<Keychain>) -> Check<impl FnMut(&mut Window) -> Check<bool>> {
    let (request, rx) = mpsc::channel();
    let (send, result) = mpsc::sync_channel(0);
    thread::Builder::new()
        .spawn(move || {
            while let Ok(()) = rx.recv() {
                let reading = (session(uid), chain.inspect().unwrap_or(State::Invalid));
                if send.send(reading).is_err() {
                    break;
                }
            }
        })
        .map_err(|_| Issue::ObservationLost)?;
    Ok(move |window: &mut Window| {
        foreground()?;
        let begin = now()?;
        request.send(()).map_err(|_| Issue::ObservationLost)?;
        let (screen, state) = result
            .recv_timeout(GAP)
            .map_err(|_| Issue::ObservationLost)?;
        window.observe(begin, now()?, screen?, state)
    })
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    codesign_started: bool,
    stable_lock_observed: bool,
    dry_run_passed: bool,
    issue: Option<Issue>,
    diagnostic: Option<Diagnostic>,
}

fn run(plan: Plan, report: &mut Report) -> Check<()> {
    let uid = foreground()?;
    let (original, locked) = session(uid)?;
    if locked {
        return Err(Issue::UnexpectedLock);
    }
    let key = if plan.target == "mac" {
        "DEVKEY_MAC_IDENTITY"
    } else {
        "DEVKEY_IOS_IDENTITY"
    };
    let label = env::var(key).map_err(|_| Issue::InvalidLabel)?;
    if !signing::valid_label(plan.target, &label) {
        return Err(Issue::InvalidLabel);
    }
    let chain = Arc::new(Keychain::from_env(None).map_err(|_| Issue::KeychainUnavailable)?);
    let initial = || {
        foreground()?;
        if session(uid)? != (original, false) {
            return Err(Issue::SessionLost);
        }
        ready(chain.inspect().unwrap_or(State::Invalid))
    };
    initial()?;
    plan.confirm()?;
    initial()?;
    let lookup = chain.identity(&label);
    initial()?;
    let hash = lookup.map_err(lookup_issue)?;
    let mut observe = sampler(uid, chain.clone())?;
    let mut window = Window::new(original, now()?, plan.on_lock);
    if plan.on_lock {
        eprintln!(
            "请在 120 秒内按 Control-Command-Q 锁屏，保持唤醒。约 35 秒后由本人解锁查看结果。"
        );
    }
    while !observe(&mut window)? {
        thread::sleep(Duration::from_millis(250));
    }
    report.stable_lock_observed = window.first_lock.is_some();
    let mut interrupted = None;
    let result = signing::trial::run(&chain, &hash, &mut report.codesign_started, || {
        observe(&mut window).map(|_| ()).map_err(|issue| {
            interrupted = Some(issue);
            anyhow::anyhow!("trial interrupted")
        })
    });
    if let Some(issue) = interrupted {
        return Err(issue);
    }
    observe(&mut window)?;
    report.diagnostic = result.map_err(|_| Issue::TrialUnavailable)?;
    if report.diagnostic.is_some() {
        return Err(Issue::CodesignFailed);
    }
    report.dry_run_passed = true;
    Ok(())
}

fn main() -> ExitCode {
    let Some(args) = env::args_os()
        .skip(1)
        .map(|s| s.into_string().ok())
        .collect::<Option<Vec<_>>>()
    else {
        return ExitCode::from(2);
    };
    if args == ["--help"] {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let Some(plan) = Plan::parse(&args) else {
        eprintln!("{HELP}");
        return ExitCode::from(2);
    };
    let mut report = Report::default();
    report.issue = run(plan, &mut report).err();
    println!("{}", serde_json::to_string(&report).unwrap());
    if report.dry_run_passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const S: fn(u64) -> Duration = Duration::from_secs;

    #[test]
    fn trial_never_accepts_a_target_or_automation_flag() {
        let parse =
            |s: &str| Plan::parse(&s.split_whitespace().map(str::to_owned).collect::<Vec<_>>());
        for (name, lock) in [
            ("mac", false),
            ("ios --on-lock", true),
            ("mac --on-lock", true),
        ] {
            assert_eq!(parse(name).unwrap().on_lock, lock);
        }
        for name in [
            "",
            "MAC",
            "mcp mac",
            "ios --yes",
            "mac --default-file",
            "mac file.app",
            "ios --on-lock file",
            "mac --sign -",
        ] {
            assert!(parse(name).is_none());
        }
        for state in [
            State::NotSelected,
            State::Invalid,
            State::Unavailable,
            State::Locked,
        ] {
            assert!(ready(state).is_err());
        }
        assert_eq!(
            lookup_issue(anyhow::anyhow!("PRIVATE: errSecInteractionNotAllowed")),
            Issue::LookupFailed
        );
        assert_eq!(
            lookup_issue(QueryIssue::InteractionBlocked.into()),
            Issue::InteractionBlocked
        );
    }

    #[test]
    fn trial_requires_stable_lock_and_original_session() {
        let mut w = Window::new(9, S(0), true);
        for (t, lock, ok) in [
            (1, false, false),
            (2, true, false),
            (3, true, false),
            (4, true, true),
            (5, true, true),
        ] {
            assert_eq!(w.observe(S(t), S(t), (9, lock), State::Unlocked), Ok(ok));
        }
        assert_eq!(
            w.observe(S(6), S(6), (9, false), State::Unlocked),
            Err(Issue::LockCleared)
        );
        assert_eq!(
            w.observe(S(7), S(7), (10, true), State::Unlocked),
            Err(Issue::SessionLost)
        );
        assert_eq!(
            w.observe(S(7), S(7), (9, true), State::Locked),
            Err(Issue::KeychainLocked)
        );
        assert_eq!(
            w.observe(S(34), S(34), (9, true), State::Unlocked),
            Err(Issue::TrialTimeout)
        );
    }

    #[test]
    fn incomplete_or_interrupted_observations_cannot_pass() {
        let mut w = Window::new(9, S(0), true);
        assert_eq!(w.observe(S(1), S(2), (9, true), State::Unlocked), Ok(false));
        assert_eq!(w.observe(S(3), S(4), (9, true), State::Unlocked), Ok(false));
        assert_eq!(
            w.observe(S(5), S(5), (9, false), State::Unlocked),
            Err(Issue::LockCleared)
        );
        assert_eq!(
            w.observe(S(120), S(120), (9, true), State::Unlocked),
            Err(Issue::LockTimeout)
        );
        let mut w = Window::new(9, S(0), false);
        assert_eq!(w.observe(S(0), S(1), (9, false), State::Unlocked), Ok(true));
        assert_eq!(
            w.observe(S(1), S(2), (9, true), State::Unlocked),
            Err(Issue::UnexpectedLock)
        );
        assert_eq!(
            w.observe(S(2), S(5), (9, false), State::Unlocked),
            Err(Issue::ObservationLost)
        );
        assert_eq!(
            w.observe(S(5), S(5), (9, false), State::Unlocked),
            Err(Issue::ObservationLost)
        );
    }
}
