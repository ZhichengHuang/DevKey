use super::super::tests::{Fake, ID, OLD, target};
use super::*;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::PathBuf;
use std::process::{Command, Output};

fn config() -> Value {
    json!({"project":"demo","vault":"Demo Vault","providers":{"Test Provider":{"fields":["KEY_NAME"]}},
        "targets":{"github":{"owner/repository":{"GH_ALIAS":"KEY_NAME"}},
        "cloudflare":{"demo-worker":{"CF_ALIAS":"KEY_NAME"}}}})
}

fn args() -> Vec<String> {
    [
        "dev",
        "KEY_NAME",
        target().account,
        target().vault_id,
        ID,
        "--github",
        "create",
        "owner/repository",
        "42",
        "GH_ALIAS",
        &"1".repeat(64),
        "--worker",
        "replace",
        "demo-worker",
        &"a".repeat(32),
        &"b".repeat(32),
        "CF_ALIAS",
    ]
    .map(str::to_owned)
    .to_vec()
}

#[test]
fn sync_run_requires_distinct_explicit_destinations_for_one_source() {
    let cfg = config();
    let a = args();
    let plan = Scope::new(&cfg, &a).unwrap();
    assert_eq!(plan.entries.len(), 2);
    assert_eq!(plan.entries[0].args[5], plan.entries[1].args[6]);
    for index in 0..a.len() {
        let mut bad = a.clone();
        bad[index] = "-".into();
        assert!(Scope::new(&cfg, &bad).is_err(), "{index}");
    }
    for len in 0..a.len() {
        assert!(Scope::new(&cfg, &a[..len]).is_err());
    }
    let mut dup = a.clone();
    dup.extend_from_slice(&a[5..11]);
    assert!(Scope::new(&cfg, &dup).is_err());
    let mut many = cfg.clone();
    let mut list = a.clone();
    for n in 0..7 {
        let name = format!("test-worker-{n}");
        many["targets"]["cloudflare"][&name] = json!({"OTHER":"KEY_NAME"});
        list.extend(
            [
                "--worker",
                "create",
                &name,
                &"a".repeat(32),
                &format!("{:032x}", n + 1),
                "OTHER",
            ]
            .map(str::to_owned),
        );
        assert_eq!(Scope::new(&many, &list).is_ok(), n < 6);
    }
    list[21] = "b".repeat(32);
    assert!(Scope::new(&many, &list[..53]).is_err());
}

struct FakeSite<'a> {
    kind: &'a str,
    mode: &'a str,
}
impl sync::Destination for FakeSite<'_> {
    type State = u8;
    const BEFORE: &'static str = "before";
    const AFTER: &'static str = "after";
    fn observe(&self) -> Result<u8> {
        if self.kind == "cloudflare" && self.mode == "broken" {
            bail!("unavailable")
        }
        Ok(if Path::new(self.kind).exists() {
            2
        } else if self.mode == "drift" {
            3
        } else if self.kind == "cloudflare" {
            1
        } else {
            0
        })
    }
    fn fingerprint(&self, state: &u8) -> Result<String> {
        hash(&(self.kind, *state))
    }
    fn exists(&self, state: &u8) -> bool {
        *state != 0
    }
    fn label(&self) -> String {
        self.kind.to_owned()
    }
    fn confirmation(&self, action: &str, _: &u8) -> (String, String) {
        ("Test only".into(), format!("{action} {}", self.kind))
    }
    fn submit(&self, value: &str) -> Result<()> {
        assert!(value == OLD);
        let j = read()?.unwrap();
        assert!(j.pending && j.targets[j.completed].kind == self.kind);
        if self.mode == "crash-before" {
            std::process::exit(27);
        }
        let mut log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.kind)?;
        log.write_all(b"+")?;
        log.sync_all()?;
        if self.mode == "crash-after" {
            std::process::exit(28);
        }
        if self.mode == "lost" {
            bail!(OLD);
        }
        if self.mode == "corrupt" {
            fs::write(FILE, b"broken")?;
        }
        Ok(())
    }
    fn confirmed(&self, before: &u8, after: &u8) -> bool {
        after > before
    }
    fn report(&self) -> Value {
        json!({})
    }
}

