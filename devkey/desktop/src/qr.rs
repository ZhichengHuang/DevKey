//! Generate the QR entirely on this Mac, without a file, remote encoder or clipboard.
use devkey_protocol::pairing::Pairing;
use nsh_core::prelude::*;
use qrcodegen::{QrCode, QrCodeEcc};
use serde_json::Value;

pub fn mode_matches(system: bool, mode: &str) -> bool {
    if system {
        mode == "network-only" || mode.starts_with("devkey.test.")
    } else {
        mode == "preview"
    }
}

pub fn build(system: bool, host: &str, code: &str, state: &Value) -> Result<Pairing, String> {
    let hint = Pairing::new(&host.trim().to_ascii_lowercase(), code, system)
        .map_err(|_| "请检查桥接域名和本机配对码".to_string())?;
    let mode = state["service"].as_str().ok_or("无法确认服务模式")?;
    let valid = mode_matches(system, mode);
    if !valid
        || state["stopped"] != false
        || state["phoneRevoked"] != false
        || state["recoveryRequired"] != false
        || state["mac"] != code.split_once('.').unwrap().0
    {
        return Err("请先核对授权服务状态、模式和手机配对".into());
    }
    Ok(hint)
}

type Bar = (usize, usize, usize, usize);
fn modules(url: &str) -> (usize, Vec<Bar>) {
    // At most 384 ASCII bytes. Use integral pixels and a four-module quiet
    // zone, regardless of the desktop appearance.
    let qr = QrCode::encode_text(url, QrCodeEcc::Medium).expect("bounded pairing URL");
    let width = qr.size() + 8;
    let pixel = (288 / width) as usize;
    let size = width as usize * pixel;
    let mut bars = Vec::new();
    for y in 0..qr.size() {
        let mut x = 0;
        while x < qr.size() {
            if !qr.get_module(x, y) {
                x += 1;
                continue;
            }
            let first = x;
            while x < qr.size() && qr.get_module(x, y) {
                x += 1;
            }
            bars.push((
                (first + 4) as usize * pixel,
                (y + 4) as usize * pixel,
                (x - first) as usize * pixel,
                pixel,
            ));
        }
    }
    (size, bars)
}

fn image(url: &str) -> impl IntoElement {
    let (size, bars) = modules(url);
    let size = size as f32;
    let mut drawing = Painter::new()
        .fill_color(rgb(0xffffff))
        .fill_rect(0., 0., size, size)
        .fill_color(rgb(0));
    for (x, y, w, h) in bars {
        drawing = drawing.fill_rect(x as f32, y as f32, w as f32, h as f32);
    }
    canvas(drawing).w(px(size)).h(px(size))
}

pub fn review(link: &devkey_protocol::pairing::ReviewLink) -> impl IntoElement {
    view()
        .items_center()
        .gap_2()
        .child(image(link.url()))
        .child(text(
            "用 iPhone 相机扫码，在已配对的连接中查找。扫码不会批准。",
        ))
}

pub fn display(pair: Pairing) -> impl IntoElement {
    view()
        .items_center()
        .gap_2()
        .child(image(&pair.url()))
        .child(text(pair.summary()))
        .child(text(
            "用 iPhone 系统相机扫码。核对两端的域名、模式和连接指纹，再填入连接。",
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const ID: &str = "00000000-0000-4000-8000-000000000001";
    fn code() -> String {
        format!(
            "{ID}.{}",
            devkey_protocol::wire::Identity::load(&[7; 32])
                .unwrap()
                .public()
        )
    }
    #[test]
    fn validates_service_status_and_binds_all_link_fields() {
        let state = json!({"service":"preview","phoneRevoked":false,"stopped":false,"recoveryRequired":false,"mac":ID});
        let preview = build(false, " Test.Example.org ", &code(), &state).unwrap();
        let link = preview.url();
        assert_eq!(
            link,
            format!("devkey-pair://mac/v1/preview/test.example.org/{}", code())
        );
        assert!(Pairing::parse(&link).unwrap() == preview);
        assert!(build(true, "test.example.org", &code(), &state).is_err());
        for field in ["phoneRevoked", "stopped", "recoveryRequired", "mac"] {
            let mut bad = state.clone();
            bad[field] = json!(true);
            assert!(build(false, "test.example.org", &code(), &bad).is_err());
        }
        for changed in [
            link.replace("/preview/", "/system/"),
            link.replace("test.", "other."),
            link.replace("000001.", "000002."),
            link.replace(
                &code(),
                &format!(
                    "{ID}.{}",
                    devkey_protocol::wire::Identity::load(&[9; 32])
                        .unwrap()
                        .public()
                ),
            ),
        ] {
            assert_ne!(
                Pairing::parse(&changed).unwrap().fingerprint(),
                preview.fingerprint()
            );
        }
    }
    #[test]
    fn independent_decoder_reads_displayed_pixels_for_both_modes() {
        let long = format!("{0}.{0}.{0}.{1}", "a".repeat(63), "t".repeat(61));
        for host in ["mac.example.org", long.as_str()] {
            for system in [false, true] {
                let hint = Pairing::new(host, &code(), system).unwrap();
                let decoded = decode_pixels(&hint.url());
                assert!(Pairing::parse(&decoded).unwrap() == hint);
            }
        }
    }
    fn decode_pixels(url: &str) -> String {
        let (size, bars) = modules(url);
        assert!(size <= 288);
        let mut pixels = vec![false; size * size];
        for (x, y, w, h) in bars {
            assert!(x >= 4 * h && y >= 4 * h && x + w <= size - 4 * h && y + h <= size - 4 * h);
            for row in y..y + h {
                pixels[row * size + x..row * size + x + w].fill(true)
            }
        }
        let mut image =
            rqrr::PreparedImage::prepare_from_bitmap(size, size, |x, y| pixels[y * size + x]);
        let grids = image.detect_grids();
        assert_eq!(grids.len(), 1);
        let (_, decoded) = grids[0].decode().unwrap();
        assert_eq!(decoded, url);
        decoded
    }
    #[test]
    fn review_uri_decodes_from_rendered_modules() {
        let url = format!("devkey-pair://review/v1/{}", "ab12".repeat(16));
        assert!(devkey_protocol::pairing::ReviewLink::parse(&decode_pixels(&url)).is_some());
    }
    #[component]
    fn Card() -> impl IntoElement {
        display(Pairing::new("test.example.org", &code(), false).unwrap())
    }
    #[test]
    fn pairing_card_renders_in_native_shell() {
        let mut app = nsh_testing::Headless::start(nsh_engine::EngineConfig::new(
            nsh_engine::Root::of::<Card>(),
        ))
        .unwrap();
        app.wait_for(
            &Pairing::new("test.example.org", &code(), false)
                .unwrap()
                .summary(),
        )
        .unwrap();
    }
}
