//! Operator-assisted preview acceptance, shared with the source tests.
#[path = "../tests/paired.rs"]
mod paired;
#[path = "support/preview.rs"]
mod preview;
#[path = "support/terminal.rs"]
mod terminal;

use std::{
    env,
    ffi::OsString,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Component, Path, PathBuf},
    process::ExitCode,
};

const HELP: &str = "DevKey · Codex 与 iPhone 预览验收
用普通用户在 Apple Silicon Mac 私人终端中运行
./devkey-paired-check check \"$HOME/Applications/DevKey.app\"
请先核对预览包来源和 Codex CLI，启动已配对的普通用户预览服务。
check   只检查本地绑定和模拟 SOCKS，不提交申请，无法确认手机在线。
将 check 替换为以下一项会向手机发起一条模拟 SOCKS 申请。仅在隔离测试账号使用。
deny    在手机仅拒绝，核对执行尝试为 0 次。
locked-deny  本人锁屏后在手机仅拒绝，再由本人解锁。两种拒绝模式都不会执行模拟操作。
revoke  本人批准一次后在手机撤销。
locked  本人锁屏后在手机批准一次并撤销，再由本人解锁。工具不会解锁 Mac。
wake    本人批准一次后手动睡眠并唤醒。睡眠会撤销该服务的其他有效授权。
仅限临时签名预览包。请勿使用 sudo、管道或重定向。";

fn command(args: &[OsString]) -> Result<Option<(&str, &Path)>, &'static str> {
    match args {
        [arg] if arg == "--help" => Ok(None),
        [mode, app] => {
            let app = Path::new(app);
            if let Some(mode @ ("check" | "deny" | "locked-deny" | "revoke" | "locked" | "wake")) =
                mode.to_str()
                && app.is_absolute()
                && app.ends_with("DevKey.app")
                && !app.components().any(|p| p == Component::ParentDir)
                && app
                    .to_str()
                    .is_some_and(|p| !p.chars().any(char::is_control))
            {
                return Ok(Some((mode, app)));
            }
            Err(USAGE)
        }
        _ => Err(USAGE),
    }
}
const USAGE: &str = "请使用 ./devkey-paired-check --help 查看用法。";

fn service(home: &Path, uid: u32) -> bool {
    let sock = home.join("control.sock");
    home.is_absolute()
        && home.canonicalize().is_ok_and(|p| p == home)
        && home
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o077 == 0)
        && sock
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_socket() && m.uid() == uid && m.mode() & 0o077 == 0)
}

fn run() -> Result<(), &'static str> {
    let args = env::args_os().skip(1).take(3).collect::<Vec<_>>();
    let Some((mode, app)) = command(&args)? else {
        println!("{HELP}");
        return Ok(());
    };
    terminal::require_terminal()?;
    if !env::var_os("PATH").is_some_and(|p| env::split_paths(&p).all(|dir| dir.is_absolute())) {
        return Err("请使用仅含绝对路径的 PATH，并核对 codex 的来源。");
    }
    let bin = preview::helper(app)
        .ok_or("请核对临时签名的 DevKey.app 预览包和实际路径。不能使用系统版或符号链接。")?;
    let bin = bin.to_str().ok_or(USAGE)?;
    let home = PathBuf::from(env::var_os("HOME").ok_or("缺少用户主目录。")?).join(".devkey");
    if !service(&home, unsafe { libc::getuid() }) {
        return Err("请确认当前用户已在默认私有目录启动预览服务。");
    }
    if mode == "wake" {
        eprintln!("睡眠会撤销预览服务的其他有效授权。请仅在隔离账号上测试。");
    }
    // Assertions in the acceptance code can contain full MCP replies. Never
    // print them. Unwinding still runs scoped cleanup and drops the session.
    if std::panic::catch_unwind(|| paired::run_preview(mode, bin, &home)).is_err() {
        return Err(if mode == "check" {
            "本地预检失败。请核对 Codex CLI、绑定、手机登记和模拟 SOCKS 状态。未发起审批。"
        } else {
            "验收未通过。请先在 Mac 核对申请、撤销状态和模拟网络恢复记录，勿直接重试。"
        });
    }
    println!(
        "{}",
        match mode {
            "check" =>
                "本地预检通过。Codex 已连接绑定的预览服务，模拟 SOCKS 就绪。未发起审批，未验证手机在线。",
            "deny" | "locked-deny" => return Ok(()),
            "revoke" => "已核对本次手机撤销和模拟 SOCKS 恢复。",
            "wake" => "已核对本次唤醒撤销和模拟 SOCKS 恢复。",
            "locked" => "请由本人正常解锁后核对结果。",
            _ => unreachable!(),
        }
    );
    Ok(())
}

fn main() -> ExitCode {
    std::panic::set_hook(Box::new(|_| {}));
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(note) => {
            eprintln!("{note}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::{
            fs::{PermissionsExt, symlink},
            net::UnixListener,
        },
    };

    #[test]
    fn requires_explicit_mode_and_absolute_preview_path() {
        for mode in ["check", "deny", "locked-deny", "revoke", "wake", "locked"] {
            let args = [mode.into(), "/Applications/My Test/DevKey.app".into()];
            assert_eq!(command(&args).unwrap().unwrap().0, mode);
        }
        for path in [
            "DevKey.app",
            "/a/../DevKey.app",
            "/tmp/DevKey.app/Contents",
            "/a\n/DevKey.app",
        ] {
            assert!(command(&["check".into(), path.into()]).is_err());
        }
    }

    #[test]
    fn private_preview_socket_must_belong_to_the_user() {
        let home = Path::new("/tmp")
            .canonicalize()
            .unwrap()
            .join(format!("dk-{}", devkey::random()));
        fs::create_dir(&home).unwrap();
        let set_mode = |m| fs::set_permissions(&home, fs::Permissions::from_mode(m)).unwrap();
        let uid = unsafe { libc::getuid() };
        set_mode(0o700);
        let socket = home.join("control.sock");
        assert!(!service(&home, uid));
        let _listener = UnixListener::bind(&socket).unwrap();
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(service(&home, uid));
        assert!(!service(&home, uid + 1));
        set_mode(0o755);
        assert!(!service(&home, uid));
        set_mode(0o700);
        fs::rename(&socket, home.join("elsewhere")).unwrap();
        symlink("elsewhere", &socket).unwrap();
        assert!(!service(&home, uid));
        fs::remove_dir_all(home).unwrap();
    }
}