// Spawn a fresh test executable for each command to exercise durable state and
// real inter-process locking without changing the test runner's cwd.
#[test]
#[ignore = "child of the disposable sync-run tests"]
fn sync_run_fixture_child() {
    let root = std::env::current_dir().unwrap();
    assert!(
        root.file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("dk-sync-test-")
    );
    let mode = std::env::var("DEVKEY_SYNTHETIC_STEP").unwrap();
    let (cfg, _) = active().unwrap();
    let mut a = args();
    if mode == "different-target" {
        a[8] = "43".into();
    }
    let scope = Scope::new(&cfg, &a).unwrap();
    let op = Fake {
        mode: match mode.as_str() {
            "stale" => "stale",
            "version" => "version",
            "user" => "user",
            _ => "",
        },
        ..Default::default()
    };
    let changed = matches!(mode.as_str(), "version" | "user");
    if changed {
        op.reads.set(1);
    }
    let run = std::env::var("DEVKEY_SYNTHETIC_RUN").unwrap();
    let pos = std::env::var("DEVKEY_SYNTHETIC_INDEX").unwrap();
    let site = |entry: &Selection, j: Option<&Journal>| {
        let mut prompts = 0;
        visit(
            &FakeSite {
                kind: entry.kind,
                mode: &mode,
            },
            &entry.args[0],
            &scope.target,
            scope.item_id,
            &cfg,
            &op,
            j,
            |message| {
                assert!(!changed, "stale source must stop before consent");
                prompts += 1;
                assert!(
                    message.contains(&run)
                        && message.contains(entry.kind)
                        && !message.contains(OLD)
                );
                let reply = match prompts {
                    1 => "REVIEW dddddd 7".to_owned(),
                    2 if mode == "cancel" => String::new(),
                    2 => format!("{} {}", entry.args[0], entry.kind),
                    _ => panic!(),
                };
                Ok(Zeroizing::new(reply.into_bytes()))
            },
        )
    };
    let response = match mode.as_str() {
        "start" | "broken" => scope.start(&op, |e| site(e, None)),
        "archive" => close(&run, false, |_| panic!()),
        "abandon" => close(&run, true, |_| {
            Ok(Zeroizing::new(format!("ABANDON {run}").into_bytes()))
        }),
        "refuse" => close(&run, true, |_| Ok(Zeroizing::new(vec![]))),
        "single" => sync::execute(
            &FakeSite {
                kind: "github",
                mode: "",
            },
            "create",
            &scope.target,
            scope.item_id,
            &op,
            None,
            || true,
            |_| panic!("active run must block standalone writes"),
        ),
        _ => scope.send(&run, &pos, |e, j| site(e, Some(j))),
    };
    if matches!(
        mode.as_str(),
        "start" | "broken" | "drift" | "different-target" | "single"
    ) {
        assert_eq!(op.reads.get(), 0);
    }
    if changed {
        assert_eq!(op.reads.get(), 1);
    }
    if let Ok(report) = response {
        println!("SYNTHETIC_RECEIPT {report}");
    } else {
        std::process::exit(26);
    }
}

struct Project(PathBuf);
impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Project {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("dk-sync-test-{}", devkey::random()));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        fs::write(path.join(CONFIG), serde_json::to_vec(&config()).unwrap()).unwrap();
        fs::set_permissions(path.join(CONFIG), fs::Permissions::from_mode(0o600)).unwrap();
        Self(path)
    }
    fn invoke(&self, mode: &str, id: &str, index: usize) -> Output {
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "scan::project::vault::op::replace::batch::tests::sync_run_fixture_child",
                "--nocapture",
            ])
            .current_dir(&self.0)
            .env_clear()
            .env("DEVKEY_SYNTHETIC_STEP", mode)
            .env("DEVKEY_SYNTHETIC_RUN", id)
            .env("DEVKEY_SYNTHETIC_INDEX", index.to_string())
            .output()
            .unwrap()
    }
    fn call(&self, mode: &str, id: &str, index: usize, code: i32) -> Value {
        let output = self.invoke(mode, id, index);
        assert_eq!(
            output.status.code(),
            Some(code),
            "{mode} {:?}",
            String::from_utf8_lossy(&output.stderr)
        );
        if code != 0 {
            return Value::Null;
        }
        let stdout = String::from_utf8(output.stdout).unwrap();
        let data = stdout
            .lines()
            .find_map(|s| s.strip_prefix("SYNTHETIC_RECEIPT "))
            .unwrap();
        for name in [
            OLD,
            ID,
            "KEY_NAME",
            "owner/repository",
            "demo-worker",
            "GH_ALIAS",
            "CF_ALIAS",
        ] {
            assert!(!data.contains(name));
        }
        serde_json::from_str(data).unwrap()
    }
    fn start(&self) -> String {
        let report = self.call("start", "", 0, 0);
        assert_eq!(report["next"], 1);
        let file = self.0.join(FILE);
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
        let data = fs::read_to_string(file).unwrap();
        for name in [
            OLD,
            ID,
            "KEY_NAME",
            "owner/repository",
            "demo-worker",
            "GH_ALIAS",
            "CF_ALIAS",
            &digest(OLD.as_bytes()),
        ] {
            assert!(!data.contains(name));
        }
        report["run"].as_str().unwrap().to_owned()
    }
    fn sent(&self, kind: &str) -> usize {
        fs::read(self.0.join(kind)).unwrap_or_default().len()
    }
}

