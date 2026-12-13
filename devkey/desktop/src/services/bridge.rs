//! No network call on QR creation. Only allow an explicit HTTPS check of
//! the exact pairing displayed in this mode, through the bundled helper.
use super::*;
use devkey_protocol::pairing::Pairing;
use serde_json::{Value, json};

const FAILED: &str = "检查未完成。请核对应用、辅助程序及服务版本。";
pub(crate) fn check(system: bool, pair: Option<&Pairing>) -> Result<Output> {
    install::bundle(system, true)?;
    let mut cmd = codex::command(&helper()?, system);
    cmd.arg("bridge-check");
    if let Some(pair) = pair {
        if pair.system() != system {
            return Err(FAILED.into());
        }
        cmd.args(["--https", pair.host()]);
    }
    let output = cmd.output().map_err(|_| FAILED)?;
    message(
        system,
        pair.is_some(),
        output.status.success(),
        &output.stdout,
    )
    .map(Output::Message)
}

fn message(system: bool, https: bool, success: bool, bytes: &[u8]) -> Result<String> {
    let v: Value = serde_json::from_slice(bytes).map_err(|_| FAILED)?;
    let status = v["status"].as_str().ok_or(FAILED)?;
    let age = v["lastInboxSeconds"].as_u64();
    let route = if https { "https" } else { "local" };
    if success != (status == "verified")
        || (age.is_some() && !matches!(status, "verified" | "unverified"))
        || v != json!({"version":1,"preview":!system,"status":status,"route":route,"lastInboxSeconds":age})
    {
        return Err(FAILED.into());
    }
    let note = match status {
        "verified" if https => {
            "本次 HTTPS 检查收到了当前 Mac 的加密回复。请用 iPhone 切换到蜂窝网络再刷新。"
        }
        "verified" => "本机手机桥已通过加密检查。外网连通性需单独验证。",
        "unverified" if https => {
            "未验证 HTTPS 回复。先检查本机手机桥，再核对 DNS、证书、隧道端口和路径。"
        }
        "unverified" => "未验证本机回复。请检查当前模式的手机桥进程和端口。",
        "serviceUnavailable" => "授权服务无响应或版本不符。请检查模式与后台服务。",
        "phoneRevoked" => "当前手机已被撤销。请在 Mac 核对手机登记。",
        "recoveryRequired" => "网络尚待恢复，请先在 Mac 核对网络设置。",
        "stopped" => "授权服务已停止接收申请。请先核对本机状态。",
        "invalidHost" if https => "请重新核对二维码中的域名。",
        _ => return Err(FAILED.into()),
    };
    let evidence = match age {
        Some(n) => format!(" 检查开始时，距 Mac 上次收到签名刷新约 {n} 秒。"),
        None if matches!(status, "verified" | "unverified") => {
            " 本次启动后暂无签名刷新记录。".into()
        }
        _ => String::new(),
    };
    Ok(format!("{note}{evidence}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bridge_check_messages_bind_route_mode_exit_and_signed_read_age() {
        for system in [true, false] {
            for https in [true, false] {
                let v = json!({"version":1,"status":"verified","preview":!system,
                    "route":if https{"https"}else{"local"},"lastInboxSeconds":12});
                let show = |v: &Value, s| message(system, https, s, v.to_string().as_bytes());
                let note = show(&v, true).unwrap();
                assert!(note.contains("12 秒") && note.contains("HTTPS") == https);
                assert!(show(&v, false).is_err());
                for (k, bad) in [
                    ("preview", json!(system)),
                    ("route", json!(if https { "local" } else { "https" })),
                    ("status", json!("unexpected")),
                    ("detail", json!("injected")),
                    ("lastInboxSeconds", json!(-1)),
                ] {
                    let mut invalid = v.clone();
                    invalid[k] = bad;
                    assert_eq!(show(&invalid, true).unwrap_err(), FAILED);
                }
                let mut failure = v;
                failure["lastInboxSeconds"] = Value::Null;
                failure["status"] = json!("unverified");
                assert!(show(&failure, false).unwrap().contains("暂无签名刷新"));
                for status in [
                    "phoneRevoked",
                    "stopped",
                    "recoveryRequired",
                    "serviceUnavailable",
                ] {
                    failure["status"] = json!(status);
                    assert!(!show(&failure, false).unwrap().contains("签名刷新"));
                }
            }
        }
    }
}
