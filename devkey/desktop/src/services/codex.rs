//! Only invoke the helper in our own bundle. Never execute a command named
//! by config.toml or accept arbitrary helper output as clipboard contents.
use super::*;
use std::{path::Path, process::Stdio};

const DIGEST: &str = "请填写审查记录中的两个小写 SHA-256。未安装网络策略时第二项填 none。";
const FAILED: &str = "未能核对系统策略。请检查摘要、服务版本、手机状态和未结束的任务。";
const DIAGNOSTIC: &str = "无法完成自检。请检查当前模式、应用版本与辅助程序。";

pub(super) fn command(binary: &Path, system: bool) -> Command {
    let mut cmd = Command::new(binary);
    cmd.current_dir("/")
        .env_clear()
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    for name in ["HOME", "CODEX_HOME"] {
        if let Some(v) = env::var_os(name) {
            cmd.env(name, v);
        }
    }
    if system {
        cmd.arg("--system");
    } else if let Some(v) = env::var_os("DEVKEY_HOME") {
        cmd.env("DEVKEY_HOME", v);
    }
    cmd
}

fn reviewed_text(binary: &Path, bytes: &[u8]) -> Result<String> {
    let value = std::str::from_utf8(bytes).map_err(|_| FAILED)?;
    let pin = value
        .lines()
        .find_map(|s| {
            s.strip_prefix("args = [\"--system\", \"mcp-bound\", \"")?
                .strip_suffix("\"]")
        })
        .ok_or(FAILED)?;
    let expected = codex_config::render(binary, true, pin, None).ok_or(FAILED)?;
    if value != expected {
        return Err(FAILED.into());
    }
    Ok(expected)
}

pub(crate) fn copy(system: bool, config: &str, network: &str) -> Result<Output> {
    if !system {
        return Err(FAILED.into());
    }
    if !codex_config::valid(config) || (network != "none" && !codex_config::valid(network)) {
        return Err(DIGEST.into());
    }
    let report = install::inspect(Path::new("/Library/DevKey"), true, true)?;
    if !report.system_jobs || report.network_policy != (network != "none") || report.recovery_record
    {
        return Err(FAILED.into());
    }
    let binary = helper()?;
    let output = command(&binary, true)
        .args(["codex-config", "--reviewed", config, network])
        .output()
        .map_err(|_| FAILED)?;
    if !output.status.success() {
        return Err(FAILED.into());
    }
    Ok(Output::Copy(
        reviewed_text(&binary, &output.stdout)?,
        "已核对策略并复制系统配置。合并到 Codex 后运行自检，再重启会话。",
    ))
}

fn message(system: bool, success: bool, bytes: &[u8]) -> Result<String> {
    let report: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| DIAGNOSTIC)?;
    let status = report["status"].as_str().ok_or(DIAGNOSTIC)?;
    if success != (status == "matched")
        || report
            != serde_json::json!({
                "version":1,"source":"userToml","preview":!system,"status":status
            })
    {
        return Err(DIAGNOSTIC.into());
    }
    let note = match status {
        "matched" => "用户配置与服务一致。请在实际 Codex 会话中核对项目和 bindingChecked。",
        "missing" => "未找到 devkey 配置。核对 CODEX_HOME，将绑定配置合并到 config.toml。",
        "unreadable" | "unsafe" => "无法安全读取用户配置。请核对目录、文件归属、权限、链接和大小。",
        "changed" => "核对期间文件发生变化。请等编辑完成后重试。",
        "invalidToml" => "无法解析 config.toml。请先检查 TOML 格式及重复配置。",
        "disabled" => "devkey 已停用。请确认当前项目是否允许启用。",
        "helperMismatch" => "辅助程序路径不一致。请核对 Codex 使用的 DevKey 安装位置。",
        "modeMismatch" => "服务模式不一致。请核对 Codex 和 Mac 上的预览或系统模式。",
        "unbound" => "未找到有效的 mcp-bound 绑定。请先核对服务，再更新 Codex 配置。",
        "optionsMismatch" => "配置有差异。请检查环境、工具限制和超时，不要直接移除安全限制。",
        "serviceUnavailable" => "未连接可信的授权服务。请检查当前模式及后台服务注册状态。",
        "serviceMismatch" => "无法核对服务身份或工具版本。请检查服务与应用是否配套。",
        "bindingChanged" => "绑定已改变。请核对项目、手机和策略后再决定是否更新配置。",
        "recoveryRequired" => "网络尚未恢复。请先在 Mac 核对网络设置。",
        "phoneRevoked" => "手机已撤销。请按换机流程处理。",
        "stopped" => "服务已紧急停止。请核查原因和网络恢复状态。",
        _ => return Err(DIAGNOSTIC.into()),
    };
    Ok(note.into())
}

pub(super) fn doctor(system: bool) -> Result<Output> {
    install::bundle(system, true)?;
    let output = command(&helper()?, system)
        .arg("codex-doctor")
        .output()
        .map_err(|_| DIAGNOSTIC)?;
    message(system, output.status.success(), &output.stdout).map(Output::Message)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reviewed_system_copy_rejects_preview_bad_digests_and_extra_clipboard_data() {
        let binary = Path::new("/Applications/DevKey.app/Contents/Helpers/devkey");
        let pin = "b".repeat(64);
        let profile = codex_config::render(binary, true, &pin, None).unwrap();
        assert_eq!(reviewed_text(binary, profile.as_bytes()).unwrap(), profile);
        for bad in [
            profile.replace("mcp-bound", "mcp"),
            profile.replace("--system", "preview"),
            profile.replace("devkey", "other"),
            format!("{profile}extra = true\n"),
            codex_config::render(binary, false, &pin, None).unwrap(),
        ] {
            assert!(reviewed_text(binary, bad.as_bytes()).is_err());
        }
        assert!(super::super::run(true, Action::Mcp, [false; 2]).is_err());
        assert!(copy(false, &pin, "none").is_err());
        assert!(copy(true, "", &pin).is_err());
        assert!(copy(true, &pin, "NONE").is_err());
        assert!(copy(true, &pin, "").is_err());
    }

    #[test]
    fn doctor_messages_reject_wrong_mode_injected_text_and_invalid_exit_status() {
        for system in [false, true] {
            let mut report = serde_json::json!({"version":1,"source":"userToml","preview":!system,"status":"matched"});
            let check = |r: &serde_json::Value, ok| message(system, ok, r.to_string().as_bytes());
            assert!(check(&report, true).unwrap().contains("用户配置与服务一致"));
            assert!(check(&report, false).is_err());
            report["status"] = serde_json::json!("bindingChanged");
            assert!(check(&report, false).unwrap().contains("绑定已改变"));
            assert!(check(&report, true).is_err());
            report["preview"] = serde_json::json!(system);
            assert!(check(&report, false).is_err());
            report["preview"] = serde_json::json!(!system);
            report["status"] = serde_json::json!("PRIVATE_CANARY");
            assert!(!check(&report, false).unwrap_err().contains("CANARY"));
            report["status"] = serde_json::json!("stopped");
            report["extra"] = serde_json::json!("CANARY");
            assert!(check(&report, false).is_err());
        }
    }
}
