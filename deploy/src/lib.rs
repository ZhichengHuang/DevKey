//! Offline staging templates only. No credentials, cloud API, tunnels or DNS.
pub mod site;
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

/// Exact paths allowed by the standard account site firewall.
pub const ACCOUNT_ROUTES: &[&str] = &[
    "/v1/register",
    "/v1/session",
    "/v1/me",
    "/v1/sessions",
    "/v1/revoke-session",
    "/v1/logout-others",
    "/v1/logout",
    "/v1/logout-all",
];
const WORKER: &str = include_str!("../../cloud/wrangler.example.toml");
const ROUTE_MARKER: &str = "preview_urls = false\n";
const PREVIEW: &str = include_str!("../../docs/tunnel-preview.example.yml");
const SYSTEM: &str = include_str!("../../docs/tunnel-system.example.yml");

fn valid_zone(zone: &str) -> bool {
    zone.len() + "devkey-accounts.".len() <= 253
        && zone.contains('.')
        && zone
            .rsplit('.')
            .next()
            .is_some_and(|s| s.bytes().any(|b| b.is_ascii_alphabetic()))
        && zone.split('.').all(|s| {
            (1..=63).contains(&s.len())
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

/// The accounts archive uses the precompiled Worker and has no build hook.
pub fn packaged_worker_template() -> io::Result<String> {
    let build = "[build]\ncommand = \"worker-build --release\"\n";
    if [
        build,
        ROUTE_MARKER,
        "https://devkey.example.com",
        "REGISTRATION = \"closed\"",
        "workers_dev = false",
    ]
    .iter()
    .any(|s| WORKER.matches(s).count() != 1)
        || WORKER.contains("routes =")
    {
        return Err(io::Error::other("Unexpected account Worker template"));
    }
    Ok(WORKER.replace(build, ""))
}

fn worker(host: &str) -> io::Result<String> {
    Ok(packaged_worker_template()?
        .replace("devkey.example.com", host)
        .replace(
            ROUTE_MARKER,
            &format!("{ROUTE_MARKER}routes = [{{ pattern = \"{host}\", custom_domain = true }}]\n"),
        ))
}

fn block(host: &str, paths: &[&str]) -> String {
    let set = paths
        .iter()
        .map(|path| format!("\"{path}\""))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "(http.host eq \"{host}\" and\n (not ssl or http.request.method ne \"POST\" or\n  not (http.request.uri.path in {{{set}}}) or\n  http.request.uri.query ne \"\"))"
    )
}

fn write(path: &Path, text: &str) -> io::Result<()> {
    fs::File::create_new(path)?.write_all(text.as_bytes())
}

pub fn generate(zone: &str, dest: &Path) -> io::Result<()> {
    if !valid_zone(zone) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected an ASCII DNS name such as example.com without scheme, port or path",
        ));
    }
    let suffix = zone.to_ascii_lowercase();
    let accounts = format!("devkey-accounts.{suffix}");
    let preview = format!("devkey-mac.{suffix}");
    let system = format!("devkey-system.{suffix}");
    let config = worker(&accounts)?;
    let rules = format!(
        "Cloudflare WAF · 三条独立的 Block 自定义规则草案。只为已启用的主机单独配置，并在测试区域验证。\n\nMac 预览桥\n\n{}\n\n可选系统桥，仅用于完成签名、公证安装及本机验收的隔离测试机\n\n{}\n\n账号服务\n\n{}\n\n每个主机应另设限流和警报，关闭缓存、重定向、交互挑战与敏感日志。路径限制不能替代手机签名、账号验证和授权检查。\n",
        block(&preview, &["/devkey/v2"]),
        block(&system, &["/devkey/v2"]),
        block(&accounts, ACCOUNT_ROUTES)
    );
    fs::create_dir(dest)?;
    fs::create_dir(dest.join("accounts"))?;
    write(&dest.join("accounts/wrangler.site.toml"), &config)?;
    write(
        &dest.join("tunnel.example.yml"),
        &PREVIEW.replace("preview.example.com", &preview),
    )?;
    write(
        &dest.join("tunnel-system.example.yml"),
        &SYSTEM.replace("system.example.com", &system),
    )?;
    write(&dest.join("edge-rules.txt"), &rules)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::BTreeSet,
        os::unix::fs::DirBuilderExt,
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
    };

    pub(crate) struct Tmp(pub(crate) PathBuf);

    impl Tmp {
        pub(crate) fn new() -> Self {
            // Parallel tests on macOS can observe the same wall-clock tick.
            // Only claim a directory we actually created, even after PID reuse.
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let pid = std::process::id();
            for _ in 0..128 {
                let n = NEXT.fetch_add(1, Ordering::Relaxed);
                let dir = std::env::temp_dir().join(format!("devkey-site-{pid}-{n}"));
                match fs::DirBuilder::new().mode(0o700).create(&dir) {
                    Ok(()) => return Self(dir),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("could not create test directory: {e}"),
                }
            }
            panic!("exhausted test directory attempts")
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn parallel_site_fixtures_are_independent() {
        let roots = (0..16)
            .map(|_| std::thread::spawn(Tmp::new))
            .collect::<Vec<_>>()
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect::<Vec<_>>();
        let unique = roots.iter().map(|dir| &dir.0).collect::<BTreeSet<_>>();
        assert_eq!(unique.len(), roots.len());
        assert!(unique.iter().all(|dir| dir.is_dir()));
    }

    #[test]
    fn requires_dns_labels_and_leaves_room_for_each_host() {
        for value in [
            "",
            "com",
            "127.0.0.1",
            "example.com.",
            "a..b",
            "a.-com",
            "a-.com",
            "*.example.org",
            "a.com:80",
            "x.y/a",
            "https://a.b",
            "a.b\n",
            "a.b\"",
            "a.b#",
            "a.b@c.d",
            "a.网站",
        ] {
            assert!(!valid_zone(value), "{value}");
        }
        assert!(!valid_zone(&format!("{}.com", "x".repeat(64))));
        let zone = vec!["a".repeat(63); 3].join(".");
        assert!(valid_zone(&format!("{zone}.{}", "a".repeat(45))));
        assert!(!valid_zone(&format!("{zone}.{}", "a".repeat(46))));
    }
    #[test]
    fn account_rules_match_worker_and_package_guide() {
        let paths = |text: &'static str| {
            text.split(['"', '`'])
                .filter(|s| s.starts_with("/v1/"))
                .collect::<BTreeSet<_>>()
        };
        let expected: BTreeSet<_> = ACCOUNT_ROUTES.iter().copied().collect();
        assert_eq!(ACCOUNT_ROUTES.len(), expected.len());
        // The dispatcher prefix is never an ingress path. Only an explicit
        // opt-in operator configuration may add either group of exact URLs.
        let mut dispatch = paths(include_str!("../../cloud/src/api.rs"));
        assert!(dispatch.remove("/v1/grants/"));
        assert!(dispatch.remove("/v1/streams/"));
        assert_eq!(dispatch, expected);
        let guide = include_str!("../../cloud/PACKAGE.md");
        assert_eq!(paths(guide), expected);
        let optional = BTreeSet::from([
            "/v1/grants/request",
            "/v1/grants/enroll",
            "/v1/grants/invite",
            "/v1/grants/clients",
            "/v1/grants/window-request",
            "/v1/grants/window-status",
            "/v1/grants/next",
            "/v1/grants/decide",
            "/v1/grants/collect",
            "/v1/grants/status",
            "/v1/grants/watch",
        ]);
        assert!(expected.is_disjoint(&optional));
        assert_eq!(
            paths(include_str!("../../cloud/src/api/catalog.rs")),
            optional
        );
        let documented: BTreeSet<_> = guide
            .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '/' | '-')))
            .filter(|s| s.starts_with("/v1/grants/"))
            .collect();
        assert_eq!(documented, optional);
        assert!(!block("accounts.example.org", ACCOUNT_ROUTES).contains("/v1/grants/"));
        assert!(
            !worker("accounts.example.org")
                .unwrap()
                .contains("GRANT_WATCH")
        );

        assert!(
            !worker("accounts.example.org")
                .unwrap()
                .contains("GRANT_WINDOW_STATUS")
        );
        let reviewed = BTreeSet::from([
            "/v1/streams/request",
            "/v1/streams/next",
            "/v1/streams/decide",
            "/v1/streams/collect",
            "/v1/streams/status",
        ]);
        assert!(expected.is_disjoint(&reviewed) && optional.is_disjoint(&reviewed));
        assert_eq!(
            paths(include_str!("../../cloud/src/api/reviewed.rs")),
            reviewed
        );
        assert!(guide.contains("source/deploy/grant/REVIEWED.md"));
        assert_eq!(paths(include_str!("../grant/REVIEWED.md")), reviewed);
    }
    #[test]
    fn staging_preserves_closed_worker_and_separates_ingress_without_overwrite() {
        let root = Tmp::new();
        let dir = root.0.join("staging");
        assert!(generate("invalid", &dir).is_err());
        assert!(!dir.exists());
        generate("Example.Org", &dir).unwrap();
        assert_eq!(
            generate("another.example", &dir).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap();
        let worker = read("accounts/wrangler.site.toml");
        for text in [
            "REGISTRATION = \"closed\"",
            "workers_dev = false",
            "preview_urls = false",
            "REPLACE_WITH_YOUR_D1_ID",
            "AUTH_LIMIT",
            "https://devkey-accounts.example.org",
            "pattern = \"devkey-accounts.example.org\", custom_domain = true",
        ] {
            assert!(worker.contains(text));
        }
        assert!(!worker.contains("[build]") && !worker.contains("example.com"));
        let rules = read("edge-rules.txt");
        assert_eq!(rules.matches("http.host eq").count(), 3);
        assert!(!rules.contains("/v1/grants"));
        assert!(!rules.contains("/v1/streams"));
        assert!(!worker.contains("REVIEW_") && !worker.contains("GRANT_"));
        for path in ACCOUNT_ROUTES {
            assert_eq!(rules.matches(&format!("\"{path}\"")).count(), 1);
        }
        for (name, mode, port) in [
            ("tunnel.example.yml", "mac", 8791),
            ("tunnel-system.example.yml", "system", 8792),
        ] {
            let yml = read(name);
            assert!(yml.contains(&format!("hostname: devkey-{mode}.example.org\n    path: ^/devkey/v2$\n    service: http://127.0.0.1:{port}\n  - service: http_status:404")));
            assert_eq!(yml.matches("service:").count(), 2);
            assert!(rules.contains(&format!("http.host eq \"devkey-{mode}.example.org\"")));
        }
    }
}
