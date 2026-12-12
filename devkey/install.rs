//! Shared CLI and Native Shell inspection of the installed layout.
//! No file contents, subprocesses, sockets, Keychain or privilege requests.
//! Signature, ticket and Team ID verification remain the job of mac-verify.
use std::{env, fs, io::ErrorKind, os::unix::fs::MetadataExt, path::Path};

const SYSTEM_APP: &str = "/Applications/DevKey.app";
const MAIN: &str = "Contents/MacOS/DevKey";
const HELPER: &str = "Contents/Helpers/devkey";
const REQUIRED: &[&str] = &[
    MAIN,
    HELPER,
    "Contents/_CodeSignature/CodeResources",
    "Contents/Info.plist",
    "Contents/Resources/LICENSE",
    "Contents/Library/LaunchAgents/dev.devkey.preview.plist",
    "Contents/Library/LaunchAgents/dev.devkey.preview-bridge.plist",
];
const SYSTEM: &[&str] = &[
    "Contents/Library/LaunchAgents/dev.devkey.bridge.plist",
    "Contents/Library/LaunchDaemons/dev.devkey.authority.plist",
];
const TICKET: &str = "Contents/CodeResources";
const LAYOUT: &str = "应用包结构或权限异常。请核对安装位置、文件归属和完整签名。";
const HOME: &str = "配置目录缺失或归属、权限异常。请先核对当前模式和目录。";
type Result<T> = std::result::Result<T, &'static str>;

pub struct Inspection {
    pub system_jobs: bool,
    pub network_policy: bool,
    pub recovery_record: bool,
}

// Walk only known package paths, checking each directory before descending.
// Do not recurse through arbitrary names or return them in diagnostics.
fn inventory(app: &Path, relative: &Path, owner: u32, files: &mut Vec<String>) -> Result<()> {
    let path = if relative.as_os_str().is_empty() {
        app.to_owned()
    } else {
        app.join(relative)
    };
    let meta = fs::symlink_metadata(&path).map_err(|_| LAYOUT)?;
    if meta.uid() != owner || meta.mode() & 0o6022 != 0 {
        return Err(LAYOUT);
    }
    let mut allowed = REQUIRED.iter().chain(SYSTEM).copied().chain([TICKET]);
    if meta.is_dir() {
        if !relative.as_os_str().is_empty()
            && !allowed.any(|item| {
                let file = Path::new(item);
                file != relative && file.starts_with(relative)
            })
        {
            return Err(LAYOUT);
        }
        let count = files.len();
        for entry in fs::read_dir(path).map_err(|_| LAYOUT)? {
            let name = entry.map_err(|_| LAYOUT)?.file_name();
            inventory(app, &relative.join(name), owner, files)?;
        }
        if files.len() == count {
            return Err(LAYOUT);
        }
    } else {
        let name = relative.to_str().ok_or(LAYOUT)?;
        if !meta.is_file()
            || meta.len() == 0
            || meta.nlink() != 1
            || !allowed.any(|f| f == name)
            || (matches!(name, MAIN | HELPER) && meta.mode() & 0o111 == 0)
        {
            return Err(LAYOUT);
        }
        files.push(name.to_owned());
    }
    Ok(())
}

pub(super) fn layout(app: &Path, owner: u32, system: bool) -> Result<bool> {
    let mut files = Vec::new();
    inventory(app, Path::new(""), owner, &mut files)?;
    let has = |file: &&str| files.iter().any(|s| s == file);
    if !REQUIRED.iter().all(has) || SYSTEM.iter().any(has) != SYSTEM.iter().all(has) {
        return Err(LAYOUT);
    }
    let jobs = SYSTEM.iter().all(has);
    if !jobs && has(&TICKET) {
        return Err(LAYOUT);
    }
    if system && !jobs {
        return Err("预览包没有系统服务。请安装已签名并公证的正式版。");
    }
    Ok(jobs)
}

pub fn bundle(system: bool, desktop: bool) -> Result<bool> {
    let exe = env::current_exe().map_err(|_| LAYOUT)?;
    let app = exe.ancestors().nth(3).ok_or(LAYOUT)?;
    if app.file_name().is_none_or(|s| s != "DevKey.app")
        || exe != app.join(if desktop { MAIN } else { HELPER })
    {
        return Err("请使用已安装的 DevKey.app 及包内辅助程序。");
    }
    if system && app != Path::new(SYSTEM_APP) {
        return Err("系统模式要求安装到 /Applications/DevKey.app。");
    }
    let owner = fs::symlink_metadata(app).map_err(|_| LAYOUT)?.uid();
    // SAFETY: geteuid takes no arguments and returns the effective UID.
    if owner != 0 && (system || owner != unsafe { libc::geteuid() }) {
        return Err("应用归属错误。系统模式要求整个应用包由 root 所有。");
    }
    layout(app, owner, system)
}

pub(super) fn valid_policy_file(m: &fs::Metadata, owner: u32) -> bool {
    m.is_file()
        && m.uid() == owner
        && m.nlink() == 1
        && (1..=16384).contains(&m.len())
        && m.mode() & 0o6022 == 0
}

pub(super) fn policy(
    home: &Path,
    owner: u32,
    system: bool,
    system_jobs: bool,
) -> Result<Inspection> {
    let meta = fs::symlink_metadata(home).map_err(|_| HOME)?;
    let forbidden = if system { 0o6022 } else { 0o6077 };
    if !meta.is_dir() || meta.uid() != owner || meta.mode() & forbidden != 0 {
        return Err(HOME);
    }
    let file = |name: &str, private: bool, err: &'static str| -> Result<bool> {
        let m = match fs::symlink_metadata(home.join(name)) {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
            Err(_) => return Err(err),
        };
        if !valid_policy_file(&m, owner) || (private && m.mode() & 0o7777 != 0o600) {
            return Err(err);
        }
        Ok(true)
    };
    if !file(
        "config.json",
        true,
        "config.json 不符合要求。请核对归属、0600 权限和文件类型。",
    )? {
        return Err("缺少 config.json。请完成预览初始化或请管理员安装已审核的系统策略。");
    }
    let network_policy = file(
        "network.json",
        false,
        "network.json 文件属性异常。请核对归属、大小、权限和链接。",
    )?;
    let recovery_record = match fs::symlink_metadata(home.join("pending-network.json")) {
        Ok(_) => true,
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        Err(_) => return Err("无法核对网络恢复记录。请在 Mac 上检查。"),
    };
    Ok(Inspection {
        system_jobs,
        network_policy,
        recovery_record,
    })
}

pub fn inspect(home: &Path, system: bool, desktop: bool) -> Result<Inspection> {
    let jobs = bundle(system, desktop)?;
    // SAFETY: geteuid takes no arguments and returns the effective UID.
    let owner = if system {
        0
    } else {
        unsafe { libc::geteuid() }
    };
    policy(home, owner, system, jobs)
}
