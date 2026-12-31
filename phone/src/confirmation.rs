//! A read-only lookup of recent signed decisions on the selected site.
//! Drop the signature itself once sent. Never synthesize a second decision.
mod history;
use super::{B64, Entry, Phone, enclave, sites::Site};
use anyhow::{Result, ensure};
use base64::Engine;
use devkey_protocol::{PAUSE_ENVIRONMENT, catalog, receipt};
pub(super) use history::History;
use uuid::Uuid;

#[derive(Clone, PartialEq)]
pub(super) struct Last {
    site: Site,
    id: String,
    code: String,
    action: String,
    digest: String,
    operation: String,
    network: bool,
    // Present only if this verified network entry advertised the extension.
    receipt_preview: Option<bool>,
    network_baseline: bool,
    restart_preview: Option<bool>,
}

struct Checked {
    note: String,
    live: bool,
    warning: bool,
}

impl Last {
    pub fn sent(site: Site, entry: &Entry, packet: &Phone) -> Result<Self> {
        ensure!(
            site.accepts(entry) && entry.scope.id == packet.id && entry.offers(&packet.action),
            "wrong decision"
        );
        let receipt_preview = entry
            .network_receipt
            .then(|| {
                devkey_protocol::Network::parse(&entry.scope.operation, &entry.scope.resource)
                    .map(|(_, preview)| preview)
                    .ok_or_else(|| anyhow::anyhow!("invalid network scope"))
            })
            .transpose()?;
        Ok(Self {
            receipt_preview,
            network_baseline: entry.network_baseline,
            restart_preview: entry
                .restart_receipt
                .then_some(entry.scope.resource == "preview"),
            site,
            id: packet.id.clone(),
            code: entry.scope.check_code(),
            action: packet.action.clone(),
            digest: receipt::digest(packet),
            operation: entry.scope.operation.clone(),
            network: entry.scope.operation.starts_with("network."),
        })
    }

    pub fn query(&self, site: &Site, at: u64) -> Result<Phone> {
        self.signed_read(site, at, false)
    }

    pub fn supports_baseline(&self) -> bool {
        self.network_baseline
            && self.receipt_preview.is_some()
            && matches!(
                self.action.as_str(),
                "once" | devkey_protocol::NETWORK_ROUNDS | "revoke"
            )
    }

    pub fn baseline_query(&self, site: &Site, at: u64) -> Result<Phone> {
        ensure!(self.supports_baseline(), "baseline unavailable");
        self.signed_read(site, at, true)
    }

    fn signed_read(&self, site: &Site, at: u64, baseline: bool) -> Result<Phone> {
        ensure!(site == &self.site && site.verified_mode(), "wrong site");
        let (mac, _) = site
            .code
            .split_once('.')
            .ok_or_else(|| anyhow::anyhow!("missing pin"))?;
        let id = format!("{at}:{}:{}", Uuid::new_v4(), self.digest);
        let (action, text) = if baseline {
            (receipt::BASELINE_QUERY, receipt::baseline_message(mac, &id))
        } else if self.receipt_preview.is_some() {
            (receipt::NETWORK_QUERY, receipt::network_message(mac, &id))
        } else if self.restart_preview.is_some() {
            (receipt::RESTART_QUERY, receipt::restart_message(mac, &id))
        } else {
            (receipt::QUERY, receipt::message(mac, &id))
        };
        Ok(Phone {
            action: action.into(),
            id,
            signature: B64.encode(enclave::sign(false, text.as_bytes())?),
        })
    }

    pub fn label(&self) -> String {
        format!("核实上次决定 · {}", self.code)
    }

