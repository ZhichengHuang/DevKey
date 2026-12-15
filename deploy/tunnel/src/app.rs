//! Public installation guidance only. Does not load a tunnel plan or device data.
use super::{OsString, Result, pair};
use qrcodegen::{QrCode, QrCodeEcc};
use std::io::{self, Write};

const SOURCE: &str = "https://github.com/ZhichengHuang/DevKey";
const GUIDE: &str =
    "https://github.com/ZhichengHuang/DevKey/blob/main/docs/apple.md#iphone-%E7%9C%9F%E6%9C%BA";
const USAGE: &str = "devkey-tunnel app [--json|--qr]";

fn report() -> serde_json::Value {
    serde_json::json!({
        "schema": 1,
        "platform": "iPhone",
        "distribution": "development-build",
        "source": SOURCE,
        "guide": GUIDE,
        "installUrl": null,
        "approvalUniversalLinks": false,
        "pairing": "devkey-pair",
        "approval": "signed-inbox",
        "deviceChecked": false
    })
}

pub(super) fn guide_qr((cols, rows): (usize, usize)) -> Result<String> {
    let qr = QrCode::encode_text(GUIDE, QrCodeEcc::Medium).map_err(|_| USAGE)?;
    let width = qr.size() as usize + 8;
    if cols <= width || rows < width.div_ceil(2) + 4 {
        return Err("Enlarge the terminal or run devkey-tunnel app without --qr.");
    }
    let mut text = pair::cells(&qr);
    text.push_str("DevKey / iPhone build guide on GitHub\n");
    text.push_str("No installation, pairing or approval.\n");
    Ok(text)
}

fn output(args: &[OsString], terminal: impl FnOnce() -> Result<(usize, usize)>) -> Result<String> {
    match args {
        [] => Ok(format!(
            "DevKey for iPhone\n在 Apple Silicon Mac 上使用个人开发者签名，从源码构建并安装到指定手机。模拟器包无法安装到真机。\n{GUIDE}\n本版本不提供直接安装链接，不支持从网页链接批准申请。完成登记后，在 Mac 上单独显示配对码，连接后在手机内刷新并核对申请。\n运行 devkey-tunnel app --qr 仅显示公开指南二维码。未检查设备或站点。\n"
        )),
        [flag] if flag == "--json" => Ok(format!("{}\n", report())),
        [flag] if flag == "--qr" => guide_qr(terminal()?),
        _ => Err(USAGE),
    }
}

pub(super) fn show(args: &[OsString]) -> Result<()> {
    let text = output(args, pair::terminal)?;
    io::stdout()
        .lock()
        .write_all(text.as_bytes())
        .map_err(|_| "Could not display the iPhone guide.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_device_or_web_install_claims() {
        let never = || panic!("no terminal access for plain text or JSON");
        assert!(output(&[], never).unwrap().contains(GUIDE));
        let value: serde_json::Value =
            serde_json::from_str(&output(&["--json".into()], never).unwrap()).unwrap();
        assert_eq!(value["guide"], GUIDE);
        assert_eq!(value["installUrl"], serde_json::Value::Null);
        assert_eq!(value["approvalUniversalLinks"], false);
        assert_eq!(value["deviceChecked"], false);
    }

    #[test]
    fn no_custom_destinations_or_noninteractive_qr() {
        for args in [
            vec!["https://example.org"],
            vec!["--qr", "https://example.org"],
            vec!["--open"],
            vec!["--json", "--qr"],
        ] {
            let args = args.into_iter().map(OsString::from).collect::<Vec<_>>();
            assert_eq!(output(&args, || panic!()), Err(USAGE));
        }
        assert_eq!(output(&["--qr".into()], || Err("blocked")), Err("blocked"));
    }
}
