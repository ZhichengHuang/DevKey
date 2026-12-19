use std::io::IsTerminal;

pub(super) fn eligible(
    supported: bool,
    uid: u32,
    euid: u32,
    terminal: [bool; 3],
) -> Result<(), &'static str> {
    if !supported {
        return Err("此工具需要 Apple Silicon Mac。");
    }
    if uid == 0 || uid != euid {
        return Err("请用当前登录的普通用户运行，不要使用 sudo。");
    }
    if terminal.contains(&false) {
        return Err("请直接在私人交互终端中运行，不要使用管道或重定向。");
    }
    Ok(())
}

pub(super) fn require_terminal() -> Result<(), &'static str> {
    eligible(
        cfg!(all(target_os = "macos", target_arch = "aarch64")),
        unsafe { libc::getuid() },
        unsafe { libc::geteuid() },
        [
            std::io::stdin().is_terminal(),
            std::io::stdout().is_terminal(),
            std::io::stderr().is_terminal(),
        ],
    )
}
