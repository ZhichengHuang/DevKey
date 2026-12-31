use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use devkey_protocol::{Network, PAUSE_ENVIRONMENT, grant, wire};
use devkey_protocol::{Phone, Scope, catalog};
use nsh_base::{button, input, theme};
use nsh_core::prelude::*;
use serde::Deserialize;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

mod account;
mod alerts;
mod build_id;
mod confirmation;
mod desktop_help;
use devkey_protocol::{pairing::ReviewLink, receipt};
mod inbox;
mod overview;
mod release;
mod review;
mod scan;
mod sites;
mod wait;
use sites::Book;
#[cfg(target_os = "ios")]
mod enclave;
#[cfg(not(target_os = "ios"))]
mod enclave {
    #[cfg(not(test))]
    pub fn enrollment_id(_: &str) -> anyhow::Result<String> {
        anyhow::bail!("Requires iPhone")
    }
    #[cfg(test)]
    fn fixture_signer() -> [u8; 32] {
        if std::env::var_os("DEVKEY_TEST_FINANCE_OWNER").is_some() {
            [9; 32]
        } else {
            [8; 32]
        }
    }
    #[cfg(test)]
    pub fn enrollment_id(site: &str) -> anyhow::Result<String> {
        use super::{B64, Engine};
        let key = p256::ecdsa::SigningKey::from_slice(&fixture_signer())?;
        let point = key.verifying_key().to_encoded_point(false);
        devkey_cloud::enrollment_id(site, &B64.encode(point.as_bytes()))
            .ok_or_else(|| anyhow::anyhow!("invalid test key"))
    }
    #[cfg(not(test))]
    pub fn account_grant_decision(
        _: &str,
        _: &mut devkey_cloud::grants::Decision,
    ) -> anyhow::Result<()> {
        anyhow::bail!("Requires iPhone")
    }
    #[cfg(test)]
    pub fn account_grant_decision(
        site: &str,
        d: &mut devkey_cloud::grants::Decision,
    ) -> anyhow::Result<()> {
        use super::{B64, Engine};
        use p256::ecdsa::{Signature, SigningKey, signature::Signer};
        anyhow::ensure!(enrollment_id(site)? == d.claim.owner, "wrong test account");
        let sig: Signature = SigningKey::from_slice(&[8; 32])?.sign(d.message(site).as_bytes());
        d.signature = B64.encode(sig.to_der());
        Ok(())
    }
    pub fn account_cosign(
        site: &str,
        vote: &mut devkey_cloud::grants::team::cosign::Vote,
    ) -> anyhow::Result<()> {
        #[cfg(not(test))]
        {
            let _ = (site, vote);
            anyhow::bail!("Requires iPhone")
        }
        #[cfg(test)]
        {
            use super::{B64, Engine};
            use p256::ecdsa::{Signature, SigningKey, signature::Signer};
            anyhow::ensure!(
                vote.offer.valid(
                    site,
                    &enrollment_id(site)?,
                    &vote.offer.session_id,
                    super::now()
                ),
                "invalid test endorsement"
            );
            let sig: Signature =
                SigningKey::from_slice(&[8; 32])?.sign(vote.message(site).as_bytes());
            vote.signature = B64.encode(sig.to_der());
            Ok(())
        }
    }
    pub fn account_finance(
        site: &str,
        vote: &mut devkey_cloud::grants::finance::Vote,
    ) -> anyhow::Result<()> {
        #[cfg(not(test))]
        {
            let _ = (site, vote);
            anyhow::bail!("Requires iPhone")
        }
        #[cfg(test)]
        {
            use super::{B64, Engine};
            use p256::ecdsa::{Signature, SigningKey, signature::Signer};
            anyhow::ensure!(
                vote.offer.valid(
                    site,
                    &enrollment_id(site)?,
                    &vote.offer.session_id,
                    super::now()
                ),
                "invalid test finance decision"
            );
            let sig: Signature =
                SigningKey::from_slice(&fixture_signer())?.sign(vote.message(site).as_bytes());
            vote.signature = B64.encode(sig.to_der());
            Ok(())
        }
    }
    pub fn account_invitation(
        site: &str,
        command: &mut devkey_cloud::grants::invitations::Command,
    ) -> anyhow::Result<()> {
        #[cfg(not(test))]
        {
            let _ = (site, command);
            anyhow::bail!("Requires iPhone")
        }
        #[cfg(test)]
        {
            use super::{B64, Engine};
            use p256::ecdsa::{Signature, SigningKey, signature::Signer};
            anyhow::ensure!(enrollment_id(site)? == command.owner, "wrong test account");
            let sig: Signature =
                SigningKey::from_slice(&[8; 32])?.sign(command.message(site).as_bytes());
            command.signature = B64.encode(sig.to_der());
            Ok(())
        }
    }
    pub fn account_client_revocation(
        site: &str,
        scope: devkey_cloud::grants::clients::Scope,
        command: &mut devkey_cloud::grants::clients::Revocation,
    ) -> anyhow::Result<()> {
        #[cfg(not(test))]
        {
            let _ = (site, scope, command);
            anyhow::bail!("Requires iPhone")
        }
        #[cfg(test)]
        {
            use super::{B64, Engine};
            use p256::ecdsa::{Signature, SigningKey, signature::Signer};
            anyhow::ensure!(enrollment_id(site)? == command.owner, "wrong test account");
            let sig: Signature =
                SigningKey::from_slice(&[8; 32])?.sign(command.message(site, scope).as_bytes());
            command.signature = B64.encode(sig.to_der());
            Ok(())
        }
    }
    pub fn registration_check(
        site: &str,
        timestamp: u64,
        readiness_nonce: String,
    ) -> anyhow::Result<devkey_cloud::readiness::Query> {
        #[cfg(not(test))]
        {
            let _ = (site, timestamp, readiness_nonce);
            anyhow::bail!("Requires iPhone")
        }
        #[cfg(test)]
        {
            use super::{B64, Engine};
            use p256::ecdsa::{Signature, SigningKey, signature::Signer};
            let key = SigningKey::from_slice(&[8; 32])?;
            let mut proof = devkey_cloud::readiness::Query {
                public_key: B64.encode(key.verifying_key().to_encoded_point(false).as_bytes()),
                timestamp,
                readiness_nonce,
                signature: String::new(),
            };
            let sig: Signature = key.sign(proof.message(site).as_bytes());
            proof.signature = B64.encode(sig.to_der());
            Ok(proof)
        }
    }
    #[cfg(test)]
    pub fn login(
        site: &str,
        timestamp: u64,
        session_hash: String,
        enroll: bool,
    ) -> anyhow::Result<devkey_cloud::Login> {
        use super::{B64, Engine};
        use p256::ecdsa::{Signature, SigningKey, signature::Signer};
        let key = SigningKey::from_slice(&[8; 32])?;
        let mut proof = devkey_cloud::Login {
            public_key: B64.encode(key.verifying_key().to_encoded_point(false).as_bytes()),
            timestamp,
            session_hash,
            enroll,
            signature: String::new(),
        };
        let signature: Signature = key.sign(proof.message(site).as_bytes());
        proof.signature = B64.encode(signature.to_der());
        Ok(proof)
    }
    #[cfg(not(test))]
    pub fn login(_: &str, _: u64, _: String, _: bool) -> anyhow::Result<devkey_cloud::Login> {
        anyhow::bail!("Requires iPhone")
    }
    #[cfg(test)]
    pub use super::tests::reader::{save, saved, sign};
    #[cfg(not(test))]
    pub fn saved() -> anyhow::Result<Option<Vec<u8>>> {
        Ok(None)
    }
    #[cfg(not(test))]
    pub fn save(_: Option<&[u8]>) -> anyhow::Result<()> {
        anyhow::bail!("Requires iPhone")
    }
    #[cfg(test)]
    pub use super::release::tests::{release_public, release_sign};
    #[cfg(not(test))]
    pub fn release_public(_: bool) -> anyhow::Result<String> {
        anyhow::bail!("Requires iPhone")
    }
    #[cfg(not(test))]
    pub fn release_sign(_: &[u8]) -> anyhow::Result<Vec<u8>> {
        anyhow::bail!("Requires iPhone")
    }
    pub fn pair() -> anyhow::Result<String> {
        anyhow::bail!("Requires iPhone")
    }
    #[cfg(not(test))]
    pub fn sign(_: bool, _: &[u8]) -> anyhow::Result<Vec<u8>> {
        anyhow::bail!("Requires iPhone")
    }
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
#[derive(Deserialize, Clone, PartialEq)]
struct Entry {
    #[serde(rename = "checkCode", default)]
    reported_code: Option<String>,
    #[serde(default, rename = "networkRounds")]
    network_rounds: bool,
    #[serde(default, rename = "networkReceipt")]
    network_receipt: bool,
    #[serde(default, rename = "networkBaseline")]
    network_baseline: bool,
    #[serde(default, rename = "restartReceipt")]
    restart_receipt: bool,
    #[serde(rename = "reasonRevision", default)]
    reason_revision: usize,
    scope: Scope,
    state: String,
    remaining: u8,
}
impl Entry {
    // Older Mac versions omit the hint. Compute it independently on the phone.
    fn matches_scope(&self, mac: &str) -> bool {
        valid_scope(&self.scope, mac)
            && (!self.restart_receipt || self.scope.operation == "service.restart")
            && (!self.network_baseline || self.network_receipt)
            && (!self.network_receipt || self.scope.operation.starts_with("network."))
            && self.reason_revision <= devkey_protocol::MAX_REASON_REVISIONS
            && self
                .reported_code
                .as_ref()
                .is_none_or(|code| *code == self.scope.check_code())
    }

