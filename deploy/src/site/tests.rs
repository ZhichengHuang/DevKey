use super::*;
use std::{
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
};

const ZONE: &str = "Example.Org";
const A: &str = "a1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2";
const B: &str = "b1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2";
const C: &str = "c1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2";
const ROOT: &str = "/Users/Example User/.cloudflared";
const PREVIEW: &[&str] = &["--preview", "studio", A, ROOT];
const SYSTEM: &[&str] = &["--system", "studio", B, ROOT];
const DB: &[&str] = &[
    "--accounts",
    "staging-worker",
    "staging-database",
    C,
    "28170",
];

struct Tmp(PathBuf);
impl Tmp {
    fn new() -> Self {
        let path = env!("CARGO_PKG_NAME");
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("{path}-{}-{unique}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn independent_sites_select_only_requested_services() {
    let plan = Plan::build(ZONE, PREVIEW).unwrap();
    assert_eq!(plan.files.len(), 4);
    assert_eq!(plan.hosts.len(), 1);
    let yml = &plan.files["preview-studio/tunnel.yml"];
    assert!(yml.contains(&format!("credentials-file: '{ROOT}/{A}.json'")));
    assert!(yml.contains("hostname: devkey-mac-studio.example.org\n    path: ^/devkey/v2$\n    service: http://127.0.0.1:8791\n  - service: http_status:404\n"));
    for value in plan.files.values() {
        assert!(
            !value.contains("system") && !value.contains("accounts") && !value.contains("8792")
        );
    }
    let plan = Plan::build(ZONE, DB).unwrap();
    assert_eq!(plan.hosts.len(), 1);
    let config = &plan.files["accounts/wrangler.toml"];
    for needle in [
        "name = \"staging-worker\"",
        "database_name = \"staging-database\"",
        C,
        "namespace_id = \"28170\"",
        "REGISTRATION = \"closed\"",
        "workers_dev = false",
        "preview_urls = false",
        "AUDIENCE = \"https://devkey-accounts.example.org\"",
        "custom_domain = true",
        "AUTH_LIMIT",
    ] {
        assert!(config.contains(needle), "{needle}");
    }
    assert!(!config.contains("REPLACE") && !config.contains("[build]"));
    assert!(!plan.files["edge-rules.txt"].contains("/devkey/v2"));
}

#[test]
fn tunnel_routes_separate_macs_modes_and_accounts() {
    let air: &[&str] = &[
        "--preview",
        "air",
        "d1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2",
        "/Users/演示/.cloudflared",
    ];
    let p = Plan::build(ZONE, &[DB, PREVIEW, air, SYSTEM].concat()).unwrap();
    let other = Plan::build("example.org", &[air, SYSTEM, PREVIEW, DB].concat()).unwrap();
    assert_eq!(p.files, other.files);
    assert_eq!(p.hosts.len(), 4);
    let rules = &p.files["edge-rules.txt"];
    assert_eq!(rules.matches("http.host eq").count(), 4);
    assert_eq!(rules.matches("http.request.method ne \"POST\"").count(), 4);
    assert_eq!(rules.matches("http.request.uri.query ne \"\"").count(), 4);
    assert_eq!(rules.matches("/devkey/v2").count(), 3);
    for path in ACCOUNT_ROUTES {
        assert_eq!(rules.matches(&format!("\"{path}\"")).count(), 1);
    }
    let system = &p.files["system-studio/tunnel.yml"];
    assert!(system.contains("devkey-system-studio.example.org"));
    assert!(system.contains("127.0.0.1:8792") && !system.contains("8791"));
    assert!(!system.contains(A));
    assert!(p.files["preview-air/tunnel.yml"].contains("devkey-mac-air.example.org"));
    for data in [rules, &p.files["hosts.tsv"]] {
        for private in [A, B, C, ROOT] {
            assert!(!data.contains(private));
        }
    }
}

#[test]
fn untrusted_identifiers_and_duplicates_fail_before_writing() {
    for args in [
        vec![],
        vec!["--preview", "air", A],
        vec!["--unknown"],
        [DB, DB].concat(),
        [PREVIEW, PREVIEW].concat(),
        [PREVIEW, &["--preview", "studio", B, ROOT]].concat(),
        [DB, &["--preview", "studio", C, ROOT]].concat(),
    ] {
        assert!(Plan::build(ZONE, &args).is_err());
    }
    assert!(
        Plan::build(
            ZONE,
            &[PREVIEW, &["--system", "studio", &A.to_uppercase(), ROOT]].concat()
        )
        .is_err()
    );
    for id in [
        "secret",
        "00000000-0000-4000-8000-000000000001",
        "00000000-0000-0000-0000-000000000000",
        "a1f7c798-bbdc-4a71-9a11-d3c2e1b81bdx",
    ] {
        assert!(Plan::build(ZONE, &["--preview", "air", id, ROOT]).is_err());
    }
    for name in [
        "../name",
        "A",
        "a-",
        "a: true",
        "foo.bar",
        "a_",
        "a\nroute",
        &"z".repeat(49),
    ] {
        assert!(Plan::build(ZONE, &["--system", name, A, ROOT]).is_err());
        assert!(Plan::build(ZONE, &["--accounts", name, "db", C, "22"]).is_err());
    }
    for ns in ["", "0", "1.5", "00", "-1", "2\n", "4294967296"] {
        assert!(Plan::build(ZONE, &["--accounts", "worker", "db", C, ns]).is_err());
    }
    for dir in [
        "~/tunnel",
        "../a",
        "/Users/../a",
        "/a/",
        "//path",
        "/path'",
        "/dir\nkey: value",
        "/x\t",
        "/$HOME",
    ] {
        assert!(Plan::build(ZONE, &["--preview", "air", A, dir]).is_err());
    }
    let tmp = Tmp::new();
    let dest = tmp.0.join("plan");
    let result = run(&[
        "prepare".into(),
        ZONE.into(),
        dest.clone().into_os_string(),
        "--preview".into(),
        "air".into(),
        "private-canary".into(),
        ROOT.into(),
    ]);
    assert!(!result.unwrap_err().contains("canary") && !dest.exists());
}

#[test]
fn verification_rejects_changed_files_extra_tunnels_and_links() {
    let tmp = Tmp::new();
    let dest = tmp.0.join("plan");
    let p = Plan::build(ZONE, &[DB, PREVIEW].concat()).unwrap();
    p.save(&dest).unwrap();
    p.check(&dest).unwrap();
    assert!(p.save(&dest).is_err());
    fs::create_dir(dest.join("accounts/build")).unwrap();
    p.check(&dest).unwrap();
    let extra = dest.join("system-other");
    fs::create_dir(&extra).unwrap();
    assert!(p.check(&dest).is_err());
    fs::remove_dir(extra).unwrap();
    let path = dest.join("preview-studio/tunnel.yml");
    let saved = fs::read_to_string(&path).unwrap();
    fs::write(&path, saved.replace("8791", "8792")).unwrap();
    assert!(p.check(&dest).is_err());
    fs::write(&path, &saved).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(p.check(&dest).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    p.check(&dest).unwrap();
    let copy = tmp.0.join("copy");
    fs::hard_link(&path, &copy).unwrap();
    assert!(p.check(&dest).is_err());
    fs::remove_file(&path).unwrap();
    symlink(&copy, &path).unwrap();
    assert!(p.check(&dest).is_err());
    assert_eq!(fs::read_to_string(copy).unwrap(), saved);
    let link = tmp.0.join("link");
    symlink(&dest, &link).unwrap();
    assert!(p.check(&link).is_err());
}

#[test]
fn registration_is_an_explicit_part_of_the_verified_d1_plan() {
    let tmp = Tmp::new();
    let dest = tmp.0.join("private");
    let flag: &[&str] = &["--registration", "approved"];
    let requested = [DB, flag, PREVIEW].concat();
    let plan = Plan::build(ZONE, &requested).unwrap();
    plan.save(&dest).unwrap();
    let mut args: Vec<OsString> = vec![ZONE.into(), dest.clone().into_os_string()];
    args.extend(DB.iter().chain(PREVIEW).map(OsString::from));
    assert!(verify_accounts(&args).is_err());
    args.extend(flag.iter().map(OsString::from));
    let target = verify_accounts(&args).unwrap();
    assert!(target.approved);
    assert_eq!(target.host, "devkey-accounts.example.org");
    assert_eq!(target.database, "staging-database");
    assert_eq!(target.uuid, C);
    assert_eq!(
        target.config,
        dest.join("accounts/wrangler.toml").canonicalize().unwrap()
    );
    for opts in [
        [DB, flag, flag].concat(),
        [DB, &["--registration", "open"]].concat(),
        [PREVIEW, flag].concat(),
    ] {
        assert!(Plan::build(ZONE, &opts).is_err());
    }
    let f = &target.config;
    fs::write(f, fs::read_to_string(f).unwrap().replace(C, B)).unwrap();
    assert!(verify_accounts(&args).is_err());
}

#[test]
fn selected_hosts_bind_the_tunnel_worker_firewall_and_admin_check() {
    let tmp = Tmp::new();
    let dest = tmp.0.join("private");
    let options = [
        PREVIEW,
        &["--subdomain", "mac-test"],
        SYSTEM,
        &["--subdomain", "system-test"],
        DB,
        &["--subdomain", "accounts-test"],
    ]
    .concat();
    let plan = Plan::build(ZONE, &options).unwrap();
    assert!(plan.files["preview-studio/tunnel.yml"].contains(
        "hostname: mac-test.example.org\n    path: ^/devkey/v2$\n    service: http://127.0.0.1:8791"
    ));
    assert!(plan.files["system-studio/tunnel.yml"].contains("hostname: system-test.example.org\n    path: ^/devkey/v2$\n    service: http://127.0.0.1:8792"));
    let config = &plan.files["accounts/wrangler.toml"];
    assert!(config.contains("AUDIENCE = \"https://accounts-test.example.org\""));
    assert!(config.contains("pattern = \"accounts-test.example.org\""));
    assert!(config.contains("REGISTRATION = \"closed\""));
    for host in ["mac-test", "system-test", "accounts-test"] {
        let fqdn = format!("{host}.example.org");
        assert_eq!(plan.files["hosts.tsv"].matches(&fqdn).count(), 1);
        assert_eq!(plan.files["edge-rules.txt"].matches(&fqdn).count(), 1);
    }
    plan.save(&dest).unwrap();
    let mut args: Vec<OsString> = vec![ZONE.into(), dest.into_os_string()];
    args.extend(options.iter().map(OsString::from));
    let verified = verify_accounts(&args).unwrap();
    assert_eq!(verified.host, "accounts-test.example.org");
    assert_eq!(verified.uuid, C);
    assert!(!verified.approved);
    *args.last_mut().unwrap() = "wrong-test".into();
    assert!(verify_accounts(&args).is_err());
    args.truncate(args.len() - 2);
    assert!(verify_accounts(&args).is_err());
}

#[test]
fn reject_ambiguous_hosts_and_out_of_zone_routes_before_writing() {
    let custom: &[&str] = &["--subdomain", "mac-test"];
    for options in [
        [custom, PREVIEW].concat(),
        [DB, custom, custom].concat(),
        [DB, custom, PREVIEW, custom].concat(),
        [SYSTEM, custom, PREVIEW, custom].concat(),
        [PREVIEW, &["--subdomain", "devkey-accounts"], DB].concat(),
        [DB, &["--subdomain", "devkey-system-studio"], SYSTEM].concat(),
        [SYSTEM, &["--subdomain"]].concat(),
    ] {
        assert!(Plan::build(ZONE, &options).is_err());
    }
    for label in [
        "",
        "*",
        "../bad",
        "a.b",
        "user@host",
        "UPPER",
        "https://evil",
        "mac:8080",
        "mac-",
        "xn--target",
        "a\npath",
        "mac.*",
        &"a".repeat(49),
    ] {
        for args in [DB, PREVIEW, SYSTEM] {
            assert!(Plan::build(ZONE, &[args, &["--subdomain", label]].concat()).is_err());
        }
    }
}

#[test]
fn dedicated_connector_rejects_mixed_plans_and_rechecks_the_route() {
    for opts in [
        PREVIEW.to_vec(),
        SYSTEM.to_vec(),
        DB.to_vec(),
        [PREVIEW, SYSTEM].concat(),
        [PREVIEW, DB].concat(),
    ] {
        let tmp = Tmp::new();
        let dir = tmp.0.join("plan");
        let plan = Plan::build(ZONE, &opts).unwrap();
        plan.save(&dir).unwrap();
        let mut args = vec![OsString::from(ZONE), dir.into_os_string()];
        args.extend(opts.iter().map(OsString::from));
        if opts != PREVIEW && opts != SYSTEM {
            assert!(verify_bridge(&args).is_err());
            continue;
        }
        let bridge = verify_bridge(&args).unwrap();
        assert_eq!(bridge.system, opts == SYSTEM);
        assert_eq!(bridge.uuid, opts[2]);
        assert_eq!(
            bridge.host,
            if bridge.system {
                "devkey-system-studio.example.org"
            } else {
                "devkey-mac-studio.example.org"
            }
        );
        assert_eq!(
            bridge.credentials,
            Path::new(ROOT).join(format!("{}.json", opts[2]))
        );
        fs::write(bridge.config, "tunnel: tampered").unwrap();
        assert!(verify_bridge(&args).is_err());
    }
}

#[test]
fn socket_origins_are_exact_private_and_separate_from_the_control_socket() {
    let home = "/Users/Example User";
    let private: &[&str] = &["--private-home", home];
    let opts = [
        PREVIEW,
        &["--subdomain", "mac-test"],
        private,
        SYSTEM,
        private,
        DB,
    ]
    .concat();
    let plan = Plan::build(ZONE, &opts).unwrap();
    for mode in ["preview", "system"] {
        let config = &plan.files[&format!("{mode}-studio/tunnel.yml")];
        assert!(config.contains(&format!(
            "    service: 'unix:{home}/.devkey-bridge/{mode}.sock'\n"
        )));
        assert!(!config.contains("127.0.0.1") && !config.contains("control.sock"));
        assert_eq!(config.matches("service:").count(), 2);
        assert!(config.ends_with("  - service: http_status:404\n"));
        assert!(plan.files["hosts.tsv"].contains(&format!("unix:{mode}.sock\n")));
    }
    for name in ["hosts.tsv", "edge-rules.txt", "accounts/wrangler.toml"] {
        assert!(!plan.files[name].contains(home));
    }
    let dir = Tmp::new();
    let dest = dir.0.join("plan");
    let args = [PREVIEW, private].concat();
    Plan::build(ZONE, &args).unwrap().save(&dest).unwrap();
    let mut cli = vec![OsString::from(ZONE), dest.into_os_string()];
    cli.extend(args.iter().map(OsString::from));
    let parsed = verify_bridge(&cli).unwrap();
    assert_eq!(
        parsed.socket,
        Some(Path::new(home).join(".devkey-bridge/preview.sock"))
    );
    cli.truncate(cli.len() - 2);
    assert!(verify_bridge(&cli).is_err());
}

#[test]
fn private_socket_option_cannot_choose_an_arbitrary_file_or_escape_yaml() {
    for home in [
        "",
        ".",
        "/",
        "/a/../b",
        "/a//b",
        "/Users/Test/",
        "/a'\nservice: http://host",
        "/a#b",
        "/a:b",
        "/user\0name",
        &format!("/{}", "x".repeat(90)),
    ] {
        assert!(Plan::build(ZONE, &[SYSTEM, &["--private-home", home]].concat()).is_err());
    }
    let opt: &[&str] = &["--private-home", "/Users/Test"];
    for args in [
        [DB, opt].concat(),
        [opt, PREVIEW].concat(),
        [PREVIEW, opt, opt].concat(),
        [PREVIEW, opt, &["--subdomain", "mac-test"]].concat(),
    ] {
        assert!(Plan::build(ZONE, &args).is_err());
    }
}

#[test]
fn dedicated_bridge_host_matches_the_verified_custom_route() {
    for mode in [PREVIEW, SYSTEM] {
        let tmp = Tmp::new();
        let dir = tmp.0.join("plan");
        let opts = [
            mode,
            &["--subdomain", "phone-test", "--private-home", "/Users/Test"],
        ]
        .concat();
        Plan::build(ZONE, &opts).unwrap().save(&dir).unwrap();
        let mut args = vec![OsString::from(ZONE), dir.into_os_string()];
        args.extend(opts.iter().map(OsString::from));
        let bridge = verify_bridge(&args).unwrap();
        assert_eq!(bridge.host, "phone-test.example.org");
        let mut alternate = args.clone();
        alternate[7] = "other".into();
        assert!(verify_bridge(&alternate).is_err());
        let yaml = fs::read_to_string(&bridge.config).unwrap();
        let changed = yaml.replace(&bridge.host, "other.example.org");
        assert_ne!(changed, yaml);
        fs::write(&bridge.config, changed).unwrap();
        assert!(verify_bridge(&args).is_err());
    }
}
