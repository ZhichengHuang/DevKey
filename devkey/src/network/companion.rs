//! Independent, ordinary-user observations for installed Mac acceptance.
//! Other proxies and exceptions can contain private hosts. Never return
//! raw settings, put them in a recovery record or try to restore them.
use super::{Network, Result, SETUP, ensure, invoke, proxy_args};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const PROXIES: [&str; 3] = [
    "-getwebproxy",
    "-getsecurewebproxy",
    "-getsocksfirewallproxy",
];
const BYPASS: &str = "-getproxybypassdomains";
const PAC: &str = "-getautoproxyurl";
const DISCOVERY: &str = "-getproxyautodiscovery";

/// An opaque per-run snapshot of settings outside the selected switch.
/// The target itself is checked via observe_macos and its exact parser.
pub struct ProxyBaseline {
    target: Network,
    other: Option<[u8; 32]>,
}

fn readable(flag: &str, text: &str) -> bool {
    if text.is_empty() || text.chars().any(|c| c.is_control() && c != '\n') {
        return false;
    }
    match flag {
        BYPASS => text.lines().all(|line| !line.trim().is_empty()),
        PAC => {
            let mut lines = text.lines();
            matches!(lines.next(), Some(url) if url.starts_with("URL:"))
                && matches!(lines.next(), Some("Enabled: Yes" | "Enabled: No"))
                && lines.next().is_none()
        }
        DISCOVERY => matches!(
            text,
            "Auto Proxy Discovery: On" | "Auto Proxy Discovery: Off"
        ),
        _ if PROXIES.contains(&flag) => {
            let mut lines = text.lines();
            matches!(lines.next(), Some("Enabled: No" | "Enabled: Yes"))
                && matches!(lines.next(), Some(s) if s.starts_with("Server:"))
                && lines
                    .next()
                    .and_then(|s| s.strip_prefix("Port: "))
                    .is_some_and(|s| s.parse::<u16>().is_ok())
                && matches!(
                    lines.next(),
                    Some("Authenticated Proxy Enabled: 0" | "Authenticated Proxy Enabled: 1")
                )
                && lines.next().is_none()
        }
        _ => false,
    }
}

fn snapshot(
    target: &Network,
    mut get: impl FnMut(&str, &str) -> Result<String>,
) -> Result<Option<[u8; 32]>> {
    ensure!(target.valid(), "invalid system target");
    if matches!(target, Network::Dns { .. } | Network::Vpn { .. }) {
        return Ok(None);
    }
    let args = proxy_args(target, None)?;
    let (selected, service) = (args[0], args[1]);
    ensure!(PROXIES.contains(&selected), "unknown proxy switch");
    let mut digest = Sha256::new();
    for flag in PROXIES
        .into_iter()
        .filter(|f| *f != selected)
        .chain([BYPASS, PAC, DISCOVERY])
    {
        let body = Zeroizing::new(
            get(flag, service)
                .map_err(|_| anyhow::anyhow!("cannot inspect companion proxy setting {flag}"))?,
        );
        ensure!(
            readable(flag, &body),
            "unrecognized companion proxy setting {flag}"
        );
        digest.update(flag);
        digest.update((body.len() as u64).to_be_bytes());
        digest.update(body.as_bytes());
    }
    Ok(Some(digest.finalize().into()))
}

fn read(flag: &str, service: &str) -> Result<String> {
    invoke(SETUP, &[flag, service])
}

impl ProxyBaseline {
    /// Read only the other two switches, bypass list, PAC and discovery
    /// on the same service. DNS and VPN tests make no additional queries.
    pub fn capture(target: &Network) -> Result<Self> {
        ensure!(
            cfg!(target_os = "macos") && unsafe { libc::geteuid() } != 0,
            "ordinary macOS user required"
        );
        Ok(Self {
            target: target.clone(),
            other: snapshot(target, read)?,
        })
    }

    pub fn applies(&self) -> bool {
        self.other.is_some()
    }

    pub fn verify(&self, target: &Network) -> Result<()> {
        self.compare(target, read)
    }