    fn action_label(&self) -> Result<&'static str> {
        Ok(match self.action.as_str() {
            "deny" => "拒绝",
            "revoke" => "撤销",
            PAUSE_ENVIRONMENT => "暂停环境",
            "once" => "允许一次",
            devkey_protocol::NETWORK_ROUNDS if self.network => "同一目标 5 分钟内最多 3 轮",
            "session" => "允许本次会话",
            devkey_protocol::grant::VERIFY => "允许本机校验一次",
            "issue" => "签发测试令牌",
            "renewable" => "允许续期",
            catalog::ACTION => "允许读取模型列表",
            catalog::ASC_ACTION => "允许核对 Apple 应用",
            _ => anyhow::bail!("unexpected action"),
        })
    }

    pub fn summary(&self) -> String {
        let action = self.action_label().unwrap_or("未知决定");
        format!(
            "核实 · {} · {action}\n{}\n申请 {}",
            self.code, self.operation, self.id
        )
    }

    pub fn track_subject(&self) -> String {
        format!("{} · {}\n申请 {}", self.code, self.operation, self.id)
    }

    pub fn track_label(&self) -> String {
        format!("跟踪网络恢复 · {}", self.code)
    }

    pub fn describe(&self, body: &str) -> Result<String> {
        self.report(body).map(|(text, _)| text)
    }

    pub fn describe_baseline(&self, body: &str) -> Result<String> {
        use receipt::Baseline::*;
        let result: receipt::BaselineConfirmation = serde_json::from_str(body)?;
        let r = result.receipt;
        ensure!(
            self.supports_baseline() && self.receipt_preview == Some(r.preview),
            "wrong baseline mode"
        );
        ensure!(
            r.can_recheck() == (result.baseline != NotChecked),
            "inconsistent baseline"
        );
        let mut note = self
            .checked_parts(r.decision, Some((r.preview, r.progress)), None)?
            .note;
        note.push_str("\n本次复查 · ");
        note.push_str(match result.baseline {
            NotChecked => "未读取设置。需先结束申请并确认恢复和审计，且 Mac 未停用。",
            Ready if r.preview => "模拟目标符合初始状态。未检查系统网络。",
            Ready => "读取时登记目标符合初始状态。实际流量仍需单独确认。",
            AlreadyActive if r.preview => "模拟目标已启用。未检查系统网络。",
            AlreadyActive => "读取时登记目标已启用，请在 Mac 核实。未更改设置。",
            Unknown => "无法确认初始状态，请在 Mac 核实。",
            Busy => "另有网络任务，请稍后复查。",
            Cooldown => "未读取设置，请间隔 5 秒再试。",
        });
        Ok(note)
    }

    // Only a fully verified network receipt can sustain another read.
    // A restored round may still have a live multi-round approval.
    pub fn report(&self, body: &str) -> Result<(String, bool)> {
        self.checked(body).map(|v| (v.note, v.live))
    }

    // Never hide a recovery warning behind a batch delivery count.
    fn checked(&self, body: &str) -> Result<Checked> {
        let (reply, progress, restart) = if let Some(preview) = self.receipt_preview {
            let result: receipt::NetworkConfirmation = serde_json::from_str(body)?;
            ensure!(result.preview == preview, "wrong network mode");
            (result.decision, Some((preview, result.progress)), None)
        } else if let Some(preview) = self.restart_preview {
            let result: receipt::RestartConfirmation = serde_json::from_str(body)?;
            ensure!(
                result.preview == preview && self.operation == "service.restart",
                "wrong restart mode"
            );
            (result.decision, None, Some((preview, result.progress)))
        } else {
            (
                serde_json::from_str::<receipt::Confirmation>(body)?,
                None,
                None,
            )
        };
        self.checked_parts(reply, progress, restart)
    }

    fn checked_parts(
        &self,
        reply: receipt::Confirmation,
        progress: Option<(bool, receipt::Progress)>,
        restart: Option<(bool, receipt::RestartProgress)>,
    ) -> Result<Checked> {
        ensure!(
            self.site
                .code
                .split_once('.')
                .is_some_and(|(m, _)| m == reply.mac)
                && reply.id == self.id
                && reply.action == self.action
                && reply.digest == self.digest
                && reply.pause_saved.is_some() == (self.action == PAUSE_ENVIRONMENT),
            "wrong confirmation"
        );
        match self.action.as_str() {
            "deny" => ensure!(reply.state == "denied", "unexpected denial"),
            "revoke" | PAUSE_ENVIRONMENT => {
                ensure!(reply.state == "revoked", "unexpected revocation")
            }
            _ => (),
        }
        let action = self.action_label()?;
        let state = match reply.state.as_str() {
            "denied" if self.action == "deny" => "已拒绝",
            "revoked" => "已撤销",
            "verified" if self.action == devkey_protocol::grant::VERIFY => {
                "本机校验通过，令牌已注销"
            }
            "failed" if self.action == devkey_protocol::grant::VERIFY => {
                "未确认校验成功，授权已结束"
            }
            "spent" => "次数已用完",
            "expired" => "已过期",
            "finished" => "会话任务已结束",
            "active" if !reply.stopped && !reply.recovery_required => "已批准",
            "applied"
                if self.network
                    && !reply.stopped
                    && !reply.recovery_required
                    && matches!(
                        self.action.as_str(),
                        "once" | devkey_protocol::NETWORK_ROUNDS
                    ) =>
            {
                "网络测试中"
            }
            _ => anyhow::bail!("unexpected state"),
        };
        let mut note = format!(
            "Mac 已收到「{action}」 · 核对码 {}\n申请 {}\n授权状态 · {state}",
            self.code, self.id
        );
        if let Some((preview, p)) = restart {
            note.push_str(&restart_note(&reply, preview, p)?);
        } else {
            note.push_str("\n执行结果请在 Mac 核实。");
        }
        if let Some((preview, progress)) = progress {
            note.push_str(&recovery_note(&reply, preview, progress)?);
        }
        if let Some(saved) = reply.pause_saved {
            note.push_str(if saved {
                "\n暂停记录当时已保存。当前状态请刷新。"
            } else {
                "\n暂停记录当时未确认保存，请在 Mac 核实，暂勿重启。"
            });
        }
        if reply.recovery_required {
            note.push_str("\nMac 整体状态 · 网络尚未恢复。请在 Mac 上核对设置，暂勿重启。");
        } else if reply.stopped {
            note.push_str("\nMac 已停止授权。");
        }
        let live = progress.is_some()
            && !reply.stopped
            && !reply.recovery_required
            && matches!(reply.state.as_str(), "active" | "applied");
        let warning = reply.stopped
            || reply.recovery_required
            || restart.is_some_and(|(_, p)| p.attempts != p.succeeded || p.audit_missing)
            || reply.pause_saved == Some(false)
            || matches!(reply.state.as_str(), "failed" | "applied")
            || progress.is_some_and(|(_, p)| {
                use receipt::Recovery::*;
                matches!(p.recovery, Pending | NeedsRecovery | RestoredWithoutLog)
                    || (p.recovery == NoRecord && p.attempt > 0)
            });
        Ok(Checked {
            note,
            live,
            warning,
        })
    }
}

