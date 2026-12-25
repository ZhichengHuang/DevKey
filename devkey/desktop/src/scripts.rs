//! Inspect only a user-selected script. No subprocess, MCP connection,
//! clipboard, file history or access to the system policy.
#[path = "../../script_review.rs"]
mod shared;
use nsh_core::file_dialog::{FileFilter, OpenDialog};
use std::fs::{self, Metadata, OpenOptions};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

const EXTENSIONS: [&str; 4] = ["sh", "bash", "zsh", "command"];
const LIMIT: usize = 12;
pub const CANCEL: &str = "已取消选择，未检查脚本。";
pub const FAILED: &str =
    "无法检查。请选择自己拥有的本地 UTF-8 脚本，最多 256 KiB。不要选择链接或可由他人改写的文件。";

pub fn dialog() -> OpenDialog {
    OpenDialog::files()
        .multiple(false)
        .filter(FileFilter::new("Shell 脚本", EXTENSIONS))
        .title("选择一个脚本，只检查管理员提示")
        .button_label("只读检查")
}

fn same(before: &Metadata, after: &Metadata) -> bool {
    before.dev() == after.dev()
        && before.ino() == after.ino()
        && before.len() == after.len()
        && before.ctime() == after.ctime()
        && before.ctime_nsec() == after.ctime_nsec()
        && before.mtime() == after.mtime()
        && before.mtime_nsec() == after.mtime_nsec()
        && before.mode() == after.mode()
        && before.nlink() == after.nlink()
        && before.uid() == after.uid()
}

fn read(path: &Path) -> Option<shared::Review> {
    let uid = unsafe { libc::geteuid() };
    if uid == 0
        || uid != unsafe { libc::getuid() }
        || !path.is_absolute()
        || !EXTENSIONS.contains(&path.extension()?.to_str()?)
    {
        return None;
    }
    let before = fs::symlink_metadata(path).ok()?;
    if !before.is_file()
        || before.uid() != uid
        || before.nlink() != 1
        || before.mode() & 0o6022 != 0
        || !(1..=shared::MAX_BYTES as u64).contains(&before.len())
    {
        return None;
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .ok()?;
    if !same(&before, &file.metadata().ok()?) {
        return None;
    }
    let report = shared::inspect(&file, None).ok()?;
    if !same(&before, &file.metadata().ok()?) || !same(&before, &fs::symlink_metadata(path).ok()?) {
        return None;
    }
    Some(report)
}

fn summary(result: shared::Review) -> Vec<String> {
    let count = result.findings.len();
    let mut rows = vec![if count == 0 {
        "未发现已知提示。仍需核对脚本调用的其他程序。".to_owned()
    } else {
        format!("发现 {count} 处线索 · 未执行脚本，未核对策略")
    }];
    for item in result.findings.iter().take(LIMIT) {
        let message = match (item.kind, item.operation) {
            ("candidate", Some(op)) => format!("核对已登记的 {op} 目标"),
            ("restoreOnly", _) => "恢复步骤，先核对原申请与恢复回执".into(),
            ("administratorDialog", _) => "系统管理员弹窗，需本人核对".into(),
            ("signingReview", _) => "核对签名身份和钥匙串状态".into(),
            ("sudoReview", _) => "直接使用 sudo，需人工核对".into(),
            _ => "系统工具或复杂表达式，需人工核对".into(),
        };
        rows.push(format!("第 {} 行 · {message}", item.line));
    }
    if count > LIMIT {
        rows.push("仅显示前 12 处。用 review-script 查看完整清单。".into());
    }
    if result.limited {
        rows.push("包含可能跨行的语法，后续行仅供人工核对。".into());
    }
    rows
}

pub fn check(path: &Path) -> Vec<String> {
    read(path)
        .map(summary)
        .unwrap_or_else(|| vec![FAILED.into()])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};

    struct Files(std::path::PathBuf);
    impl Files {
        fn new() -> Self {
            let path = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }
        fn script(&self) -> std::path::PathBuf {
            let path = self.0.join("PRIVATE_CANARY.sh");
            fs::write(&path,b"#!/bin/sh\nsudo networksetup -setwebproxystate Wi-Fi on\nsudo /bin/echo PRIVATE_CANARY\n").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            path
        }
    }
    impl Drop for Files {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn script_picker_reports_lines_clears_and_cancels() {
        let files = Files::new();
        let path = files.script();
        let before = fs::read(&path).unwrap();
        let mut h = nsh_testing::Headless::start(nsh_engine::EngineConfig::new(
            nsh_testing::windowed_root::<crate::App>(),
        ))
        .unwrap();
        h.wait_for("紧急停止").unwrap();
        h.press("接入设置").unwrap();
        h.wait_for("选择脚本检查权限提示").unwrap();
        h.on_pick_paths(vec![path.clone()]).unwrap();
        h.press("选择脚本检查权限提示").unwrap();
        h.wait_for("第 2 行 · 核对已登记的 network.http 目标")
            .unwrap();
        h.wait_for("第 3 行 · 直接使用 sudo，需人工核对").unwrap();
        h.press("清除脚本检查结果").unwrap();
        h.on_pick_paths(vec![]).unwrap();
        h.press("选择脚本检查权限提示").unwrap();
        h.wait_for(CANCEL).unwrap();
        assert_eq!(fs::read(path).unwrap(), before);
    }
    #[test]
    fn script_file_bounds_privacy_and_links() {
        let files = Files::new();
        let path = files.script();
        let rows = check(&path);
        assert_eq!(rows.len(), 3);
        assert!(!rows.join("").contains("CANARY"));
        let alias = files.0.join("alias.sh");
        symlink(&path, &alias).unwrap();
        assert_eq!(check(&alias), [FAILED]);
        let other = files.0.join("other.sh");
        fs::hard_link(&path, &other).unwrap();
        assert_eq!(check(&path), [FAILED]);
        fs::remove_file(other).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o622)).unwrap();
        assert_eq!(check(&path), [FAILED]);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&path, vec![b'x'; shared::MAX_BYTES + 1]).unwrap();
        assert_eq!(check(&path), [FAILED]);
        fs::write(&path, b"sudo CANARY\n".repeat(13)).unwrap();
        let capped = check(&path);
        assert_eq!(capped.len(), 14);
        assert!(capped.last().unwrap().contains("12"));
        assert!(!capped.join("").contains("CANARY"));
        let wrong = files.0.join("env.txt");
        fs::rename(&path, &wrong).unwrap();
        assert_eq!(check(&wrong), [FAILED]);
    }
}
