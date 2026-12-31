//! A review link is a local filter for one verified inbox. It is never a
//! delivery receipt, an instruction to switch Mac, or a reason to retry.
use super::{Entry, ReviewLink, catalog, grant};

#[derive(Debug)]
pub(super) enum ReadError {
    Timeout,
    Transport,
    Http,
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

pub(super) fn failure(error: &anyhow::Error) -> &'static str {
    match error.downcast_ref::<ReadError>() {
        Some(ReadError::Timeout) => {
            "读取超时，申请状态未知。请确认 Mac 保持唤醒、手机桥和隧道运行正常，再刷新。"
        }
        Some(ReadError::Transport) => {
            "无法连接手机桥，申请状态未知。请检查手机网络、域名和隧道后刷新。"
        }
        Some(ReadError::Http) => {
            "手机桥地址未返回可用回复，申请状态未知。请检查隧道、服务和配对状态。"
        }
        None => "未能验证 Mac 回复，申请状态未知。请核对配对信息和设备时间。",
    }
}

// Only a still-pending entry can reach the picker. For every other state
// show a fixed snapshot label, never another row or raw server-provided text.
pub(super) fn find(
    grants: Vec<Entry>,
    preview: bool,
    link: ReviewLink,
    at: u64,
) -> Result<Entry, &'static str> {
    const ABSENT: &str = "当前连接没有唯一匹配的待审批申请。请核对 Mac、理由和有效期。";
    const INVALID: &str = "无法核实此申请的状态，请回到原会话核对。";
    let mut matches = grants
        .into_iter()
        .filter(|g| ReviewLink::new(&g.scope, preview) == link);
    let Some(entry) = matches.next() else {
        return Err(ABSENT);
    };
    if matches.next().is_some() {
        return Err(ABSENT);
    }
    Err(match state(&entry).ok_or(INVALID)? {
        State::Waiting if entry.valid_deadline(at) => return Ok(entry),
        State::Waiting => "Mac 回复时仍待审批，但手机无法确认有效期。请核对设备时间后刷新。",
        State::Expired => "Mac 回复时此申请已过期。请回到原会话核对，勿重复执行。",
        State::Denied => "Mac 回复时此申请已拒绝。",
        State::Revoked if entry.scope.operation.starts_with("network.") => {
            "Mac 回复时此申请已撤销。网络是否恢复请另行核实。"
        }
        State::Revoked => "Mac 回复时此申请已撤销。",
        State::Reserved => "Mac 回复时模型列表读取次数已占用。结果请在原会话核实。",
        State::Active => "Mac 回复时此申请已批准。执行结果请另行核实。如需撤销，请刷新申请。",
        State::Applied => "Mac 回复时网络测试中。如需撤销，请刷新申请。恢复结果请另行核实。",
        State::Spent => "Mac 回复时此申请已无可用次数。请另行核实执行结果，勿重复执行。",
        State::Verified => "Mac 回复时本机校验已通过，测试令牌已注销。",
        State::Failed => "Mac 回复时本机校验未确认成功，授权已结束。",
    })
}

enum State {
    Waiting,
    Active,
    Reserved,
    Applied,
    Expired,
    Denied,
    Revoked,
    Spent,
    Verified,
    Failed,
}

// A model-list request can be reserved while the read is in flight.
// A network round keeps the applied state even after its last use.
fn state(entry: &Entry) -> Option<State> {
    let scope = &entry.scope;
    let verification =
        scope.operation == grant::OPERATION && grant::parse_verification(&scope.resource).is_some();
    let network = scope.operation.starts_with("network.");
    let limit = if network && entry.network_rounds {
        devkey_protocol::MAX_NETWORK_ROUNDS
    } else if scope.operation == "service.restart" {
        devkey_protocol::receipt::MAX_RESTART_USES
    } else {
        1
    };
    Some(match (entry.state.as_str(), entry.remaining) {
        ("waiting", 0) => State::Waiting,
        ("expired", 0) => State::Expired,
        ("denied", 0) => State::Denied,
        ("revoked", 0) => State::Revoked,
        ("active", 0)
            if matches!(
                scope.operation.as_str(),
                catalog::OPERATION | catalog::ASC_OPERATION
            ) =>
        {
            State::Reserved
        }
        ("active", n) if n > 0 && n <= limit => State::Active,
        ("applied", n) if network && n < limit => State::Applied,
        ("spent", 0) => State::Spent,
        ("verified", 0) if verification => State::Verified,
        ("failed", 0) if verification => State::Failed,
        _ => return None,
    })
}

pub(super) fn consistent(entry: &Entry) -> bool {
    state(entry).is_some()
}