    fn compare(
        &self,
        target: &Network,
        get: impl FnMut(&str, &str) -> Result<String>,
    ) -> Result<()> {
        ensure!(target == &self.target, "network target changed");
        ensure!(
            snapshot(target, get)? == self.other,
            "other proxy settings changed; inspect this service on the Mac"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(flag: &str) -> String {
        match flag {
            BYPASS => "secret.example\n*.example.org",
            PAC => "URL: https://secret.example/proxy.pac\nEnabled: No",
            DISCOVERY => "Auto Proxy Discovery: Off",
            _ => "Enabled: No\nServer: secret.example\nPort: 8080\nAuthenticated Proxy Enabled: 0",
        }
        .to_string()
    }

    fn proxies() -> [Network; 3] {
        let service = || "USB LAN".to_owned();
        [
            Network::Http {
                service: service(),
                port: 8080,
            },
            Network::Https {
                service: service(),
                port: 8080,
            },
            Network::Socks {
                service: service(),
                port: 1080,
            },
        ]
    }

    #[test]
    fn every_proxy_checks_only_its_five_companions_and_rejects_drift() {
        for (target, selected) in proxies().into_iter().zip(PROXIES) {
            let mut flags = Vec::new();
            let other = snapshot(&target, |flag, service| {
                assert_eq!(service, "USB LAN");
                flags.push(flag.to_owned());
                Ok(sample(flag))
            })
            .unwrap();
            let guard = ProxyBaseline {
                target: target.clone(),
                other,
            };
            assert!(guard.applies());
            assert_eq!(
                flags,
                PROXIES
                    .into_iter()
                    .filter(|p| *p != selected)
                    .chain([BYPASS, PAC, DISCOVERY])
                    .collect::<Vec<_>>()
            );
            guard.compare(&target, |flag, _| Ok(sample(flag))).unwrap();
            for changed in flags {
                let variants = match changed.as_str() {
                    PAC => vec![
                        sample(PAC).replace("secret", "alt"),
                        sample(PAC).replace("No", "Yes"),
                    ],
                    BYPASS => vec!["secret.example".into()],
                    DISCOVERY => vec!["Auto Proxy Discovery: On".into()],
                    flag => vec![
                        sample(flag).replace("No", "Yes"),
                        sample(flag).replace("secret", "alt"),
                        sample(flag).replace("8080", "1080"),
                        sample(flag).replace(": 0", ": 1"),
                    ],
                };
                for body in variants {
                    assert!(readable(&changed, &body));
                    let failure = guard
                        .compare(&target, |f, _| {
                            Ok(if f == changed {
                                body.clone()
                            } else {
                                sample(f)
                            })
                        })
                        .unwrap_err();
                    assert!(!format!("{failure:#}").contains("secret"));
                }
            }
        }
    }

    #[test]
    fn missing_private_or_malformed_settings_never_pass_or_leak() {
        let target = &proxies()[0];
        for bad in [
            "",
            "secret.example\r",
            "Enabled: No",
            "Enabled: No\nServer: secret.example\nPort: -1\nAuthenticated Proxy Enabled: 0",
        ] {
            let e = snapshot(target, |_, _| Ok(bad.to_owned())).unwrap_err();
            assert!(!format!("{e:#}").contains("secret"));
        }
        assert!(readable(
            PROXIES[1],
            "Enabled: No\nServer: \nPort: 0\nAuthenticated Proxy Enabled: 0"
        ));
        assert!(readable(PAC, "URL: (null)\nEnabled: No"));
        assert!(!readable(PAC, "URL: secret.example"));
        assert!(!readable(DISCOVERY, "Unknown"));
        for bad in [PROXIES[1], PROXIES[2], BYPASS, PAC, DISCOVERY] {
            let e = snapshot(target, |f, _| {
                if f == bad {
                    anyhow::bail!("secret.example")
                }
                Ok(sample(f))
            })
            .unwrap_err();
            assert!(!format!("{e:#}").contains("secret"));
        }
    }

    #[test]
    fn unrelated_or_changed_targets_do_not_read_proxy_settings() {
        let deny = |_: &str, _: &str| -> Result<String> { panic!("unexpected networksetup") };
        let dns = Network::Dns {
            service: "Wi-Fi".into(),
        };
        let vpn = Network::Vpn {
            uuid: "00000000-0000-4000-8000-000000000001".into(),
        };
        for t in [dns, vpn] {
            assert!(snapshot(&t, deny).unwrap().is_none());
        }
        let bad = Network::Http {
            service: "-help".into(),
            port: 1080,
        };
        assert!(snapshot(&bad, deny).is_err());
        let guard = ProxyBaseline {
            target: proxies()[0].clone(),
            other: Some([0; 32]),
        };
        assert!(guard.compare(&proxies()[1], deny).is_err());
    }
}

// Use a disposable GitHub-hosted build machine, never an operator's Mac.
// No setting values, service names or digests enter the test log.
#[cfg(all(test, target_os = "macos", target_arch = "aarch64"))]
#[test]
fn hosted_runner_reads_companion_settings_without_writes() -> Result<()> {
    if std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true")
        || std::env::var("RUNNER_ENVIRONMENT").as_deref() != Ok("github-hosted")
    {
        return Ok(());
    }
    let services = invoke(SETUP, &["-listallnetworkservices"])?;
    let service = services
        .lines()
        .skip(1)
        .find(|name| {
            Network::Http {
                service: name.to_string(),
                port: 8080,
            }
            .valid()
        })
        .ok_or_else(|| anyhow::anyhow!("missing test network service"))?
        .to_owned();
    for target in [
        Network::Http {
            service: service.clone(),
            port: 8080,
        },
        Network::Https {
            service: service.clone(),
            port: 8080,
        },
        Network::Socks {
            service,
            port: 1080,
        },
    ] {
        let baseline = ProxyBaseline::capture(&target)?;
        ensure!(baseline.applies(), "proxy checks missing");
        baseline.verify(&target)?;
    }
    Ok(())
}
