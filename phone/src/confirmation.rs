//! A read-only lookup of the last signed decision on the selected site.
//! Drop the signature itself once sent. Never synthesize a second decision.
use super::{B64, Entry, Phone, enclave, sites::Site};
use anyhow::{Result, ensure};
use base64::Engine;
use devkey_protocol::{PAUSE_ENVIRONMENT, catalog, receipt};
use uuid::Uuid;

#[derive(Clone, PartialEq)]
pub(super) struct Last {
    site: Site,
    id: String,
    code: String,
    action: String,
    digest: String,
    network: bool,
}

impl Last {
    pub fn sent(site: Site, entry: &Entry, packet: &Phone) -> Result<Self> {
        ensure!(
            site.accepts(entry) && entry.scope.id == packet.id && entry.offers(&packet.action),
            "wrong decision"
        );
        Ok(Self {
            site,
            id: packet.id.clone(),
            code: entry.scope.check_code(),
            action: packet.action.clone(),
            digest: receipt::digest(packet),
            network: entry.scope.operation.starts_with("network."),
        })
    }

    pub fn query(&self, site: &Site, at: u64) -> Result<Phone> {
        ensure!(site == &self.site && site.verified_mode(), "wrong site");
        let (mac, _) = site
            .code
            .split_once('.')
            .ok_or_else(|| anyhow::anyhow!("missing pin"))?;
        let id = format!("{at}:{}:{}", Uuid::new_v4(), self.digest);
        let text = receipt::message(mac, &id);
        Ok(Phone {
            action: receipt::QUERY.into(),
            id,
            signature: B64.encode(enclave::sign(false, text.as_bytes())?),
        })
    }

    pub fn label(&self) -> String {
        format!("核实上次决定 · {}", self.code)
    }

    pub fn describe(&self, body: &str) -> Result<String> {
        let reply: receipt::Confirmation = serde_json::from_str(body)?;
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
        let action = match self.action.as_str() {
            "deny" if reply.state == "denied" => "拒绝",
            "revoke" if reply.state == "revoked" => "撤销",
            PAUSE_ENVIRONMENT if reply.state == "revoked" => "暂停环境",
            "once" => "允许一次",
            devkey_protocol::NETWORK_ROUNDS if self.network => "同一目标 5 分钟内最多 3 轮",
            "session" => "允许本次会话",
            devkey_protocol::grant::VERIFY => "允许本机校验一次",
            "issue" => "签发测试令牌",
            "renewable" => "允许续期",
            catalog::ACTION => "允许读取模型列表",
            _ => anyhow::bail!("unexpected action"),
        };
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
            "Mac 已收到「{action}」 · 核对码 {}\n申请 {}\n授权状态 · {state}\n执行结果请在 Mac 核实。",
            self.code, self.id
        );
        if let Some(saved) = reply.pause_saved {
            note.push_str(if saved {
                "\n暂停记录当时已保存。当前状态请刷新。"
            } else {
                "\n暂停记录当时未确认保存，请在 Mac 核实，暂勿重启。"
            });
        }
        if reply.recovery_required {
            note.push_str("\n网络尚未恢复。请在 Mac 上核对设置，暂勿重启。");
        } else if reply.stopped {
            note.push_str("\nMac 已停止授权。");
        }
        Ok(note)
    }
}
