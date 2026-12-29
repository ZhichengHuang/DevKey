//! Optional local lookup hints for a single paid submission. The prompt is
//! still read from stdin, and the answer is the only data sent to stdout.
use super::*;
use grants::link::GenerationLink;
use std::io::IsTerminal;

pub(super) struct Notice {
    link: GenerationLink,
    output: String,
    minimum: (usize, usize),
}

fn screen() -> Result<(usize, usize)> {
    if !io::stderr().is_terminal() {
        return Err(TTY);
    }
    terminal_qr::foreground(libc::STDERR_FILENO)
}

pub(super) fn prepare(display: Option<&str>, site: &str, c: &Claim) -> Result<Option<Notice>> {
    let Some(flag) = display else { return Ok(None) };
    let size = screen().map_err(|_|"Keep stdout and stderr on the same private foreground terminal outside SSH, Codex and CI. Nothing submitted.")?;
    Notice::render(flag, site, c, now()?, size).map(Some)
}

impl Notice {
    fn render(flag: &str, site: &str, c: &Claim, at: u64, size: (usize, usize)) -> Result<Self> {
        use qrcodegen::{QrCode, QrCodeEcc};
        let link = GenerationLink::new(site, c, at).ok_or(INVALID)?;
        let url = link.url();
        let (output, minimum) = match flag {
            "--review-link" => (url, (0, 0)),
            "--review-qr" => {
                let qr = QrCode::encode_text(&url, QrCodeEcc::Medium).map_err(|_| INVALID)?;
                let width = qr.size() as usize + 8;
                (terminal_qr::cells(&qr), (width + 1, width.div_ceil(2) + 3))
            }
            _ => return Err(USAGE),
        };
        if size.0 < minimum.0 || size.1 < minimum.1 {
            return Err("Enlarge the terminal for the paid request QR. Nothing submitted.");
        }
        Ok(Self {
            link,
            output,
            minimum,
        })
    }

    // Render in advance but publish only after checking the pending receipt.
    // Never hold up collection waiting for the user to close a QR screen.
    pub(super) fn show(self, site: &str, c: &Claim) {
        if screen().is_ok_and(|(cols, rows)| cols >= self.minimum.0 && rows >= self.minimum.1)
            && now().is_ok_and(|at| self.link.matches(site, c, at))
        {
            let _ = writeln!(
                io::stderr().lock(),
                "计费申请查找 · 请在手机核对原文与费用，勿转发\n{}",
                self.output
            );
        }
    }
}

// The disposable Worker harness also constructs the link independently.
#[cfg(test)]
pub(super) fn fixture(site: &str, c: &Claim) {
    let notice = Notice::render("--review-qr", site, c, now().unwrap(), (120, 80)).unwrap();
    let (_, url) = terminal_qr::decode(&notice.output);
    println!("TEST_PAID_LOCATOR={url}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use grants::link::CatalogLink;

    #[test]
    fn paid_qr_and_link_match_one_claim_without_prompt_or_pickup() {
        let site = "https://accounts.example.org";
        let secret = B64.encode([7; 32]);
        let c = Claim {
            issued: 200,
            owner: B64.encode([3; 32]),
            device: B64.encode([2; 32]),
            ticket: grants::stream_ticket(site, &secret).unwrap(),
            target: Target {
                gateway: "review.example.org".into(),
                environment: "demo".into(),
                provider: "openai".into(),
                issuer: B64.encode(
                    grants::key(&B64.encode([8; 32]))
                        .unwrap()
                        .verifying_key()
                        .as_bytes(),
                ),
            },
            generation: Some(grants::Generation {
                details: None,
                model: "example-text".into(),
                text: "只回复 OK".into(),
                max_tokens: 32,
            }),
        };
        let render = |flag, claim: &Claim, at, size| Notice::render(flag, site, claim, at, size);
        assert!(prepare(None, site, &c).unwrap().is_none());
        let size = (120, 80);
        let url = render("--review-link", &c, 201, size).unwrap().output;
        let qr = render("--review-qr", &c, 201, size).unwrap();
        let (width, raw) = terminal_qr::decode(&qr.output);
        assert_eq!(url, raw);
        assert!(GenerationLink::parse(&raw).unwrap().matches(site, &c, 201));
        assert!(CatalogLink::parse(&url).is_none());
        for hidden in [
            site,
            &secret,
            &c.owner,
            &c.device,
            &c.target.issuer,
            &c.target.gateway,
            "example-text",
            "只回复 OK",
        ] {
            assert!(!url.contains(hidden));
        }
        assert!(render("--review-qr", &c, 201, (width, 80)).is_err());
        assert!(render("--review-qr", &c, 201, (120, 2)).is_err());
        assert!(render("--qr", &c, 201, size).is_err());
        assert!(render("--review-link", &c, 200 + REVIEW, size).is_err());
        let catalog = Claim {
            generation: None,
            ..c
        };
        assert!(render("--review-qr", &catalog, 201, size).is_err());
    }
}
