//! Operator-only public connection hint for the selected, running bridge.
//! The terminal is a presentation surface, never a source of authorization.
use super::*;
use devkey_protocol::pairing::Pairing;
use qrcodegen::{QrCode, QrCodeEcc};
use std::io::{self, IsTerminal};

const TTY: &str = "Use a private interactive Mac terminal, without redirection, SSH or Codex.";
const INVALID: &str =
    "Cannot confirm the Mac pairing identity. Recheck the service and phone registration.";
const SMALL: &str = "Enlarge the terminal or use the Mac app to show the pairing QR.";
const INK: &str = "\x1b[0;38;2;0;0;0;48;2;255;255;255m";
const RESET: &str = "\x1b[0m";

pub(super) fn terminal() -> Result<(usize, usize)> {
    if !io::stdin().is_terminal()
        || !io::stdout().is_terminal()
        || [
            "SSH_CONNECTION",
            "SSH_TTY",
            "SSH_CLIENT",
            "CODEX_THREAD_ID",
            "CODEX_CI",
            "CI",
        ]
        .iter()
        .any(|k| env::var_os(k).is_some())
        || !env::var("TERM").is_ok_and(|v| !v.is_empty() && v != "dumb")
    {
        return Err(TTY);
    }
    // SAFETY: both descriptors are borrowed standard streams. The ioctl
    // fills one writable winsize. fstat fills each stat before it is read.
    unsafe {
        let mut input: libc::stat = std::mem::zeroed();
        let mut output: libc::stat = std::mem::zeroed();
        let mut size: libc::winsize = std::mem::zeroed();
        if libc::tcgetpgrp(0) != libc::getpgrp()
            || libc::fstat(0, &mut input) != 0
            || libc::fstat(1, &mut output) != 0
            || input.st_rdev != output.st_rdev
            || libc::ioctl(1, libc::TIOCGWINSZ, &mut size) != 0
        {
            return Err(TTY);
        }
        Ok((size.ws_col.into(), size.ws_row.into()))
    }
}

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

// Two square modules per cell, black foreground on white, including the
// quiet zone. The last row gets an extra white half-cell for odd QR sizes.
pub(super) fn cells(qr: &QrCode) -> String {
    let height = (qr.size() as usize + 8).div_ceil(2);
    let mut screen = String::new();
    for row in 0..height {
        screen.push_str(INK);
        let y = row as i32 * 2 - 4;
        for x in -4..qr.size() + 4 {
            screen.push(match (qr.get_module(x, y), qr.get_module(x, y + 1)) {
                (false, false) => ' ',
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
            });
        }
        screen.push_str(RESET);
        screen.push_str("\r\n");
    }
    screen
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
    let mut out = io::stdout().lock();
    // Make Ctrl-C interrupt poll and let the normal exit path restore the
    // screen. The single-purpose CLI exits immediately after display.
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    static STOP: AtomicBool = AtomicBool::new(false);
    extern "C" fn interrupt(_: libc::c_int) {
        STOP.store(true, Ordering::Relaxed);
    }
    // SAFETY: initialized sigaction with an empty mask and a signal-safe
    // C handler. Install it only after all helper processes have exited.
    let previous = unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = interrupt as *const () as libc::sighandler_t;
        libc::sigemptyset(&mut action.sa_mask);
        if libc::sigaction(libc::SIGINT, &action, &mut old) != 0 {
            return Err(TTY);
        }
        old
    };
    let shown = (|| -> io::Result<()> {
        write!(out, "\x1b[?1049h\x1b[2J\x1b[H{screen}")?;
        out.flush()?;
        let mut fd = libc::pollfd {
            fd: 0,
            events: libc::POLLIN,
            revents: 0,
        };
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(60) {
            if STOP.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            // SAFETY: one initialized pollfd for the terminal checked above.
            match unsafe { libc::poll(&mut fd, 1, 200) } {
                0 => continue,
                1 if fd.revents == libc::POLLIN => {
                    return io::stdin().read(&mut [0; 4096]).map(|_| ());
                }
                _ => return Err(io::Error::last_os_error()),
            }
        }
        Ok(())
    })();
    let restored = write!(out, "{RESET}\x1b[2J\x1b[H\x1b[?1049l")
        .and_then(|_| out.flush())
        .map_err(|_| TTY);
    // SAFETY: restore the disposition returned above.
    unsafe {
        libc::sigaction(libc::SIGINT, &previous, std::ptr::null_mut());
    }
    restored?;
    shown.map_err(|_| TTY)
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

    fn decode(screen: &str) -> (usize, String) {
        let mut pixels = Vec::new();
        for line in screen.lines().take_while(|s| s.starts_with(INK)) {
            let cells = line.strip_prefix(INK).unwrap().strip_suffix(RESET).unwrap();
            for top in [true, false] {
                pixels.push(
                    cells
                        .chars()
                        .map(|c| match c {
                            ' ' => false,
                            '█' => true,
                            '▀' => top,
                            '▄' => !top,
                            _ => panic!(),
                        })
                        .collect::<Vec<_>>(),
                );
            }
        }
        let n = pixels[0].len();
        assert_eq!(pixels.len(), n + 1);
        assert!(pixels.iter().all(|row| row.len() == n));
        let mut img = rqrr::PreparedImage::prepare_from_bitmap(n * 4, (n + 1) * 4, |x, y| {
            pixels[y / 4][x / 4]
        });
        let grids = img.detect_grids();
        assert_eq!(grids.len(), 1);
        let (_, url) = grids[0].decode().unwrap();
        (n, url)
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