    fn valid_deadline(&self, at: u64) -> bool {
        let s = &self.scope;
        let maximum = if catalog::cloud_action(&s.operation, &s.resource).is_some() {
            catalog::SECONDS
        } else {
            120
        };
        s.deadline > at && s.deadline - at <= maximum
    }

    fn offers(&self, kind: &str) -> bool {
        match (self.state.as_str(), kind) {
            ("waiting" | "active", PAUSE_ENVIRONMENT) => self.scope.environment().is_some(),
            ("waiting", "deny") | ("active" | "applied", "revoke") => true,
            ("waiting", "once") => {
                self.scope.operation == "service.restart"
                    || self.scope.operation.starts_with("network.")
            }
            ("waiting", devkey_protocol::NETWORK_ROUNDS) => {
                self.network_rounds
                    && Network::parse(&self.scope.operation, &self.scope.resource).is_some()
            }
            ("waiting", catalog::ASC_ACTION) => self.scope.operation == catalog::ASC_OPERATION,
            ("waiting", catalog::ACTION) => self.scope.operation == catalog::OPERATION,
            ("waiting", "issue" | "renewable") => {
                self.scope.operation == grant::OPERATION
                    && grant::parse(&self.scope.resource).is_some()
            }
            ("waiting", grant::VERIFY) => {
                self.scope.operation == grant::OPERATION
                    && grant::parse_verification(&self.scope.resource).is_some()
            }
            ("waiting", "session") => self.scope.operation == "service.restart",
            _ => false,
        }
    }
}
#[derive(Deserialize)]
struct Paused {
    environment: String,
    saved: bool,
}

#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "camelCase")]
enum ScreenLockHint {
    Locked,
    #[serde(rename = "absent")]
    NoLockSignal,
    #[serde(other)]
    Unknown,
}

impl ScreenLockHint {
    fn label(self) -> Option<&'static str> {
        match self {
            Self::Locked => Some("上次读取时 Mac 报告锁屏。请本人连接原桌面解锁。"),
            Self::NoLockSignal => Some("上次读取时未见锁屏信号。请核对原桌面，暂勿自动恢复测试。"),
            Self::Unknown => None,
        }
    }
}

#[derive(Deserialize)]
struct Inbox {
    #[serde(default, rename = "refreshCode")]
    refresh_code: serde_json::Value,
    #[serde(default, rename = "screenLockHint")]
    lock_hint: Option<ScreenLockHint>,
    #[serde(default, rename = "defaultFileLock")]
    file_lock: serde_json::Value,
    #[serde(default, rename = "selectedFileLock")]
    selected_file_lock: serde_json::Value,
    #[serde(default, rename = "fileLockEpisode")]
    file_episode: serde_json::Value,
    // Only an explicit comparison consumes these volatile markers.
    #[serde(default, rename = "screenLockContinuity")]
    lock_continuity: serde_json::Value,
    #[serde(default, rename = "lockAlertChallenge")]
    lock_alert_challenge: Option<String>,
    #[serde(default, rename = "lockAlertArmed")]
    lock_alert_armed: bool,
    #[serde(default, rename = "fileAlertChallenge")]
    file_alert_challenge: Option<String>,
    #[serde(default, rename = "fileAlertArmed")]
    file_alert_armed: bool,
    #[serde(default)]
    alerts: Option<devkey_protocol::alerts::Offer>,
    #[serde(rename = "pausedEnvironments", default)]
    paused: Vec<Paused>,
    mac: String,
    #[serde(default)]
    service: String,
    stopped: bool,
    #[serde(rename = "recoveryRequired")]
    recovery_required: bool,
    grants: Vec<Entry>,
}
impl Inbox {
    fn pause_notice(&self) -> Result<String> {
        ensure!(
            self.paused.iter().all(|e| grant::name(&e.environment)),
            "invalid environment"
        );
        if self.paused.is_empty() {
            return Ok(String::new());
        }
        let summary = self
            .paused
            .iter()
            .take(3)
            .map(|e| e.environment.as_str())
            .collect::<Vec<_>>()
            .join("、");
        let count = if self.paused.len() > 3 {
            format!(" 等 {} 个环境", self.paused.len())
        } else {
            String::new()
        };
        let suffix = if self.paused.iter().all(|e| e.saved) {
            "恢复需在 Mac 操作"
        } else {
            "暂停记录未完全保存，请在 Mac 重试，暂勿重启"
        };
        Ok(format!("\n已暂停 {summary}{count}。{suffix}"))
    }

