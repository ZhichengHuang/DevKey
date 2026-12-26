//! Offline, non-authorizing account onboarding for a verified site plan.
use super::{OsString, Result, verify_accounts};
use devkey_cloud::site_link::AccountSite;
use qrcodegen::{QrCode, QrCodeEcc};
use std::io::{self, Write};

#[path = "../../grant/src/terminal_qr.rs"]
mod terminal_qr;
const TTY: &str = "Use a private foreground terminal without redirection, SSH or Codex.";
const SMALL: &str = "Enlarge the terminal or use site-link without --qr.";

fn render(site: &AccountSite, (cols, rows): (usize, usize)) -> Result<String> {
    let code = QrCode::encode_text(&site.url(), QrCodeEcc::Medium).map_err(|_| SMALL)?;
    let width = code.size() as usize + 8;
    if cols <= width.max(60) {
        return Err(SMALL);
    }
    let origin = site.origin();
    if rows < width.div_ceil(2) + origin.len().div_ceil(cols - 1) + 4 {
        return Err(SMALL);
    }
    let mut screen = terminal_qr::cells(&code);
    screen.push_str("DevKey accounts / offline address only\r\n");
    for chunk in origin.as_bytes().chunks(cols - 1) {
        screen.push_str(std::str::from_utf8(chunk).map_err(|_| SMALL)?);
        screen.push_str("\r\n");
    }
    screen.push_str(&format!(
        "Compare site code  {}\r\nNo registration or approval. Enter to hide (60 s).",
        site.code()
    ));
    Ok(screen)
}

pub(super) fn show(args: &[OsString]) -> Result<()> {
    let (qr, plan) = match args {
        [flag, plan @ ..] if flag == "--qr" => (true, plan),
        _ => (false, args),
    };
    let target = verify_accounts(plan)?;
    let site =
        AccountSite::new(&target.host).ok_or("Expected a canonical public account hostname.")?;
    if qr {
        let screen = render(&site, terminal_qr::terminal()?)?;
        return terminal_qr::display(&screen, 60);
    }
    eprintln!(
        "Offline account address  {}\nCompare site code  {}\nNo online check, registration or approval.",
        site.origin(),
        site.code()
    );
    writeln!(io::stdout().lock(), "{}", site.url()).map_err(|_| "Could not display the site link.")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn account_qr_decodes_only_the_verified_address() {
        let long = format!(
            "{}.{}.{}.{}.org",
            "a".repeat(63),
            "b".repeat(63),
            "c".repeat(63),
            "d".repeat(57)
        );
        for host in ["accounts-test.example.org", &long] {
            let site = AccountSite::new(host).unwrap();
            let screen = render(&site, (120, 72)).unwrap();
            let (width, link) = terminal_qr::decode(&screen);
            assert_eq!(link, site.url());
            assert_eq!(AccountSite::parse(&link).unwrap(), site);
            assert!(screen.contains(&site.code()));
            assert!(render(&site, (width, 72)).is_err());
            assert!(render(&site, (120, screen.lines().count())).is_err());
            assert!(render(&site, (0, 0)).is_err());
        }
    }
}
