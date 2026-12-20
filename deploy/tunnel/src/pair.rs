//! Operator-only public connection hint for the selected, running bridge.
//! The terminal is a presentation surface, never a source of authorization.
use super::*;
use devkey_protocol::pairing::Pairing;
use qrcodegen::{QrCode, QrCodeEcc};
#[path = "../../grant/src/terminal_qr.rs"]
mod terminal_qr;
#[cfg(test)]
use terminal_qr::decode;
pub(super) use terminal_qr::{cells, terminal};

const TTY: &str = "Use a private interactive Mac terminal, without redirection, SSH or Codex.";
const INVALID: &str =
    "Cannot confirm the Mac pairing identity. Recheck the service and phone registration.";
const SMALL: &str = "Enlarge the terminal or use the Mac app to show the pairing QR.";
fn parse(bridge: &Bridge, bytes: &[u8]) -> Result<Pairing> {
    let code = std::str::from_utf8(bytes)
        .ok()
        .and_then(|v| v.strip_suffix('\n'))
        .ok_or(INVALID)?;
    Pairing::new(&bridge.host, code, bridge.system).map_err(|_| INVALID)
}

pub(super) fn read(helper: &Path, home: &Path, bridge: &Bridge) -> Result<Pairing> {
    let mut cmd = command(helper, home);
    if bridge.system {
        cmd.arg("--system");
    }
    let out = cmd.arg("pairing").output().map_err(|_| INVALID)?;
    if !out.status.success() {
        return Err(INVALID);
    }
    parse(bridge, &out.stdout)
}

pub(super) fn verified(
    mut identity: impl FnMut() -> Result<Pairing>,
    online: impl FnOnce() -> Result<()>,
) -> Result<Pairing> {
    let before = identity()?;
    online()?;
    if identity()? != before {
        return Err(INVALID);
    }
    Ok(before)
}

fn render(hint: &Pairing, (cols, rows): (usize, usize)) -> Result<String> {
    let qr = QrCode::encode_text(&hint.url(), QrCodeEcc::Medium).map_err(|_| INVALID)?;
    let width = qr.size() as usize + 8;
    let height = width.div_ceil(2);
    if cols <= width.max(68) || rows < height + 5 {
        return Err(SMALL);
    }
    let mut screen = cells(&qr);
    // Use ASCII for fixed layout. Wrap only validated DNS labels, without
    // allowing a last-column wrap to push the QR into scrollback.
    let mode = if hint.system() { "system" } else { "preview" };
    let id = hint.code().split_once('.').ok_or(INVALID)?.0;
    let mut remaining = hint.host();
    let mut lines = height + 4;
    while !remaining.is_empty() {
        let (part, rest) = remaining.split_at(remaining.len().min(cols - 1));
        screen.push_str(part);
        screen.push_str("\r\n");
        remaining = rest;
        lines += 1;
    }
    if rows < lines {
        return Err(SMALL);
    }
    screen.push_str(&format!("{mode}  Mac ID  {id}\r\nFingerprint   {}\r\nScan with iPhone Camera. Compare all fields before saving.\r\nEnter to hide (60 s). This does not revoke the link.",hint.fingerprint()));
    Ok(screen)
}

pub(super) fn display(hint: &Pairing) -> Result<()> {
    let screen = render(hint, terminal()?)?;
    terminal_qr::display(&screen, 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use devkey_protocol::wire::Identity;

    fn plan(system: bool) -> Bridge {
        Bridge {
            host: "mac-test.example.org".into(),
            system,
            credentials: "/unused".into(),
            config: "/unused".into(),
            socket: None,
            uuid: "unused".into(),
        }
    }

    fn code(seed: u8) -> String {
        format!(
            "00000000-0000-4000-8000-000000000001.{}\n",
            Identity::load(&[seed; 32]).unwrap().public()
        )
    }

    #[test]
    fn app_guide_decodes_to_public_build_instructions_only() {
        let screen = crate::app::guide_qr((100, 45)).unwrap();
        let (n, url) = decode(&screen);
        assert_eq!(
            url,
            "https://github.com/ZhichengHuang/DevKey/blob/main/docs/apple.md#iphone-%E7%9C%9F%E6%9C%BA"
        );
        assert!(Pairing::parse(&url).is_err());
        assert!(crate::app::guide_qr((n, 45)).is_err());
        assert!(crate::app::guide_qr((100, screen.lines().count())).is_err());
    }

    #[test]
    fn terminal_cells_decode_to_exact_iphone_link() {
        let max = format!("{0}.{0}.{0}.{1}", "a".repeat(63), "t".repeat(61));
        for system in [false, true] {
            let mut bridge = plan(system);
            for host in ["mac-test.example.org", max.as_str()] {
                bridge.host = host.into();
                let hint = parse(&bridge, code(3).as_bytes()).unwrap();
                let screen = render(&hint, (110, 65)).unwrap();
                assert!(!screen.contains(hint.code()) && !screen.contains("devkey-pair"));
                assert!(screen.contains(&hint.fingerprint()));
                assert!(screen.replace("\r\n", "").contains(host));
                assert!(screen.contains(if system {
                    "system  Mac ID"
                } else {
                    "preview  Mac ID"
                }));
                let (n, url) = decode(&screen);
                assert_eq!(url, hint.url());
                assert!(Pairing::parse(&url).unwrap() == hint);
                assert_eq!(render(&hint, (n, 65)), Err(SMALL));
                assert_eq!(render(&hint, (110, screen.lines().count() - 1)), Err(SMALL));
            }
        }
    }

    #[test]
    fn refuses_changed_identity_failed_route_and_noncanonical_output() {
        let good = code(4);
        let mut bridge = plan(false);
        for bad in [
            String::new(),
            good.trim().into(),
            format!("{good}{good}"),
            format!("\x1b[2J{good}"),
            format!("{good} "),
        ] {
            assert!(parse(&bridge, bad.as_bytes()).is_err());
        }
        bridge.host = "fake.example.org/other".into();
        assert!(parse(&bridge, good.as_bytes()).is_err());

        for system in [false, true] {
            let bridge = plan(system);
            let stable = || parse(&bridge, good.as_bytes());
            let checked = verified(stable, || Ok(())).unwrap();
            assert_eq!(checked.system(), system);
            assert_eq!(checked.host(), bridge.host);
            assert_eq!(verified(stable, || Err("offline")).err(), Some("offline"));
            let mut samples = [code(4), code(5)].into_iter();
            assert_eq!(
                verified(
                    || parse(&bridge, samples.next().unwrap().as_bytes()),
                    || Ok(())
                )
                .err(),
                Some(INVALID)
            );
            assert_eq!(verified(|| Err(INVALID), || panic!()).err(), Some(INVALID));
            let mut samples = [stable(), Err(INVALID)].into_iter();
            assert_eq!(
                verified(|| samples.next().unwrap(), || Ok(())).err(),
                Some(INVALID)
            );
        }
    }

    #[test]
    #[ignore = "synthetic terminal fixture for checks/pair-terminal.py"]
    fn interactive_fixture() {
        let hint = parse(&plan(false), code(7).as_bytes()).unwrap();
        let expected = match env::var("FIXTURE").unwrap().as_str() {
            "accept" => Ok(()),
            "small" => Err(SMALL),
            "blocked" | "interrupt" => Err(TTY),
            _ => panic!(),
        };
        assert_eq!(display(&hint), expected);
    }
}