#[test]
fn sync_run_resumes_only_the_next_target_and_archives_without_replacement() {
    let p = Project::new();
    p.call("broken", "", 0, 26);
    assert!(!p.0.join(FILE).exists());
    let id = p.start();
    p.call("single", &id, 1, 26);
    p.call("send", &id, 2, 26);
    p.call("send", "other", 1, 26);
    p.call("different-target", &id, 1, 26);
    p.call("archive", &id, 0, 26);
    p.call("cancel", &id, 1, 26);
    p.call("stale", &id, 1, 26);
    assert_eq!(p.sent("github"), 0);
    let first = p.call("send", &id, 1, 0);
    assert_eq!(first["next"], 2);
    p.call("send", &id, 1, 26);
    p.call("drift", &id, 2, 26);
    p.call("cancel", &id, 2, 26);
    p.call("start", "", 0, 26);
    let last = p.call("send", &id, 2, 0);
    assert_eq!(last["complete"], true);
    assert_eq!(last["valuesVerified"], false);
    p.call("send", &id, 2, 26);
    let archive = p.0.join(format!(".devkey-sync-{id}.json"));
    fs::write(&archive, b"preserve").unwrap();
    p.call("archive", &id, 0, 26);
    assert_eq!(fs::read(&archive).unwrap(), b"preserve");
    fs::remove_file(&archive).unwrap();
    p.call("archive", &id, 0, 0);
    assert!(archive.exists() && !p.0.join(FILE).exists());
    assert_eq!((p.sent("github"), p.sent("cloudflare")), (1, 1));
}

#[test]
fn sync_run_crashes_and_lost_replies_require_deliberate_abandonment() {
    for (mode, code, count) in [
        ("crash-before", 27, 0),
        ("crash-after", 28, 1),
        ("lost", 26, 1),
    ] {
        let p = Project::new();
        let id = p.start();
        p.call("send", &id, 1, 0);
        p.call(mode, &id, 2, code);
        let file = p.0.join(FILE);
        let data = fs::read(&file).unwrap();
        let j: Record = serde_json::from_slice(&data).unwrap();
        assert!(j.journal.pending && j.journal.completed == 1);
        assert_eq!(j.journal.report()["next"], Value::Null);
        for action in ["send", "archive", "refuse", "single"] {
            p.call(action, &id, 2, 26);
        }
        assert_eq!(fs::read(&file).unwrap(), data);
        assert_eq!((p.sent("github"), p.sent("cloudflare")), (1, count));
        assert_eq!(p.call("abandon", &id, 2, 0)["abandoned"], true);
        assert!(!file.exists());
    }
}

#[test]
fn sync_run_racing_processes_submit_once_and_reject_record_damage() {
    let p = Project::new();
    let id = p.start();
    let accepted = std::thread::scope(|s| {
        let jobs = (0..4)
            .map(|_| s.spawn(|| p.invoke("send", &id, 1)))
            .collect::<Vec<_>>();
        jobs.into_iter()
            .map(|h| h.join().unwrap().status.code().unwrap())
            .map(|code| {
                assert!(matches!(code, 0 | 26));
                usize::from(code == 0)
            })
            .sum::<usize>()
    });
    assert_eq!((accepted, p.sent("github")), (1, 1));
    let f = p.0.join(FILE);
    let backup = p.0.join("backup");
    fs::hard_link(&f, &backup).unwrap();
    p.call("send", &id, 2, 26);
    fs::remove_file(&f).unwrap();
    std::os::unix::fs::symlink(&backup, &f).unwrap();
    p.call("send", &id, 2, 26);
    fs::remove_file(&f).unwrap();
    fs::rename(&backup, &f).unwrap();
    fs::set_permissions(&f, fs::Permissions::from_mode(0o644)).unwrap();
    p.call("send", &id, 2, 26);
    fs::set_permissions(&f, fs::Permissions::from_mode(0o600)).unwrap();
    p.call("corrupt", &id, 2, 26);
    p.call("send", &id, 2, 26);
    assert_eq!(p.sent("cloudflare"), 1);
    assert_eq!(fs::read(f).unwrap(), b"broken");
}

#[test]
fn sync_run_rejects_changed_source_user_version_config_and_project() {
    let p = Project::new();
    let id = p.start();
    p.call("send", &id, 1, 0);
    p.call("version", &id, 2, 26);
    p.call("user", &id, 2, 26);
    let q = Project::new();
    fs::copy(p.0.join(FILE), q.0.join(FILE)).unwrap();
    q.call("send", &id, 2, 26);
    let mut different = config();
    different["project"] = json!("another");
    fs::write(p.0.join(CONFIG), serde_json::to_vec(&different).unwrap()).unwrap();
    p.call("send", &id, 2, 26);
    assert_eq!(p.sent("cloudflare") + q.sent("cloudflare"), 0);
    assert_eq!(
        fs::read(p.0.join(FILE)).unwrap(),
        fs::read(q.0.join(FILE)).unwrap()
    );
}
