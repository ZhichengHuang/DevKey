//! Shared maintenance checks for local CLI and desktop stop receipts.
use serde_json::Value;
use std::{fs, io::ErrorKind, path::Path};
type Result<T> = std::result::Result<T, String>;

pub(crate) fn matches_mode(system: bool, service: &str) -> bool {
    if system {
        service == "network-only"
            || (service.starts_with("devkey.test.")
                && service.len() > "devkey.test.".len()
                && service.len() <= 90
                && service
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)))
    } else {
        service == "preview"
    }
}

pub(crate) const UNKNOWN: &str =
    "服务状态不完整或版本不匹配。请核对当前模式和服务版本，暂勿注销或替换应用。";

#[derive(Default)]
pub(crate) struct Activity {
    pub(crate) waiting: usize,
    pub(crate) active: usize,
    pub(crate) applied: usize,
    stopped: bool,
    pub(crate) pending: bool,
    pub(crate) recovery: bool,
}

pub(crate) fn snapshot(state: &Value, system: bool) -> Result<Activity> {
    let service = state["service"].as_str().ok_or(UNKNOWN)?;
    if !matches_mode(system, service) {
        return Err(UNKNOWN.into());
    }
    let revoked = state["phoneRevoked"].as_bool().ok_or(UNKNOWN)?;
    let saved = state["revocationSaved"].as_bool().ok_or(UNKNOWN)?;
    if revoked && !saved {
        return Err("手机撤销记录未保存。请关闭隧道，修复存储后重试撤销，暂勿注销或重启。".into());
    }
    let pauses = state["pausedEnvironments"].as_array().ok_or(UNKNOWN)?;
    if (system && !pauses.is_empty())
        || pauses
            .iter()
            .any(|v| v["environment"].as_str().is_none_or(str::is_empty))
    {
        return Err(UNKNOWN.into());
    }
    if pauses.iter().any(|v| v["saved"] != true) {
        return Err(
            "网关暂停记录未确认保存。请隔离外部访问，修复存储后在 Mac 重试暂停，暂勿注销或重启。"
                .into(),
        );
    }
    let mut activity = Activity {
        stopped: state["stopped"].as_bool().ok_or(UNKNOWN)?,
        pending: !state.get("pendingNetwork").ok_or(UNKNOWN)?.is_null(),
        recovery: state["recoveryRequired"].as_bool().ok_or(UNKNOWN)?,
        ..Activity::default()
    };
    for grant in state["grants"].as_array().ok_or(UNKNOWN)? {
        match grant["state"].as_str() {
            Some("waiting") => activity.waiting += 1,
            Some("active") => activity.active += 1,
            Some("applied") => activity.applied += 1,
            Some("expired" | "spent" | "denied" | "revoked") if grant["remaining"] == 0 => (),
            // A preview grant MCP client can remain connected after the
            // test token has been retired. No live uses remain in this state.
            Some("verified" | "failed")
                if !system
                    && grant["remaining"] == 0
                    && grant["scope"]["operation"] == devkey_protocol::grant::OPERATION
                    && grant["scope"]["resource"]
                        .as_str()
                        .and_then(devkey_protocol::grant::parse_verification)
                        .is_some() => {}
            _ => return Err(UNKNOWN.into()),
        }
    }
    Ok(activity)
}

pub(crate) fn verify_stop(state: &Value, system: bool) -> Result<()> {
    let a = snapshot(state, system)?;
    if a.recovery || a.pending || a.applied > 0 {
        return Err(if system {
            "网络恢复未完成，已保留服务。请在概览核对目标和初始设置，保留恢复记录，暂勿重启。"
        } else {
            "模拟网络恢复未完成，已保留服务。请检查预览目录权限和可用空间，保留恢复记录，无需调整 Mac 网络。"
        }.into());
    }
    if !a.stopped || a.waiting > 0 || a.active > 0 {
        return Err("尚未确认所有授权和申请已结束，已保留服务。".into());
    }
    Ok(())
}

// A dangling symlink, an unreadable directory or any other error is not
// evidence that the recovery journal / control socket is absent.
pub(crate) fn absent(home: &Path, file: &str) -> bool {
    match fs::symlink_metadata(home) {
        Ok(meta) if meta.is_dir() => {
            matches!(fs::symlink_metadata(home.join(file)), Err(e) if e.kind() == ErrorKind::NotFound)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => true,
        _ => false,
    }
}