// Progress describes only this decision's task. The global stop or recovery
// flags can also belong to a later task. Neither establishes live connectivity.
fn recovery_note(
    reply: &receipt::Confirmation,
    preview: bool,
    progress: receipt::Progress,
) -> Result<String> {
    use receipt::Recovery::*;
    let n = progress.attempt;
    let state = reply.state.as_str();
    let max = match reply.action.as_str() {
        "deny" => 0,
        "once" => 1,
        "revoke" | devkey_protocol::NETWORK_ROUNDS => devkey_protocol::MAX_NETWORK_ROUNDS,
        _ => anyhow::bail!("unexpected network decision"),
    };
    ensure!(
        n <= max && (progress.recovery == Pending) == (state == "applied"),
        "invalid recovery state"
    );
    let mode = if preview {
        "预览模拟"
    } else {
        "系统网络"
    };
    if n == 0 {
        ensure!(
            progress.recovery == NoRecord && state != "spent",
            "invalid unused task"
        );
        return Ok(format!("\n{mode} · 本申请没有启用尝试记录。"));
    }
    ensure!(
        state != "denied"
            && (state != "active"
                || (reply.action == devkey_protocol::NETWORK_ROUNDS
                    && n < max
                    && progress.recovery == Restored)),
        "invalid attempt"
    );
    let summary = match progress.recovery {
        Pending => "尚未记录恢复，请在 Mac 核查。",
        Restored => "当时已核实恢复。当前连接请在 Mac 核查。",
        RestoredWithoutLog => "当时已核实恢复，恢复审计写入失败。",
        NeedsRecovery if reply.recovery_required && reply.stopped => "恢复未确认，需在 Mac 处理。",
        NoRecord if state == "spent" => "未取得恢复记录，请在 Mac 核查。",
        _ => anyhow::bail!("inconsistent network receipt"),
    };
    Ok(format!("\n{mode} · 第 {n} 次启用尝试\n{summary}"))
}

// An attempt is a reservation that reached a local result. Even a zero
// exit status from launchctl cannot attest to the service's current health.
fn restart_note(
    reply: &receipt::Confirmation,
    preview: bool,
    p: receipt::RestartProgress,
) -> Result<String> {
    let max = match reply.action.as_str() {
        "deny" => 0,
        "once" => 1,
        "revoke" | "session" => receipt::MAX_RESTART_USES,
        _ => anyhow::bail!("invalid restart decision"),
    };
    let n = p.attempts;
    ensure!(
        n <= max && p.succeeded <= n && (!p.audit_missing || (n > 0 && reply.state == "spent")),
        "invalid restart counts"
    );
    ensure!(
        match reply.state.as_str() {
            "denied" => max == 0,
            "spent" => n > 0 && (n == max || p.succeeded < n || p.audit_missing),
            "active" | "expired" | "finished" | "revoked" => n < max,
            _ => false,
        },
        "invalid restart state"
    );
    let mode = if preview {
        "预览模拟"
    } else {
        "系统服务"
    };
    if n == 0 {
        return Ok(format!("\n{mode} · 本申请暂无重启尝试记录。"));
    }
    let mut note = format!("\n{mode} · 重启尝试 {n} 次，返回成功 {} 次。", p.succeeded);
    if p.succeeded < n {
        note.push_str("\n有尝试未确认成功。请在 Mac 核实，勿重复执行。");
    }
    if p.audit_missing {
        note.push_str("\n重启结果审计写入失败，请检查 Mac。");
    } else {
        note.push_str("\n重启结果审计已记录。");
    }
    if !preview {
        note.push_str("\n服务是否可用仍需单独检查。");
    }
    Ok(note)
}
