//! Construct only operator-selected targets from local, read-only observations.
use super::{invoke, parse_state, read_setting, validate_targets};
use anyhow::{Result, anyhow, bail, ensure};
use devkey_protocol::Network;

/// Accept explicit kind/name pairs. No discovery, setters or service socket.
pub fn draft_macos(args: &[String]) -> Result<Vec<Network>> {
    ensure!(
        cfg!(target_os = "macos") && unsafe { libc::geteuid() } != 0,
        "draft-network requires a macOS login user"
    );
    collect(args, invoke)
}

fn collect(
    args: &[String],
    mut read: impl FnMut(&str, &[&str]) -> Result<String>,
) -> Result<Vec<Network>> {
    let (pairs, extra) = args.as_chunks::<2>();
    ensure!(
        (1..=5).contains(&pairs.len()) && extra.is_empty(),
        "select one to five pairs: dns|http|https|socks SERVICE or vpn UUID"
    );
    // Validate the entire selection before any read. The proxy getter takes
    // only the service name. Its port slot must be replaced from the response
    // before validation and can never be used as a fallback.
    let mut targets = Vec::new();
    for [kind, name] in pairs {
        let service = name.clone();
        targets.push(match kind.as_str() {
            "dns" => Network::Dns { service },
            "http" => Network::Http {
                service,
                port: 1024,
            },
            "https" => Network::Https {
                service,
                port: 1024,
            },
            "socks" => Network::Socks {
                service,
                port: 1024,
            },
            "vpn" => {
                ensure!(
                    service != "00000000-0000-4000-8000-000000000001",
                    "use a real test VPN UUID"
                );
                Network::Vpn { uuid: service }
            }
            _ => bail!("select dns, http, https, socks or vpn"),
        });
    }
    validate_targets(&targets)?;
    for target in &mut targets {
        let op = target.operation();
        let body = read_setting(target, &mut read)
            .map_err(|_| anyhow!("{op}: cannot read the selected macOS setting"))?;
        if let Network::Http { port, .. }
        | Network::Https { port, .. }
        | Network::Socks { port, .. } = target
        {
            *port = body
                .lines()
                .nth(2)
                .and_then(|line| line.strip_prefix("Port: "))
                .and_then(|number| number.parse().ok())
                .ok_or_else(|| anyhow!("{op}: expected a preconfigured proxy port"))?;
        }
        // Exact comparison checks the entire proxy response including the
        // canonical decimal port, loopback address and authentication flag.
        ensure!(
            target.valid() && matches!(parse_state(target, &body), Ok(false)),
            "{op}: expected automatic DNS, a disabled unauthenticated 127.0.0.1 proxy on port 1024..65535, or a disconnected test VPN"
        );
    }
    Ok(targets)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::{SCUTIL, SETUP};

    fn args(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    fn proxy(port: &str) -> String {
        format!("Enabled: No\nServer: 127.0.0.1\nPort: {port}\nAuthenticated Proxy Enabled: 0")
    }

    #[test]
    fn only_selected_getters_supply_the_exact_five_baselines() {
        let uuid = crate::random();
        let names = args(&[
            "https", "USB LAN", "dns", "Wi-Fi", "http", "LAN", "vpn", &uuid, "socks", "LAN",
        ]);
        let mut calls = [
            (SETUP, vec!["-getsecurewebproxy", "USB LAN"], proxy("65535")),
            (
                SETUP,
                vec!["-getdnsservers", "Wi-Fi"],
                "There aren't any DNS Servers set on Wi-Fi.".into(),
            ),
            (SETUP, vec!["-getwebproxy", "LAN"], proxy("1024")),
            (
                SCUTIL,
                vec!["--nc", "status", &uuid],
                "Disconnected\nPrivate CANARY".into(),
            ),
            (SETUP, vec!["-getsocksfirewallproxy", "LAN"], proxy("1080")),
        ]
        .into_iter();
        let targets = collect(&names, |tool, argv| {
            let (expected, values, body) = calls.next().unwrap();
            assert_eq!(tool, expected);
            assert_eq!(argv, values);
            Ok(body)
        })
        .unwrap();
        assert!(calls.next().is_none());
        assert_eq!(
            serde_json::to_value(targets).unwrap(),
            serde_json::json!([
                {"kind":"https","service":"USB LAN","port":65535},
                {"kind":"dns","service":"Wi-Fi"},
                {"kind":"http","service":"LAN","port":1024},
                {"kind":"vpn","uuid":uuid},
                {"kind":"socks","service":"LAN","port":1080}
            ])
        );
    }

    #[test]
    fn invalid_selections_never_start_a_read() {
        for selection in [
            vec![],
            vec!["http"],
            vec!["HTTP", "LAN"],
            vec!["dns", "LAN", "dns", "Wi-Fi"],
            vec!["socks", "LAN", "vpn", "CANARY"],
            vec!["https", "-setwebproxy"],
            vec!["dns", "USB LAN "],
            vec!["http", "A\nB"],
            vec!["http", "LAN", "8080"],
            vec!["vpn", "00000000-0000-4000-8000-000000000001"],
            vec![
                "dns", "LAN", "https", "LAN", "http", "LAN", "socks", "LAN", "dns", "LAN", "dns",
                "LAN",
            ],
        ] {
            assert!(collect(&args(&selection), |_, _| panic!()).is_err());
        }
    }

    #[test]
    fn active_unknown_or_malformed_baselines_never_produce_partial_targets() {
        let uuid = crate::random();
        for (kind, name, body) in [
            ("vpn", uuid.as_str(), "Connecting".into()),
            ("vpn", &uuid, "Connected".into()),
            ("dns", "LAN", "127.0.0.1".into()),
            (
                "dns",
                "LAN",
                "There aren't any DNS Servers set on WLAN.".into(),
            ),
            ("dns", "LAN", "8.8.8.8".into()),
            ("https", "LAN", proxy("1023")),
            ("https", "LAN", proxy("65536")),
            ("http", "LAN", proxy("01080")),
            ("http", "LAN", proxy("+1080")),
            ("socks", "LAN", proxy("CANARY")),
            ("socks", "LAN", proxy("1024").replace("127.0.0.1", "CANARY")),
            ("http", "LAN", proxy("1024").replace("No", "Yes")),
            (
                "http",
                "LAN",
                proxy("1024").replace("Enabled: 0", "Enabled: 1"),
            ),
            ("https", "LAN", proxy("1024") + "\nCANARY"),
            ("http", "LAN", String::new()),
        ] {
            let first = if kind == "socks" { "http" } else { "socks" };
            let err = collect(&args(&[first, "Wi-Fi", kind, name]), |_, argv| {
                if argv[1] == "Wi-Fi" {
                    Ok(proxy("1080"))
                } else {
                    Ok(body.clone())
                }
            })
            .unwrap_err();
            assert!(!format!("{err:?}").contains("CANARY"));
        }
        let err = collect(&args(&["http", "LAN"]), |_, _| bail!("CANARY")).unwrap_err();
        assert!(!format!("{err:?}").contains("CANARY"));
    }
}