    fn warning(&self) -> Option<&'static str> {
        if self.recovery_required {
            Some("网络尚未恢复。请在 Mac 上核对原始设置，暂勿重启授权服务。")
        } else if self.stopped {
            Some("Mac 已停止授权。确认安全后，请在 Mac 上重新启用服务。")
        } else {
            None
        }
    }
}
fn origin(host: &str) -> Result<String> {
    ensure!(
        host.len() <= 253
            && host.contains('.')
            && host.split('.').all(|part| (1..=63).contains(&part.len())
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')),
        "Host"
    );
    Ok(format!("https://{}", host.to_ascii_lowercase()))
}
fn endpoint(host: &str, mac: &str) -> Result<String> {
    ensure!(Uuid::parse_str(mac)?.to_string() == mac, "Mac ID");
    Ok(format!("{}/devkey/v2", origin(host)?))
}
// Treat the bridge response as untrusted, even over TLS. Keep signed fields
// on a single line and reject a different operation before displaying it.
fn valid_scope(s: &Scope, mac: &str) -> bool {
    let label = |part: &str| {
        (1..=90).contains(&part.len())
            && part
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    };
    let id = |part: &str| Uuid::parse_str(part).is_ok_and(|v| v.to_string() == part);
    s.mac == mac
        && id(mac)
        && id(&s.id)
        && id(&s.session)
        && s.uid > 0
        && label(&s.project)
        && ((s.operation == "service.restart"
            && label(&s.resource)
            && (s.resource == "preview"
                || (s.resource.starts_with("devkey.test.") && s.resource.len() > 12)))
            || (s.operation == grant::OPERATION
                && (grant::parse(&s.resource).is_some()
                    || grant::parse_verification(&s.resource).is_some()))
            || (s.operation == catalog::ASC_OPERATION && catalog::asc(&s.resource).is_some())
            || (s.operation == catalog::OPERATION && catalog::parse_any(&s.resource).is_some())
            || Network::parse(&s.operation, &s.resource).is_some())
        && s.valid_details()
        && devkey_protocol::valid_reason(&s.reason)
}
fn request(
    mac: &str,
    entry: Option<&Entry>,
    action: &str,
    at: u64,
    sign: impl FnOnce(bool, &[u8]) -> Result<Vec<u8>>,
) -> Result<Phone> {
    let (id, message) = if action == "inbox" {
        let id = format!("{}:{}", at, Uuid::new_v4());
        let text = format!("devkey.inbox.v1\n{mac}\n{id}");
        (id, text)
    } else {
        let e = entry.context("Select a request")?;
        let s = &e.scope;
        ensure!(e.matches_scope(mac), "Invalid target");
        ensure!(e.offers(action), "Invalid decision");
        if e.state == "waiting" {
            ensure!(e.valid_deadline(at), "Invalid deadline");
        }
        (s.id.clone(), s.message(action))
    };
    Ok(Phone {
        id,
        action: action.into(),
        signature: B64.encode(sign(action != "inbox", message.as_bytes())?),
    })
}
fn connection(host: &str, code: &str) -> Result<(String, String, String)> {
    let (mac, pin) = code.split_once('.').context("missing pin")?;
    wire::pin(pin)?;
    Ok((endpoint(host, mac)?, mac.into(), pin.into()))
}
async fn send(url: String, pin: &str, p: &Phone) -> Result<String> {
    let (body, pending) = wire::start(pin, &serde_json::to_vec(p)?)?;
    let mut req = HttpRequest::post(url, serde_json::to_vec(&body)?)
        .header("Content-Type", "application/json");
    req.follow_redirects = false;
    req.cache = nsh_core::platform::HttpCache::NoStore;
    let reply = fetch(req)
        .await
        .map_err(|_| anyhow::Error::msg(inbox::ReadError::Transport))?;
    ensure!(reply.status() == 200, inbox::ReadError::Http);
    let raw = reply.text();
    ensure!(raw.len() < 90_000, "oversize reply");
    let envelope = serde_json::from_str(&raw)?;
    Ok(String::from_utf8(pending.finish(&envelope)?)?)
}
fn describe(e: &Entry) -> String {
    let s = &e.scope;
    let gateway = s.operation == grant::OPERATION;
    let label = if s.operation == catalog::ASC_OPERATION {
        let Some((app, env, host)) = catalog::asc(&s.resource) else {
            return "无效的 Apple 应用".into();
        };
        let wrap = |v: &str| {
            v.as_bytes()
                .chunks(22)
                .map(|s| std::str::from_utf8(s).expect("ASCII"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        format!(
            "App Store Connect · 核对一次\n应用 ID {}\nBundle ID\n{}\n环境 {}\n网关 https://{}{}\nApple GET /v1/apps/{} · 只核对 bundleId\n网关将收到签名、绑定摘要、申请摘要、编号和期限。使用云端 Apple 密钥，不签名或发布应用。申请起 60 秒内有效，撤销无法收回已发出的查询。",
            app.app_id,
            wrap(&app.bundle_id),
            wrap(env),
            wrap(host),
            catalog::ASC_PATH,
            app.app_id
        )
    } else if s.operation == catalog::OPERATION
        && let Some((provider, env, host)) = catalog::cloud(&s.resource)
    {
        format!(
            "真实外部请求 · 云端读取一次\n网关 https://{host}{}\n服务 {} · 环境 {env}\nGET {}\n网关将收到签名、绑定摘要、申请摘要、编号和期限，使用云端服务商密钥。申请起 60 秒内有效。撤销不能收回已发出的请求。",
            catalog::CLOUD_PATH,
            provider.name(),
            provider.endpoint()
        )
    } else if s.operation == catalog::OPERATION {
        let Some((provider, env)) = catalog::parse(&s.resource) else {
            return "无效的模型列表请求".into();
        };
        format!(
            "真实外部请求 · 读取模型列表\n服务 {} · 环境 {env}\nGET {}\n使用 Mac 钥匙串中的服务商密钥。最多读取一次，只向客户端返回模型 ID。",
            provider.name(),
            provider.endpoint()
        )
    } else if gateway && let Some((env, provider, host)) = grant::parse_verification(&s.resource) {
        format!(
            "Codex · 本机测试网关校验\n服务 {provider} · 环境 {env}\n目标 https://{host}\n60 秒内允许校验一次。令牌仅在本机服务内使用，随即注销。不会访问外部服务或续期。"
        )
    } else if gateway {
        let Some((env, provider, host)) = grant::parse(&s.resource) else {
            return "无效的网关申请".into();
        };
        format!(
            "本地网关 · 测试密钥池\n服务 {provider} · 环境 {env}\n目标 https://{host}\n令牌有效期内可多次调用。批准后须在 60 秒内领取。"
        )
    } else if let Some((profile, preview)) = Network::parse(&s.operation, &s.resource) {
        let mode = if preview {
            "模拟测试"
        } else {
            "修改 Mac 网络"
        };
        let change = match profile {
            Network::Dns { service } => format!("{service} · DNS → 127.0.0.1"),
            Network::Socks { service, port } => format!("{service} · 启用 SOCKS 127.0.0.1:{port}"),
            Network::Http { service, port } => {
                format!("{service} · 启用 HTTP 代理 127.0.0.1:{port}\n只变更 HTTP 开关")
            }
            Network::Https { service, port } => {
                format!("{service} · 启用 HTTPS 代理 127.0.0.1:{port}\n只变更 HTTPS 开关")
            }
            Network::Vpn { uuid } => format!("连接 VPN · {uuid}"),
        };
        let limit = match (e.state.as_str(), e.network_rounds) {
            ("waiting", true) => {
                "单次从启用起计时。多轮仅限同一目标，批准后共用 5 分钟，每轮之间须先恢复。"
                    .to_owned()
            }
            (_, true) => format!(
                "批准后共用 5 分钟 · 还可启用 {} 次，恢复不续期",
                e.remaining
            ),
            _ => "仅限一次 · 启用 5 分钟后尝试恢复".to_owned(),
        };
        format!("{mode}\n{change}\n{limit}")
    } else if s.resource == "preview" {
        "模拟测试 · 不会重启真实服务".to_owned()
    } else {
        format!("重启 Mac 测试服务 · {}", s.resource)
    };
    let state = if e.state == "applied" {
        "网络测试中 · 可撤销".into()
    } else if e.state == "active"
        && matches!(
            s.operation.as_str(),
            catalog::OPERATION | catalog::ASC_OPERATION
        )
    {
        if e.remaining == 0 {
            "正在读取 · 撤销后不再返回结果".into()
        } else {
            "已批准一次读取 · 可撤销".into()
        }
    } else if e.state == "active" && gateway && grant::parse_verification(&s.resource).is_some() {
        "已批准本机校验一次 · 可撤销".into()
    } else if e.state == "active" && gateway {
        "已批准测试令牌 · 可撤销".into()
    } else if e.state == "active" {
        format!("已批准 · 剩余 {} 次", e.remaining)
    } else {
        "等待审批".into()
    };
    let notice = if e.reason_revision > 0 {
        format!(
            "理由已更新 {} 次，请核对新理由和核对码。\n",
            e.reason_revision
        )
    } else {
        String::new()
    };
    let declaration = s
        .details
        .as_ref()
        .map_or_else(String::new, |details| format!("{}\n", details.display()));
    format!(
        "{notice}{state}\n{declaration}{label}\n项目 {} · 用户 {}\nMac {}\n申请 {}\n会话 {}\n申请理由（来自客户端）\n{}",
        s.project, s.uid, s.mac, s.id, s.session, s.reason
    )
}

#[native_module("devkey/phone")]
fn native(registry: &mut Registry) {
    #[cfg(target_os = "ios")]
    alerts::ios::install();
    registry.register::<App>();
}

#[component]
pub fn App() -> impl IntoElement {
    screen(Book::load())
}

const HISTORY_UNAVAILABLE: &str =
    "无法核实已保存的连接，已清空查询入口。请解锁设备并重新打开应用。";

fn screen(loaded: Result<Book>) -> impl IntoElement {
    let unavailable = loaded.is_err();
    let book = signal(loaded.unwrap_or_default());
    let first = book.with(|b| b.all().first().cloned());
    let settings = signal(first.is_none());
    let adding = signal(first.is_none());
    let forget_pending = signal(false);
    let return_to = signal(None::<sites::Site>);
    let (saved_host, saved_code) = first.map(|s| (s.host, s.code)).unwrap_or_default();
    let release_open = signal(false);
    let help_open = signal(false);
    let accounts = signal(false);
    let panel = account::Accounts::new();
    let host = signal(saved_host);
    let mac = signal(saved_code);
    let rows = signal(Vec::<Entry>::new());
    let choosing = signal(false);
    let busy = signal(false);
    let pause_confirm = signal(None::<String>);
    let status = signal(
        if unavailable {
            "无法读取已保存的连接。请解锁设备并重新打开应用，原记录未改动"
        } else if mac.get().is_empty() {
            "首次使用请复制公钥，在 Mac 上完成配对"
        } else {
            "已加载配对信息，请刷新申请"
        }
        .to_owned(),
    );
    let review = review::Window::watch(rows, choosing, pause_confirm, busy, status);
    let history = confirmation::History::new(status, busy, book);
    let waiting = wait::Wait::new(status);
    // Transient advice only, independent of every approval and lookup.
    let refresh = signal(None::<(String, nsh_core::time::Instant)>);
    let desktop = signal(None::<(String, nsh_core::time::Instant)>);
    effect(move || {
        if lifecycle() != nsh_core::platform::Lifecycle::Active
            || settings.get()
            || release_open.get()
            || accounts.get()
            || busy.get()
            || waiting.running()
        {
            desktop.set(None);
            refresh.set(None);
        }
    });
    set_interval(std::time::Duration::from_secs(1), move || {
        if refresh.with(|value| {
            value
                .as_ref()
                .is_some_and(|(_, end)| nsh_core::time::now() >= *end)
        }) {
            refresh.set(None);
        }
        if desktop
            .get()
            .is_some_and(|(_, end)| nsh_core::time::now() >= end)
        {
            desktop.set(None);
        }
    });
    let saved_site = move || {
        book.with(|b| {
            b.selected(&host.get(), &mac.get())
                .filter(|s| s.verified_mode())
                .cloned()
        })
    };
    let can_find = move || {
        !unavailable
            && !busy.get()
            && !settings.get()
            && !adding.get()
            && !accounts.get()
            && !help_open.get()
            && !release_open.get()
            && !history.browsing()
            && !waiting.running()
            && rows.with(Vec::is_empty)
            && saved_site().is_some()
    };
    let scan = scan::Scan::listen(
        book,
        status,
        move || {
            !unavailable
                && adding.get()
                && settings.get()
                && !busy.get()
                && !help_open.get()
                && !release_open.get()
                && !accounts.get()
                && !waiting.running()
                && host.get().is_empty()
                && mac.get().is_empty()
                && rows.with(Vec::is_empty)
        },
        can_find,
        move |link| {
            // Never open a panel or change the active Mac/account on delivery.
            if accounts.get()
                && !busy.get()
                && !help_open.get()
                && !release_open.get()
                && !history.browsing()
                && !waiting.running()
                && !forget_pending.get()
                && rows.with(Vec::is_empty)
            {
                panel.receive_link(link);
            }
        },
    );
    effect(move || {
        if help_open.get() || history.browsing() || scan.reviewing() || scan.finding() {
            refresh.set(None);
        }
    });
    let managing = move || {
        settings.get()
            && !adding.get()
            && !accounts.get()
            && !help_open.get()
            && !release_open.get()
            && !busy.get()
            && !forget_pending.get()
            && !unavailable
    };
    let overview = overview::Overview::new(book, panel, help_open, move || {
        managing() && !history.showing_activity()
    });
    let can_view_activity = move || {
        managing() && !overview.running() && lifecycle() == nsh_core::platform::Lifecycle::Active
    };
    effect(move || {
        if !can_view_activity() {
            untracked(move || history.hide_activity());
        }
    });
    let reset = move || {
        refresh.set(None);
        overview.clear();
        scan.clear();
        history.leave();
        waiting.stop("已停止等待");
        rows.set(vec![]);
        choosing.set(false);
        pause_confirm.set(None);
        forget_pending.set(false);
    };
    let select = move |entry: Option<sites::Site>| {
        if busy.get() {
            return false;
        }
        reset();
        adding.set(entry.is_none());
        settings.set(entry.is_none());
        if let Some(site) = entry {
            return_to.set(None);
            let confirmed = history.resume(&book.get(), &site);
            host.set(site.host);
            mac.set(site.code);
            status.set(
                if confirmed {
                    "已选择连接，请刷新申请，核对 Mac 和服务模式"
                } else {
                    HISTORY_UNAVAILABLE
                }
                .into(),
            );
            confirmed
        } else {
            return_to.set(book.with(|b| b.selected(&host.get(), &mac.get()).cloned()));
            host.set(String::new());
            mac.set(String::new());
            status.set("填写新连接并刷新申请，验证成功后保存".into());
            true
        }
    };
    // Manual refresh and foreground waiting use identical verification.
    // None means an authenticated, empty inbox with no warning or notice.
    let present = move |original: &Book,
                        h: &str,
                        code: &str,
                        inbox: Inbox,
                        filter: Option<ReviewLink>|
          -> Result<Option<String>> {
        ensure!(
            host.get() == h && mac.get() == code && book.get() == *original,
            "connection changed"
        );
        let (_, id, _) = connection(h, code)?;
        ensure!(inbox.mac == id, "Mac unavailable");
        if !scan.matches(h, code, &inbox) {
            return Ok(Some(
                "连接与扫码时的服务模式或身份不符，未保存。请核对 Mac".into(),
            ));
        }
        // A lookup and a warning both skip Keychain commit. Recheck the
        // stored identity here too, in case it changed during transport.
        if filter.is_some() || inbox.warning().is_some() {
            if Book::load().ok().as_ref() != Some(original) {
                history.clear();
                return Ok(Some(HISTORY_UNAVAILABLE.into()));
            }
            if original.check_reply(h, code, &inbox).is_err() {
                return Ok(Some("连接身份或服务模式不符，未显示申请。".into()));
            }
            if let Some(warning) = inbox.warning() {
                return Ok(Some(warning.into()));
            }
        }
        let notice = inbox.pause_notice()?;
        if let Some(link) = filter {
            // Never commit/reorder sites, show another entry or present decision
            // buttons on link delivery. Verify the entire inbox as usual.
            if !original
                .selected(h, code)
                .is_some_and(|s| s.verified_mode())
            {
                return Ok(Some("连接身份或服务模式不符，未显示申请。".into()));
            }
            let preview = inbox.service == "preview";
            let found = match inbox::find(inbox.grants, preview, link, now()) {
                Ok(entry) => entry,
                Err(note) => return Ok(Some(format!("{note}{notice}"))),
            };
            let mut matches = vec![found];
            if review.open(&mut matches) != 0 {
                return Ok(Some(format!(
                    "无法确认此申请仍在有效期内，请核对设备时间后刷新。{notice}"
                )));
            }
            choosing.set(true);
            rows.set(matches);
            return Ok(Some(format!(
                "已验证 Mac · 请点开唯一匹配项，核对完整申请。{notice}"
            )));
        }
        let Ok(verified) = original.verified(h, code, &inbox) else {
            return Ok(Some("服务模式或申请与当前连接不符，请在 Mac 核对".into()));
        };
        if original.commit(&verified).is_err() {
            history.clear();
            return Ok(Some("未能确认钥匙串保存结果，请重新打开应用核对".into()));
        }
        scan.clear();
        return_to.set(None);
        if adding.get()
            && let Some(site) = verified.selected(h, code)
            && !history.resume(&verified, site)
        {
            return Ok(Some(HISTORY_UNAVAILABLE.into()));
        }
        book.set(verified);
        adding.set(false);
        settings.set(false);
        if !waiting.running() && lifecycle() == nsh_core::platform::Lifecycle::Active {
            refresh.set(
                inbox
                    .refresh_code
                    .as_str()
                    .filter(|code| devkey_protocol::pairing::valid_refresh_code(code))
                    .map(|code| {
                        (
                            format!("本次刷新码 · {code}"),
                            nsh_core::time::now() + std::time::Duration::from_secs(30),
                        )
                    }),
            );
            desktop.set(inbox.desktop_label().map(|label| {
                (
                    label,
                    nsh_core::time::now() + std::time::Duration::from_secs(30),
                )
            }));
        }
        let mut list: Vec<_> = inbox
            .grants
            .into_iter()
            .filter(|g| matches!(g.state.as_str(), "waiting" | "active" | "applied"))
            .collect();
        let skipped = review.open(&mut list);
        let n = list.len();
        choosing.set(n > 1);
        rows.set(list);
        if skipped != 0 {
            return Ok(Some(format!(
                "已验证 Mac · 可处理的申请 {n}{notice}。已跳过 {skipped} 条过期或时间异常的申请，请核对设备时间"
            )));
        }
        Ok((n > 0 || !notice.is_empty()).then(|| format!("已验证 Mac · 可处理的申请 {n}{notice}")))
    };
    let can_wait = move || {
        !scan.finding()
            && !unavailable
            && !settings.get()
            && !help_open.get()
            && !release_open.get()
            && !accounts.get()
            && !history.browsing()
            && rows.with(Vec::is_empty)
            && saved_site().is_some()
    };
    let toggle_wait = move || {
        if waiting.running() {
            waiting.stop(if waiting.tracking() {
                "已停止跟踪，未请求撤销或恢复。请在 Mac 核对当前状态。"
            } else {
                "已停止等待"
            });
            return;
        }
        if busy.get() || !can_wait() {
            return;
        }
        let Some(site) = saved_site() else { return };
        let target = site.clone();
        waiting.start(
            move || {
                let current = site.clone();
                async move {
                    ensure!(
                        can_wait()
                            && saved_site().as_ref() == Some(&current)
                            && Book::load()? == book.get(),
                        "connection changed"
                    );
                    wait::read(current).await
                }
            },
            move |inbox| {
                ensure!(
                    can_wait() && saved_site().as_ref() == Some(&target),
                    "connection changed"
                );
                present(&book.get(), &target.host, &target.code, inbox, None)
            },
        );
    };
    let start_tracking = move |prior: confirmation::Last| {
        let verify = move |decision: &confirmation::Last| {
            let site = saved_site().context("no verified site")?;
            ensure!(
                !busy.get()
                    && can_wait()
                    && history.can_track(decision, &site)
                    && Book::load()? == book.get(),
                "decision or pairing changed"
            );
            Ok(site)
        };
        if waiting.running() || busy.get() || !can_wait() {
            return;
        }
        if verify(&prior).is_err() {
            status.set("无法核实本机决定或配对信息，请在 Mac 检查。".into());
            return;
        }
        waiting.track(prior, verify, move |verified| history.confirm(verified));
    };
    // Clearing the inbox removes the tapped button immediately. Keep the
    // request and its acknowledgement alive for the lifetime of this screen.
    let screen_owner = Owner::current();
    let run = move |action: &'static str,
                    lookup: Option<confirmation::Last>,
                    filter: Option<ReviewLink>| {
        if help_open.get()
            || scan.editing()
            || scan.find.get() != filter
            || (filter.is_some() && (action != "inbox" || !can_find()))
        {
            return;
        }
        let baseline = action == receipt::BASELINE_QUERY;
        let querying = baseline || action == receipt::QUERY;
        let read = action == "inbox" || querying;
        if lifecycle() != nsh_core::platform::Lifecycle::Active
            || busy.get()
            || unavailable
            || scan.reviewing()
            || (choosing.get() && !read)
        {
            return;
        }
        if querying != lookup.is_some()
            || (baseline && !history.browsing())
            || (history.browsing() && !read)
        {
            return;
        }
        if let Some(prior) = &lookup
            && (!history.contains(prior) || (baseline && !history.can_recheck(prior)))
        {
            status.set("本机查询入口已过期，请在 Mac 核实。".into());
            return;
        }
        let from_list = history.browsing() && lookup.is_some();
        history.close();
        waiting.stop("已停止等待");
        forget_pending.set(false);
        let h = host.get();
        let code = mac.get();
        let selected = rows.get().into_iter().next();
        let pending = pause_confirm.get();
        pause_confirm.set(None);
        if action == PAUSE_ENVIRONMENT {
            let Some(e) = selected.as_ref().filter(|e| e.offers(action)) else {
                return;
            };
            if pending.as_ref() != Some(&e.scope.id) {
                pause_confirm.set(Some(e.scope.id.clone()));
                return;
            }
        }
        if action == "session"
            && selected
                .as_ref()
                .is_some_and(|e| e.scope.operation != "service.restart")
        {
            status.set("网络测试不能使用服务重启授权".into());
            return;
        }
        let Ok((url, m, pin)) = connection(&h, &code) else {
            status.set("请填写 HTTPS 域名和 Mac 配对码".into());
            return;
        };
        let original = book.get();
        if original.check(&h, &code).is_err() {
            status.set("与已保存的域名、Mac ID 或公钥冲突，或已达连接上限。请核对连接设置".into());
            return;
        }
        if !read
            && !original
                .selected(&h, &code)
                .zip(selected.as_ref())
                .is_some_and(|(site, e)| site.accepts(e))
        {
            reset();
            history.clear();
            status.set("请重新验证当前 Mac".into());
            return;
        }
        if !Book::load().is_ok_and(|saved| saved == original) {
            reset();
            history.clear();
            status.set("无法核实钥匙串记录，请解锁并重新打开应用".into());
            return;
        }
        if !read {
            // A cancelled biometric prompt must not leave the previous
            // decision's lookup button next to the new request's status.
            history.begin();
        }
        busy.set(true);
        scan.close_lookup();
        rows.set(vec![]);
        choosing.set(false);
        status.set("处理中…".into());
        let exchange = async move {
            let mut signed = None;
            let mut lost_pairing = false;
            let mut recheck_pairing = || -> Result<()> {
                lost_pairing = !Book::load().is_ok_and(|saved| saved == original);
                ensure!(!lost_pairing, "pairing changed");
                Ok(())
            };
            let outcome = async {
                let p = if let Some(prior) = &lookup {
                    ensure!(history.contains(prior), "expired decision");
                    let site = saved_site().context("no verified site")?;
                    if baseline {
                        ensure!(history.can_recheck(prior), "superseded decision");
                        prior.baseline_query(&site, now())?
                    } else {
                        prior.query(&site, now())?
                    }
                } else {
                    if !read {
                        review.check(selected.as_ref().context("no selection")?)?;
                    }
                    let p = request(&m, selected.as_ref(), action, now(), enclave::sign)?;
                    if !read {
                        let site = saved_site().context("no verified site")?;
                        let entry = selected.as_ref().context("no selection")?;
                        // Signing can block on the user's biometric prompt.
                        review.check(entry)?;
                        recheck_pairing()?;
                        signed = Some(history.remember_signed(site, entry, &p)?);
                    }
                    p
                };
                // Bound the transport after signing. A lost reply is ambiguous:
                // never resend a decision or advance to a different request.
                let limit = if baseline || action == "inbox" {
                    wait::READ_TIMEOUT
                } else {
                    std::time::Duration::from_secs(45)
                };
                let until = nsh_core::time::now() + limit;
                let body = wait::bounded(send(url, &pin, &p), until)
                    .await
                    .filter(|_| nsh_core::time::now() < until)
                    .context(inbox::ReadError::Timeout)??;
                ensure!(host.get() == h && mac.get() == code, "Connection changed");
                if action != "inbox" {
                    recheck_pairing()?;
                }
                if let Some(prior) = &lookup {
                    ensure!(history.contains(prior), "expired decision");
                    if baseline {
                        ensure!(
                            history.can_recheck(prior)
                                && lifecycle() == nsh_core::platform::Lifecycle::Active,
                            "baseline no longer visible"
                        );
                        return prior.describe_baseline(&body);
                    }
                    return prior.describe(&body);
                }
                if action == "inbox" {
                    ensure!(
                        lifecycle() == nsh_core::platform::Lifecycle::Active,
                        "inbox no longer visible"
                    );
                    let inbox: Inbox = serde_json::from_str(&body)?;
                    Ok::<_, anyhow::Error>(
                        present(&original, &h, &code, inbox, filter)?
                            .unwrap_or_else(|| "已验证 Mac · 暂无可处理的申请".into()),
                    )
                } else {
                    let result: serde_json::Value = serde_json::from_str(&body)?;
                    if action == PAUSE_ENVIRONMENT {
                        let env = selected
                            .as_ref()
                            .and_then(|e| e.scope.environment())
                            .context("Invalid environment")?;
                        ensure!(
                            result["id"] == p.id
                                && result["environment"] == env
                                && result["state"] == "paused",
                            "Unexpected pause"
                        );
                        return Ok(if result["saved"] == true {
                            format!("环境 {env} 已暂停并保存。恢复需在 Mac 操作。")
                        } else {
                            format!("环境 {env} 已暂停，但未确认保存。请在 Mac 重试，暂勿重启。")
                        });
                    }
                    let state = match action {
                        "deny" => "denied",
                        "revoke" => "revoked",
                        _ => "active",
                    };
                    ensure!(
                        result["id"] == p.id && result["state"] == state,
                        "Unexpected response"
                    );
                    let outcome = match action {
                        "deny" => "已拒绝",
                        "revoke" => "已撤销",
                        _ => "已批准",
                    };
                    let check = selected
                        .as_ref()
                        .context("missing entry")?
                        .scope
                        .check_code();
                    Ok(format!(
                        "Mac 已确认 · {outcome} · 核对码 {check}。请刷新查看状态"
                    ))
                }
            }
            .await;
            if lost_pairing {
                history.clear();
                busy.set(false);
                status.set(
                    if !read && signed.is_none() {
                        "无法核实配对，未发送决定。请解锁并重新打开应用。"
                    } else {
                        "无法核实配对，已清空查询入口。请在 Mac 核对原决定，勿重复提交。"
                    }
                    .into(),
                );
                return;
            }
            if action == "inbox" {
                review.finish_read();
            } else if outcome.is_ok()
                && let Some(prior) = lookup.as_ref().or(signed.as_ref())
            {
                // The direct reply is bound to this encrypted exchange. Readbacks
                // additionally verify the digest of the original signed packet.
                history.confirm(prior);
            }
            busy.set(false);
            status.set(outcome.unwrap_or_else(|error| {
                if baseline {
                    "未能复查网络设置。请在 Mac 核对，无需重新审批。".into()
                } else if from_list {
                    "未能核实所选决定。请在 Mac 核对原申请，勿重复提交。".into()
                } else if action == receipt::QUERY {
                    "未能核实上次决定。记录可能已过期、服务重启或连接中断。请在 Mac 核实，勿重复提交。".into()
                } else if !read && signed.is_none() {
                    "未发送决定。请核对申请有效期和生物识别结果。".into()
                } else if !read
                    && let Some(entry) = selected
                {
                    format!(
                        "未确认结果 · 核对码 {}。请核实上次决定，勿重复提交。",
                        entry.scope.check_code()
                    )
                } else {
                    inbox::failure(&error).into()
                }
            }))
        };
        let task = screen_owner.run(|| spawn(exchange));
        if action == "inbox" && busy.get() {
            review.reading(task);
        }
    };
    let allowed =
        move |kind: &'static str| rows.with(|list| list.first().is_some_and(|e| e.offers(kind)));
    let is_cloud = move || {
        rows.with(|list| {
            list.first()
                .is_some_and(|e| catalog::cloud(&e.scope.resource).is_some())
        })
    };
    let action = move |label: &'static str, kind: &'static str| {
        let primary = matches!(kind, "inbox" | "once" | "issue" | grant::VERIFY);
        dynamic(move || {
            let bound = if kind == "inbox" {
                None
            } else {
                rows.with(|list| review::Target::capture(saved_site(), list, pause_confirm.get()))
            };
            button()
                .disabled(move || busy.get())
                .disabled_style(|style| style.opacity(0.5))
                .items_center()
                .p_3()
                .rounded(px(12.))
                .bg(move || {
                    if primary {
                        theme().primary
                    } else {
                        theme().secondary
                    }
                })
                .on_press(move || {
                    if kind != "inbox" {
                        let current = saved_site();
                        if choosing.get()
                            || !bound.as_ref().is_some_and(|target| {
                                rows.with(|list| {
                                    target.matches(
                                        current.as_ref(),
                                        list,
                                        pause_confirm.get().as_deref(),
                                    )
                                })
                            })
                        {
                            return;
                        }
                    }
                    run(kind, None, None)
                })
                .child(text(label).text_color(move || {
                    if primary {
                        theme().primary_foreground
                    } else {
                        theme().foreground
                    }
                }))
        })
    };
    let form = move || {
        view()
            .gap_3()
            .child(
                text("连接你的 Mac")
                    .text_size(px(19.))
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(
                text("将公钥粘贴到 Mac 的「接入设置」。保持此页空白，用系统相机扫码，或手动填写域名和配对码。")
                    .text_color(move || theme().muted_foreground),
            )
            .child(
                button()
                    .p_3()
                    .bg(move || theme().secondary)
                    .rounded(px(10.))
                    .on_press(move || {
                        if busy.get() {
                            return;
                        }
                        match enclave::pair() {
                            Ok(keys) => {
                                let Some((_, fingerprint)) = keys.split_once('.').and_then(|(reader,approver)|
                                    devkey_protocol::phone_keys(reader,approver).ok()) else {
                                    status.set("无法核对手机公钥".into());
                                    return;
                                };
                                spawn(async move {
                                    status.set(
                                        if matches!(
                                            set_clipboard_text(keys).await,
                                            ClipboardWrite::Failed
                                        ) {
                                            "复制失败".into()
                                        } else {
                                            format!("请在 Mac 上粘贴两把公钥，并核对手机指纹\n{fingerprint}")
                                        },
                                    )
                                });
                            }
                            Err(_) => status.set("请在已启用生物识别的 iPhone 上配对".into()),
                        }
                    })
                    .child(text("复制配对公钥")),
            )
            .child(
                input()
                    .value(move || host.get())
                    .text_color(move || theme().foreground)
                    .rounded(px(10.))
                    .placeholder("桥接域名，如 mac.example.com")
                    .on_change(move |s: &str| {
                        if busy.get() {
                            return;
                        }
                        reset();
                        status.set("请刷新申请，验证 Mac 身份".into());
                        host.set(s.trim().to_ascii_lowercase())
                    })
                    .p_3()
                    .border_1()
                    .border_color(move || theme().input),
            )
            .child(
                input()
                    .value(move || mac.get())
                    .text_color(move || theme().foreground)
                    .rounded(px(10.))
                    .placeholder("Mac 配对码 · devkey pairing")
                    .on_change(move |s: &str| {
                        if busy.get() {
                            return;
                        }
                        reset();
                        status.set("请刷新申请，验证 Mac 身份".into());
                        mac.set(s.trim().to_owned())
                    })
                    .p_3()
                    .border_1()
                    .border_color(move || theme().input),
            )
    };
    let selected_label = move || {
        book.with(|b| {
            b.selected(&host.get(), &mac.get())
                .map(sites::Site::label)
                .unwrap_or_default()
        })
    };
    let connections = move || {
        let mut list = view().gap_2();
        for index in 0..sites::LIMIT {
            list = list.child(when(
                move || book.with(|b| b.all().len() > index),
                move || {
                    button()
                        .p_3()
                        .rounded(px(10.))
                        .bg(move || theme().secondary)
                        .disabled(move || busy.get())
                        .on_press(move || {
                            if let Some(site) = book.with(|b| b.all().get(index).cloned()) {
                                select(Some(site));
                            }
                        })
                        .child(text(move || {
                            book.with(|b| {
                                b.all()
                                    .get(index)
                                    .map(|site| overview.label(site))
                                    .unwrap_or_default()
                            })
                        }))
                },
            ));
            list = list.child(overview.shortcuts(index, move |site, link, code| {
                if settings.get()
                    && !accounts.get()
                    && !help_open.get()
                    && !release_open.get()
                    && !forget_pending.get()
                    && !adding.get()
                    && select(Some(site))
                    && can_find()
                {
                    scan.find.set(Some(link));
                    status.set(format!(
                        "已选择核对码 {code}。请核对 Mac 后刷新，尚未批准。"
                    ));
                }
            }));
        }
        list
    };
    let pairing = move || {
        let forget = move || {
            if busy.get() {
                return;
            }
            if !forget_pending.get() {
                forget_pending.set(true);
                return;
            }
            forget_pending.set(false);
            let old = book.get();
            let Ok(next) = old.without(&host.get(), &mac.get()) else {
                return;
            };
            if old.commit(&next).is_err() {
                history.clear();
                status.set("移除未确认，请重新打开应用核对".into());
                return;
            }
            let next_site = next.all().first().cloned();
            history.retain_saved(&next);
            book.set(next);
            if select(next_site) {
                status.set("已移除此连接，Mac 上的授权不变".into());
            }
        };
        let manage = move || {
            let warning = "移除前请先关闭提醒。移除只清除本机记录，撤销手机权限请在 Mac 上操作。";
            view()
                .gap_2()
                .child(when(
                    move || book.with(|b| b.all().len() < sites::LIMIT),
                    move || {
                        button()
                            .p_3()
                            .rounded(px(10.))
                            .bg(move || theme().secondary)
                            .on_press(move || {
                                select(None);
                            })
                            .child(text("添加连接"))
                    },
                ))
                .child(when(
                    move || !forget_pending.get(),
                    move || history.retention(busy, status),
                ))
                .child(text(move || format!("当前连接 · {}", selected_label())))
                .child(when(
                    move || saved_site().is_some() && !forget_pending.get(),
                    move || alerts::panel(saved_site, book, busy, status),
                ))
                .child(when(move || forget_pending.get(), move || text(warning)))
                .child(
                    button()
                        .p_2()
                        .disabled(move || busy.get())
                        .on_press(forget)
                        .child(text(move || {
                            if forget_pending.get() {
                                "确认移除当前连接"
                            } else {
                                "移除当前连接"
                            }
                        })),
                )
                .child(when(
                    move || forget_pending.get(),
                    move || {
                        button()
                            .p_2()
                            .on_press(move || forget_pending.set(false))
                            .child(text("取消移除"))
                    },
                ))
        };
        let mut panel = view().gap_2();
        if let Some(id) = build_id::current() {
            panel = panel.child(build_id::card(id));
        }
        panel
            .child(when(
                move || {
                    !overview.comparing()
                        && !history.showing_activity()
                        && book.with(|b| !b.all().is_empty())
                },
                move || {
                    text(move || {
                        book.with(|b| format!("选择连接 · {}/{}", b.all().len(), sites::LIMIT))
                    })
                    .font_weight(FontWeight::SEMIBOLD)
                },
            ))
            .child(overview.panel(accounts))
            .child(
                history.activity_panel(book, status, can_view_activity, move |site| {
                    select(Some(site))
                }),
            )
            .child(when(
                move || !history.showing_activity() && !overview.comparing(),
                connections,
            ))
            .child(
                when(
                    move || adding.get(),
                    move || {
                        when(
                            move || scan.visible(),
                            move || scan.card(host, mac, busy, status),
                        )
                        .otherwise(form)
                    },
                )
                .otherwise(move || {
                    when(
                        move || history.showing_activity(),
                        move || history.retention(busy, status),
                    )
                    .otherwise(move || when(move || !overview.comparing(), manage))
                }),
            )
    };
    let decisions = move || {
        view()
            .gap_3()
            .child(when(
                move || rows.with(|r| r.len() > 1),
                move || {
                    button()
                        .p_2()
                        .on_press(move || {
                            if !busy.get() {
                                pause_confirm.set(None);
                                choosing.set(true);
                            }
                        })
                        .child(text("返回申请列表"))
                },
            ))
            .child(
                text(move || {
                    rows.with(|r| r.first().map(|e| format!("核对码 {}", e.scope.check_code())).unwrap_or_default())
                })
                .text_size(px(22.))
                .font_weight(FontWeight::SEMIBOLD),
            )
            .child(review.countdown(rows))
            .child(
                text("请同时核对完整申请编号、目标和理由。")
                    .text_color(move || theme().muted_foreground),
            )
            .child(
                view()
                    .p_4()
                    .rounded(px(14.))
                    .bg(move || theme().secondary)
                    .child(text(move || {
                        rows.with(|r| r.first().map(describe).unwrap_or_default())
                    })),
            )
            .child(when(
                move || rows.with(|r| r.len() > 1),
                move || {
                    button()
                        .p_2()
                        .on_press(move || {
                            let mut list = rows.get();
                            if !busy.get() && list.len() > 1 {
                                pause_confirm.set(None);
                                list.rotate_left(1);
                                rows.set(list)
                            }
                        })
                        .child(text("下一条"))
                },
            ))
            .child(review::destination(rows, saved_site))
            .child(when(
                move || allowed(catalog::ASC_ACTION),
                move || action("允许核对一次 Apple 应用",catalog::ASC_ACTION),
            ))
            .child(when(
                move || allowed(catalog::ACTION) && is_cloud(),
                move || action("允许云端读取一次", catalog::ACTION),
            ))
            .child(when(
                move || allowed(catalog::ACTION) && !is_cloud(),
                move || action("允许读取一次 · 60 秒内有效", catalog::ACTION),
            ))
            .child(when(
                move || allowed(grant::VERIFY),
                move || action("允许本机校验一次 · 60 秒内", grant::VERIFY),
            ))
            .child(when(
                move || allowed("issue"),
                move || action("签发测试令牌 · 最长 5 分钟", "issue"),
            ))
            .child(when(
                move || allowed("renewable"),
                move || action("允许续期 · 总计最长 30 分钟", "renewable"),
            ))
            .child(when(
                move || allowed("once"),
                move || action("允许一次 · 60 秒内开始", "once"),
            ))
            .child(when(
                move || allowed(devkey_protocol::NETWORK_ROUNDS),
                move || action("同一目标 · 5 分钟内最多 3 轮", devkey_protocol::NETWORK_ROUNDS),
            ))
            .child(when(
                move || allowed("session"),
                move || action("允许本次会话 · 30 分钟内最多 10 次", "session"),
            ))
            .child(when(
                move || allowed("deny"),
                move || action("拒绝", "deny"),
            ))
            .child(when(
                move || allowed("revoke"),
                move || action("撤销现有授权", "revoke"),
            ))
            .child(when(move || allowed(PAUSE_ENVIRONMENT),move ||{
                when(move || pause_confirm.get().is_some(),move ||{
                    view().gap_2()
                    .child(text(move || {
                        let env=rows.with(|r|r.first().and_then(|e|e.scope.environment()).unwrap_or("").to_owned());
                        format!("暂停这台 Mac 的 {env} 环境？所有会话的测试令牌和模型列表授权都会失效。恢复需在 Mac 操作。")
                    }))
                    .child(action("确认暂停整个环境",PAUSE_ENVIRONMENT))
                    .child(button().p_2().on_press(move ||pause_confirm.set(None)).child(text("取消暂停")))
                }).otherwise(move || action("暂停此环境的全部网关授权",PAUSE_ENVIRONMENT))
            }))
    };
    // While a review is visible, only offer guidance alongside a verified
    // desktop hint. Opening it discards the snapshot, never the approval log.
    let can_help = move || {
        lifecycle() == nsh_core::platform::Lifecycle::Active
            && !help_open.get()
            && !release_open.get()
            && !busy.get()
            && !accounts.get()
            && !unavailable
            && !scan.finding()
            && !scan.visible()
            && !waiting.running()
            && !history.browsing()
            && if settings.get() {
                adding.get()
                    && book.with(|b| b.all().is_empty())
                    && host.get().is_empty()
                    && mac.get().is_empty()
            } else {
                saved_site().is_some()
            }
            && (desktop.get().is_some() || rows.with(Vec::is_empty))
    };
    let mac_screen = move || {
        view()
            .flex_1()
            .p_safe_area()
            .bg(move || theme().background)
            .text_color(move || theme().foreground)
            .child(
                scroll().flex_1().child(
                    view()
                        .gap_3()
                        .p_5()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .child(
                                    text("DevKey")
                                        .text_size(px(29.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .flex_1(),
                                )
                                .child(when(
                                    move || book.with(|b| !b.all().is_empty()),
                                    move || {
                                        button()
                                            .p_2()
                                            .disabled(move || busy.get())
                                            .on_press(move || {
                                                if busy.get() {
                                                    return;
                                                }
                                                reset();
                                                if adding.get() {
                                                    select(return_to.get());
                                                } else {
                                                    settings.set(!settings.get());
                                                    if !settings.get()
                                                        && let Some(site) = saved_site()
                                                        && !history.resume(&book.get(), &site)
                                                    {
                                                        status.set(HISTORY_UNAVAILABLE.into());
                                                        return;
                                                    }
                                                    status.set("请选择连接并刷新申请".into());
                                                }
                                            })
                                            .child(text(move || {
                                                if adding.get() {
                                                    "取消添加"
                                                } else if settings.get() {
                                                    "收起"
                                                } else {
                                                    "连接设置"
                                                }
                                            }))
                                    },
                                )),
                        )
                        .child(
                            when(move || !unavailable && settings.get(), pairing).otherwise(
                                move || {
                                    text(selected_label)
                                        .text_color(move || theme().muted_foreground)
                                },
                            ),
                        )
                        .child(when(
                            move || {
                                !unavailable
                                    && !scan.reviewing()
                                    && !scan.finding()
                                    && (!settings.get() || adding.get())
                            },
                            move || action("刷新申请", "inbox"),
                        ))
                        .child(when(
                            move || refresh.with(Option::is_some),
                            move || {
                                view()
                                    .gap_1()
                                    .child(text(move || {
                                        refresh.get().map(|(label, _)| label).unwrap_or_default()
                                    }))
                                    .child(
                                        text("仅供在 Mac 配对二维码下对照连接。")
                                            .text_color(move || theme().muted_foreground),
                                    )
                            },
                        ))
                        .child(when(
                            move || can_find() && scan.find.with(Option::is_none),
                            move || scan.paste_card(status, can_find),
                        ))
                        .child(when(
                            move || scan.find.with(Option::is_some),
                            move || {
                                dynamic(move || {
                                    let wanted = scan.find.get();
                                    let cancel = wanted.clone();
                                    view()
                                        .gap_2()
                                        .child(text(
                                            "仅在当前连接查找。链接和二维码都不能证明申请来源。",
                                        ))
                                        .child(
                                            button()
                                                .p_3()
                                                .rounded(px(12.))
                                                .bg(move || theme().primary)
                                                .on_press(move || {
                                                    if wanted.is_some() {
                                                        run("inbox", None, wanted.clone());
                                                    }
                                                })
                                                .child(text("刷新并查找申请").text_color(
                                                    move || theme().primary_foreground,
                                                )),
                                        )
                                        .child(
                                            button()
                                                .p_2()
                                                .on_press(move || {
                                                    if !busy.get()
                                                        && cancel.is_some()
                                                        && scan.find.get() == cancel
                                                    {
                                                        scan.clear();
                                                        status
                                                            .set("已取消查找，未发送决定。".into());
                                                    }
                                                })
                                                .child(text("取消查找")),
                                        )
                                })
                            },
                        ))
                        .child(when(can_wait, move || {
                            button()
                                .p_3()
                                .rounded(px(12.))
                                .items_center()
                                .bg(move || theme().secondary)
                                .disabled(move || busy.get())
                                .on_press(toggle_wait)
                                .child(text(move || {
                                    if waiting.tracking() {
                                        "停止跟踪"
                                    } else if waiting.running() {
                                        "停止等待"
                                    } else {
                                        "等待申请 · 前台最多 2 分钟"
                                    }
                                }))
                        }))
                        .child(when(
                            move || {
                                can_wait()
                                    && !busy.get()
                                    && !waiting.running()
                                    && history.network_approval().is_some()
                            },
                            move || {
                                dynamic(move || {
                                    let decision = history.network_approval();
                                    let label = decision
                                        .as_ref()
                                        .map(|d| d.track_label())
                                        .unwrap_or_default();
                                    button()
                                        .p_3()
                                        .rounded(px(12.))
                                        .items_center()
                                        .bg(move || theme().secondary)
                                        .on_press(move || {
                                            if let Some(prior) = decision.clone()
                                                && history.network_approval().as_ref()
                                                    == Some(&prior)
                                            {
                                                start_tracking(prior);
                                            }
                                        })
                                        .child(text(label))
                                })
                            },
                        ))
                        .child(when(
                            move || !overview.comparing(),
                            move || text(move || status.get()),
                        ))
                        .child(when(
                            move || !overview.comparing() && desktop.get().is_some(),
                            move || {
                                text(move || {
                                    desktop
                                        .get()
                                        .map(|(message, _)| message)
                                        .unwrap_or_default()
                                })
                                .text_color(move || theme().muted_foreground)
                            },
                        ))
                        .child(when(
                            move || !settings.get() && !scan.finding(),
                            move || {
                                history.panel(
                                    busy,
                                    status,
                                    saved_site,
                                    move || {
                                        waiting.stop("已停止等待");
                                        pause_confirm.set(None);
                                        choosing.set(false);
                                        rows.set(vec![]);
                                        status.set("按核对码、决定和完整编号选择记录。".into());
                                    },
                                    move |prior, kind| run(kind, Some(prior), None),
                                    start_tracking,
                                )
                            },
                        ))
                        .child(when(
                            move || rows.with(|r| !r.is_empty()),
                            move || {
                                when(
                                    move || choosing.get(),
                                    move || review::picker(rows, choosing, busy),
                                )
                                .otherwise(decisions)
                            },
                        ))
                        .child(when(can_help, move || {
                            button()
                                .p_3()
                                .rounded(px(12.))
                                .items_center()
                                .bg(move || theme().secondary)
                                .on_press(move || {
                                    if !can_help() {
                                        return;
                                    }
                                    desktop.set(None);
                                    rows.set(vec![]);
                                    choosing.set(false);
                                    pause_confirm.set(None);
                                    if !settings.get() {
                                        status
                                            .set("请重新核对 Mac 和原桌面，手动刷新申请。".into());
                                    }
                                    help_open.set(true);
                                })
                                .child(text("查看 Mac 解锁方法"))
                        }))
                        .child(
                            button()
                                .p_3()
                                .on_press(move || {
                                    waiting.stop("已停止等待");
                                    scan.close_lookup();
                                    panel.dismiss_grant();
                                    accounts.set(!accounts.get());
                                })
                                .child(
                                    text(move || {
                                        if accounts.get() {
                                            "收起账号设置"
                                        } else {
                                            "独立部署账号设置"
                                        }
                                    })
                                    .text_color(move || theme().muted_foreground),
                                ),
                        )
                        .child(when(move || accounts.get(), move || panel.view()))
                        .child(when(
                            move || {
                                !accounts.get()
                                    && !busy.get()
                                    && rows.with(Vec::is_empty)
                                    && !scan.reviewing()
                                    && !scan.finding()
                                    && !history.browsing()
                            },
                            move || {
                                button()
                                    .p_3()
                                    .on_press(move || {
                                        if busy.get() || accounts.get() || !rows.with(Vec::is_empty)
                                        {
                                            return;
                                        }
                                        waiting.stop("已停止等待");
                                        release_open.set(true);
                                    })
                                    .child(text("离线发布审批"))
                            },
                        )),
                ),
            )
    };
    when(
        move || release_open.get(),
        move || release::page(release_open),
    )
    .otherwise(move || {
        when(
            move || help_open.get(),
            move || desktop_help::page(help_open, overview.has_return_selection()),
        )
        .otherwise(mac_screen)
    })
}

#[cfg(test)]
mod tests;
