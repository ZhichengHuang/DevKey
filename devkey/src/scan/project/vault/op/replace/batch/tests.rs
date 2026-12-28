use super::super::tests::{Fake, ID, OLD, target};
use super::*;
mod rotation;
mod single;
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
    slot: Option<&'a str>,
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
        if self.slot == Some("bindings") {
            let sent = fs::metadata("bindings").map(|v| v.len()).unwrap_or(0);
            return Ok(1 + sent as u8 + u8::from(self.mode == "drift"));
        }
        Ok(if Path::new(self.slot.unwrap_or(self.kind)).exists() {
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
            .open(self.slot.unwrap_or(self.kind))?;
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
    let (one, mode) = if let Some(step) = mode.strip_prefix("gh-one-") {
        (Some("github"), step)
    } else if let Some(step) = mode.strip_prefix("cf-one-") {
        (Some("cloudflare"), step)
    } else {
        (None, mode.as_str())
    };
    let bindings = mode.starts_with("bindings-");
    let mode = mode.trim_start_matches("bindings-");
    let aliases = mode.starts_with("aliases-");
    let mode = mode.trim_start_matches("aliases-").to_owned();
    let run = std::env::var("DEVKEY_SYNTHETIC_RUN").unwrap();
    if mode.starts_with("rotate-") {
        return finish(rotation::step(&mode, &run));
    }
    let mut a = if let Some(kind) = one {
        single::selection(kind)
    } else if aliases || cfg["targets"].get("cloudflare").is_none() {
        alias_args(cfg["targets"].get("cloudflare").is_some())
    } else {
        args()
    };
    if bindings {
        a = binding_args();
    }
    if mode == "reordered" {
        a[5..17].rotate_left(6);
    }
    if mode.starts_with("eight-") {
        a = eight().1;
    }
    if matches!(
        mode.as_str(),
        "review-wrong" | "different-target" | "history-other"
    ) {
        a[8] = "43".into();
    }
    let scope = Scope::new(&cfg, &a).unwrap();
    let op = Fake {
        mode: match mode.as_str() {
            "stale" => "stale",
            "version" | "record-version" | "review-version" | "review-race" => "version",
            "user" | "review-user" => "user",
            _ => "",
        },
        ..Default::default()
    };
    let changed = matches!(
        mode.as_str(),
        "version" | "user" | "review-user" | "review-version" | "record-version"
    );
    if changed {
        op.reads.set(1);
    }
    let pos = std::env::var("DEVKEY_SYNTHETIC_INDEX").unwrap();
    let site = |entry: &Selection, j: Option<&Journal>| {
        let mut prompts = 0;
        visit(
            &FakeSite {
                slot: if bindings && entry.kind == "cloudflare" {
                    Some("bindings")
                } else if aliases && entry.kind == "github" {
                    Some(entry.args[4].as_str())
                } else {
                    mode.starts_with("eight-").then_some(entry.args[2].as_str())
                },
                kind: entry.kind,
                mode: if mode == "eight-lost" {
                    "lost"
                } else if mode == "split" && entry.args[5] == "CF_SECOND" {
                    "drift"
                } else {
                    &mode
                },
            },
            &entry.args[0],
            (&scope.target, scope.item_id),
            &cfg,
            &op,
            j,
            |message| {
                assert!(!changed, "stale source must stop before consent");
                prompts += 1;
                if mode == "send-swap" && prompts == 2 {
                    fs::rename(rotation::FILE, "rot-away")?;
                }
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
        m if m.starts_with("direct-") => single::direct(&scope, &op, &m[7..]),
        "start-linked" | "start-manual" => {
            scope.start(&op, Some((&run, mode == "start-manual")), |e| site(e, None))
        }
        "start" | "broken" | "eight-start" | "split" => scope.start(&op, None, |e| site(e, None)),
        "archive" | "eight-archive" => close(&run, false, |_| panic!()),
        "abandon" => close(&run, true, |_| {
            Ok(Zeroizing::new(format!("ABANDON {run}").into_bytes()))
        }),
        "refuse" => close(&run, true, |_| Ok(Zeroizing::new(vec![]))),
        "status" => review::status(&run),
        "history" => history::report(&[]),
        "history-scope" | "history-other" => {
            let mut input = vec!["--scope".to_string()];
            input.extend(a.clone());
            history::report(&input)
        }
        "history-invalid" => history::report(&["--scope".to_owned()]),
        m if m.starts_with("review") || m.starts_with("record-") => {
            let id = if m.starts_with("record-") {
                let id = if m == "record-wrong" {
                    devkey::random()
                } else {
                    rotation::id()
                };
                Some(id)
            } else {
                None
            };
            let result = scope.review(&run, &op, id.as_deref(), |entry| {
                if m == "record-swap" && entry.kind == "cloudflare" {
                    fs::rename(rotation::FILE, "rot-away")?;
                }
                if m == "record-blocked" {
                    panic!("invalid rotation must fail before remote observations");
                }
                assert_ne!(m, "review-wrong");
                if m == "review-race" {
                    op.reads.set(1);
                }
                if m == "review-close" && entry.kind == "github" {
                    close(&run, false, |_| panic!())?;
                }
                let mode = match m {
                    "review-offline" | "record-offline" => "broken",
                    "review-drift" => "drift",
                    _ => "",
                };
                let mut observed = observe(&FakeSite {
                    kind: entry.kind,
                    mode,
                    slot: if bindings && entry.kind == "cloudflare" {
                        Some("bindings")
                    } else {
                        (aliases && entry.kind == "github").then_some(entry.args[4].as_str())
                    },
                });
                if m == "record-deployment-drift" && entry.args[5] == "CF_ALIAS" {
                    observed.as_mut().unwrap().fingerprint = hash(&"changed deployment")?;
                }
                if m == "record-binding-missing" && entry.args[5] == "CF_ALIAS" {
                    observed.as_mut().unwrap().exists = false;
                }
                if m == "record-alias-drift" && entry.args[4] == "GH_SECOND" {
                    observed.as_mut().unwrap().fingerprint = hash(&"changed second alias")?;
                }
                if matches!(m, "review-updated" | "record-updated") && entry.kind == "github" {
                    observed.as_mut().unwrap().fingerprint = hash(&"changed timestamp")?;
                }
                Ok(observed)
            });
            if !changed && m != "review-race" {
                assert_eq!(op.reads.get(), 0);
            }
            assert_eq!(op.edits.get(), 0);
            result
        }
        "single" => sync::execute(
            &FakeSite {
                slot: None,
                kind: "github",
                mode: "",
            },
            "create",
            (&scope.target, scope.item_id),
            &op,
            Tracking::Unrecorded,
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
    finish(response);
}

fn finish(response: Result<Value>) {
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
            "GH_SECOND",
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
            "GH_SECOND",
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

fn eight() -> (Value, Vec<String>) {
    let mut a = args()[..5].to_vec();
    let mut c = config();
    c["targets"] = json!({"cloudflare":{}});
    for n in 1..=8 {
        let name = format!("worker-{n}");
        c["targets"]["cloudflare"][&name] = json!({"CF_ALIAS":"KEY_NAME"});
        a.extend(
            [
                "--worker",
                "replace",
                &name,
                &"a".repeat(32),
                &format!("{n:032x}"),
                "CF_ALIAS",
            ]
            .map(str::to_owned),
        );
    }
    (c, a)
}

#[test]
fn sync_run_eight_targets_each_once_with_fresh_processes() {
    let p = Project::new();
    fs::write(p.0.join(CONFIG), serde_json::to_vec(&eight().0).unwrap()).unwrap();
    let started = p.call("eight-start", "", 0, 0);
    assert_eq!(started["targets"].as_array().unwrap().len(), 8);
    let id = started["run"].as_str().unwrap();
    for n in 1..=8 {
        p.call("eight-send", id, n + 1, 26);
        p.call("eight-send", id, n - 1, 26);
        let sent = p.call("eight-send", id, n, 0);
        assert_eq!(sent["completed"], n);
        assert_eq!(sent["complete"], n == 8);
        assert_eq!(
            sent["next"],
            if n == 8 { Value::Null } else { json!(n + 1) }
        );
        p.call("eight-send", id, n, 26);
        for i in 1..=8 {
            let name = format!("worker-{i}");
            assert_eq!(p.sent(&name), usize::from(i <= n));
            assert_eq!(
                sent["targets"][i - 1]["state"],
                if i <= n {
                    "metadata-confirmed"
                } else {
                    "waiting"
                }
            );
        }
    }
    p.call("eight-archive", id, 0, 0);
    assert!(p.0.join(format!(".devkey-sync-{id}.json")).is_file());
}

#[test]
fn sync_run_eight_lost_receipt_at_four_stops_the_tail() {
    let p = Project::new();
    fs::write(p.0.join(CONFIG), serde_json::to_vec(&eight().0).unwrap()).unwrap();
    let started = p.call("eight-start", "", 0, 0);
    let id = started["run"].as_str().unwrap();
    for n in 1..=3 {
        p.call("eight-send", id, n, 0);
    }
    p.call("eight-lost", id, 4, 26);
    for n in 1..=8 {
        p.call("eight-send", id, n, 26);
        assert_eq!(p.sent(&format!("worker-{n}")), usize::from(n <= 4));
    }
    let r: Record = serde_json::from_slice(&fs::read(p.0.join(FILE)).unwrap()).unwrap();
    let report = r.journal.report();
    assert_eq!(report["completed"], 3);
    assert_eq!(report["uncertain"], true);
    assert_eq!(report["next"], Value::Null);
    assert_eq!(report["targets"][3]["state"], "uncertain");
    for n in 4..8 {
        assert_eq!(report["targets"][n]["state"], "waiting");
    }
}

#[test]
fn sync_run_reviews_active_and_archived_targets_without_values_or_mutation() {
    let p = Project::new();
    let id = p.start();
    let first = p.call("review", &id, 0, 0);
    assert_eq!(first["targets"][0]["comparison"], "matches-preflight");
    assert_eq!(first["attentionRequired"], true);
    assert_eq!(first["next"], Value::Null);
    p.call("send", &id, 1, 0);
    let changed = p.call("review-drift", &id, 0, 0);
    assert_eq!(changed["targets"][0]["comparison"], "matches-receipt");
    assert_eq!(changed["targets"][1]["comparison"], "changed-before-send");
    p.call("send", &id, 2, 0);
    let file = p.0.join(FILE);
    let record = fs::read(&file).unwrap();
    let r: Record = serde_json::from_slice(&record).unwrap();
    assert_eq!(r.version, 2);
    assert!(r.journal.targets.iter().all(|e| e.receipt.is_some()));
    let full = p.call("review", &id, 0, 0);
    assert_eq!(full["sourceMetadata"], "unchanged");
    assert_eq!(full["attentionRequired"], false);
    for k in ["submitted", "valuesRead", "valuesVerified", "archived"] {
        assert_eq!(full[k], false);
    }
    assert!(!full.to_string().contains(&r.journal.source));
    for (i, e) in r.journal.targets.iter().enumerate() {
        assert!(!full.to_string().contains(e.receipt.as_ref().unwrap()));
        assert_eq!(full["targets"][i]["comparison"], "matches-receipt");
    }
    for mode in ["review-version", "review-user"] {
        let v = p.call(mode, &id, 0, 0);
        assert_eq!(v["attentionRequired"], true);
        assert_eq!(v["sourceMetadata"], "changed");
    }
    for mode in ["review-race", "review-wrong"] {
        p.call(mode, &id, 0, 26);
    }
    let updated = p.call("review-updated", &id, 0, 0);
    assert_eq!(updated["targets"][0]["comparison"], "changed");
    let offline = p.call("review-offline", &id, 0, 0);
    assert_eq!(offline["targets"][1]["comparison"], "unavailable");
    assert_eq!(offline["attentionRequired"], true);
    assert_eq!(fs::read(&file).unwrap(), record);
    assert_eq!((p.sent("github"), p.sent("cloudflare")), (1, 1));
    p.call("review-close", &id, 0, 26);
    let archive = p.0.join(format!(".devkey-sync-{id}.json"));
    assert_eq!(p.call("status", &id, 0, 0)["archived"], true);
    let reviewed = p.call("review", &id, 0, 0);
    assert_eq!(reviewed["archived"], true);
    assert_eq!(reviewed["attentionRequired"], false);
    fs::remove_file(p.0.join("github")).unwrap();
    let missing = p.call("review", &id, 0, 0);
    assert_eq!(missing["targets"][0]["comparison"], "missing");
    assert_eq!(missing["attentionRequired"], true);
    p.start();
    assert_eq!(p.call("review", &id, 0, 0)["otherActiveRun"], true);
    assert_eq!(fs::read(archive).unwrap(), record);
}

#[test]
fn sync_run_review_preserves_uncertainty_and_abandoned_history() {
    let p = Project::new();
    let id = p.start();
    p.call("send", &id, 1, 0);
    p.call("lost", &id, 2, 26);
    let before = fs::read(p.0.join(FILE)).unwrap();
    for action in ["review", "review-offline"] {
        let v = p.call(action, &id, 0, 0);
        assert_eq!(v["uncertain"], true);
        assert_eq!(v["attentionRequired"], true);
        assert_eq!(v["targets"][1]["state"], "uncertain");
        assert_eq!(
            v["targets"][1]["comparison"],
            if action == "review" {
                "uncertain"
            } else {
                "unavailable"
            }
        );
        assert_eq!(v["next"], Value::Null);
        p.call("send", &id, 2, 26);
    }
    assert_eq!(fs::read(p.0.join(FILE)).unwrap(), before);
    p.call("abandon", &id, 0, 0);
    let archived = p.call("review", &id, 0, 0);
    assert_eq!(archived["abandoned"], true);
    assert_eq!(archived["next"], Value::Null);
    assert_eq!(p.sent("cloudflare"), 1);
}

#[test]
fn sync_run_review_refuses_ambiguous_unsafe_or_altered_records_and_supports_v1() {
    let p = Project::new();
    let id = p.start();
    p.call("send", &id, 1, 0);
    let path = p.0.join(FILE);
    let mut r: Record = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    r.version = 1;
    r.journal.targets[0].receipt = None;
    r.checksum = hash(&r.journal).unwrap();
    let old = serde_json::to_vec(&r).unwrap();
    assert!(!String::from_utf8_lossy(&old).contains("receipt"));
    fs::write(&path, &old).unwrap();
    assert_eq!(
        p.call("review", &id, 0, 0)["targets"][0]["comparison"],
        "no-receipt"
    );
    p.call("send", &id, 2, 0);
    let report = p.call("review", &id, 0, 0);
    assert_eq!(report["targets"][0]["comparison"], "no-receipt");
    assert_eq!(report["targets"][1]["comparison"], "matches-receipt");
    assert_eq!(report["attentionRequired"], true);
    p.call("archive", &id, 0, 0);
    let archive = p.0.join(format!(".devkey-sync-{id}.json"));
    for invalid in ["../bad", "", &devkey::random()] {
        p.call("status", invalid, 0, 26);
    }
    fs::copy(&archive, &path).unwrap();
    p.call("review", &id, 0, 26);
    fs::remove_file(&path).unwrap();
    fs::set_permissions(&archive, fs::Permissions::from_mode(0o644)).unwrap();
    p.call("review", &id, 0, 26);
    fs::set_permissions(&archive, fs::Permissions::from_mode(0o600)).unwrap();
    let backup = p.0.join("backup");
    fs::rename(&archive, &backup).unwrap();
    std::os::unix::fs::symlink(&backup, &archive).unwrap();
    p.call("review", &id, 0, 26);
    fs::remove_file(&archive).unwrap();
    fs::rename(&backup, &archive).unwrap();
    r.journal.targets[1].receipt = Some("a".repeat(64));
    r.version = 2;
    r.checksum = hash(&r.journal).unwrap();
    fs::write(&archive, serde_json::to_vec(&r).unwrap()).unwrap();
    p.call("review", &id, 0, 26);
}

#[test]
fn sync_run_history_reports_completed_abandoned_uncertain_and_active_without_replay() {
    let p = Project::new();
    let empty = p.call("history", "", 0, 0);
    assert_eq!(empty["runs"], json!([]));
    assert_eq!(empty["attentionRequired"], true);
    p.call("history-invalid", "", 0, 26);
    let id = p.start();
    p.call("send", &id, 1, 0);
    p.call("send", &id, 2, 0);
    p.call("archive", &id, 0, 0);
    let clean = p.call("history-scope", "", 0, 0);
    assert_eq!(clean["attentionRequired"], false);
    assert_eq!(clean["scopeMatches"], 1);
    assert_eq!(clean["runs"][0]["recordedReceipts"], 2);
    let wrong = p.call("history-other", "", 0, 0);
    assert_eq!(wrong["attentionRequired"], true);
    assert_eq!(wrong["scopeMatches"], 0);
    // Simulate a second disposable target baseline.
    fs::remove_file(p.0.join("github")).unwrap();
    let second = p.start();
    p.call("crash-before", &second, 1, 27);
    p.call("abandon", &second, 0, 0);
    let current = p.start();
    let file = p.0.join(FILE);
    let bytes = fs::read(&file).unwrap();
    let j: Record = serde_json::from_slice(&bytes).unwrap();
    let report = p.call("history-scope", "", 0, 0);
    assert_eq!(report["activeRun"], current);
    assert_eq!(report["runs"][0]["run"], current);
    assert_eq!(report["total"], 3);
    assert_eq!(report["archived"], 2);
    assert_eq!(report["completed"], 1);
    assert_eq!(report["abandoned"], 1);
    assert_eq!(report["uncertain"], 1);
    assert_eq!(report["scopeMatches"], 3);
    assert_eq!(report["attentionRequired"], true);
    let rows = report["runs"].as_array().unwrap();
    assert!(rows[1]["run"].as_str() < rows[2]["run"].as_str());
    assert!(
        rows.iter()
            .all(|r| r["next"].is_null() && r["matchesScope"] == true)
    );
    assert!(rows.iter().any(|r| r["run"] == second
        && r["abandoned"] == true
        && r["targets"][0]["state"] == "uncertain"));
    for k in ["valuesRead", "valuesVerified", "remoteChecked", "submitted"] {
        assert_eq!(report[k], false);
    }
    for private in [j.journal.source, j.journal.binding, j.checksum] {
        assert!(!report.to_string().contains(&private));
    }
    assert_eq!(p.call("history-other", "", 0, 0)["uncertain"], 1);
    assert_eq!(fs::read(file).unwrap(), bytes);
    assert_eq!((p.sent("github"), p.sent("cloudflare")), (0, 1));
}

#[test]
fn sync_run_history_rejects_unsafe_conflicting_or_misnamed_evidence() {
    let p = Project::new();
    let id = p.start();
    let path = p.0.join(FILE);
    let archive = p.0.join(format!(".devkey-sync-{id}.json"));
    fs::copy(&path, &archive).unwrap();
    p.call("history", "", 0, 26);
    fs::remove_file(&archive).unwrap();
    p.call("abandon", &id, 0, 0);
    fs::set_permissions(&archive, fs::Permissions::from_mode(0o644)).unwrap();
    p.call("history", "", 0, 26);
    fs::set_permissions(&archive, fs::Permissions::from_mode(0o600)).unwrap();
    let bad = p.0.join(format!(".devkey-sync-{}.json", devkey::random()));
    fs::rename(&archive, &bad).unwrap();
    p.call("history", "", 0, 26);
    fs::rename(&bad, &archive).unwrap();
    let backup = p.0.join("saved");
    fs::rename(&archive, &backup).unwrap();
    std::os::unix::fs::symlink(&backup, &archive).unwrap();
    p.call("history", "", 0, 26);
    fs::remove_file(&archive).unwrap();
    fs::rename(&backup, &archive).unwrap();
    p.call("history", "", 0, 0);
    fs::write(p.0.join(".devkey-sync-broken.json"), b"{}").unwrap();
    p.call("history", "", 0, 26);
}

fn alias_args(with_worker: bool) -> Vec<String> {
    let initial = args();
    let mut a = initial[..11].to_vec();
    a.extend_from_slice(&initial[5..11]);
    a[15] = "GH_SECOND".into();
    if with_worker {
        a.extend_from_slice(&initial[11..]);
    }
    a
}

#[test]
fn sync_run_aliases_bind_name_repository_id_and_remaining_capacity() {
    let mut cfg = config();
    cfg["targets"]["github"]["owner/repository"]["GH_SECOND"] = json!("KEY_NAME");
    cfg["targets"]["github"]["owner/other"] = json!({"GH_SECOND":"KEY_NAME"});
    let a = alias_args(true);
    let scope = Scope::new(&cfg, &a).unwrap();
    assert_eq!(scope.mappings().len(), 3);
    for (i, n) in [(0, 2), (1, 1), (2, 0)] {
        assert_eq!(scope.pending_creates("owner/repository", i), n);
    }
    let mut mixed = a.clone();
    mixed[12] = "replace".into();
    let scope = Scope::new(&cfg, &mixed).unwrap();
    assert_eq!(scope.pending_creates("owner/repository", 0), 1);
    for (i, v) in [
        (15, "GH_ALIAS"),
        (15, "gh_alias"),
        (14, "77"),
        (13, "owner/other"),
        (16, &"0".repeat(64)),
    ] {
        let mut bad = a.clone();
        bad[i] = v.into();
        assert!(Scope::new(&cfg, &bad).is_err());
    }
    let mut distinct = a.clone();
    distinct[13] = "owner/other".into();
    distinct[14] = "77".into();
    let scope = Scope::new(&cfg, &distinct).unwrap();
    assert_eq!(scope.pending_creates("owner/repository", 0), 1);
    assert_eq!(scope.pending_creates("owner/other", 0), 1);
    let mut bad = a.clone();
    bad.extend_from_slice(&a[17..]);
    bad[21] = "c".repeat(32);
    bad[22] = "CF_SECOND".to_owned();
    cfg["targets"]["cloudflare"]["demo-worker"]["CF_SECOND"] = json!("KEY_NAME");
    assert!(Scope::new(&cfg, &bad).is_err());
}

fn binding_args() -> Vec<String> {
    let a = args();
    let mut b = a[..5].to_vec();
    b.extend_from_slice(&a[11..17]);
    b.extend_from_slice(&a[5..11]);
    b.extend_from_slice(&a[11..17]);
    b[22] = "CF_SECOND".to_owned();
    b
}

fn binding_config() -> Value {
    let mut cfg = config();
    cfg["targets"]["cloudflare"]["demo-worker"]["CF_SECOND"] = json!("KEY_NAME");
    cfg
}

#[test]
fn sync_run_worker_chain_requires_the_same_script_and_distinct_bindings() {
    let mut cfg = binding_config();
    cfg["targets"]["cloudflare"]["demo-worker"]["cf_alias"] = json!("KEY_NAME");
    cfg["targets"]["cloudflare"]["other-worker"] = json!({"CF_SECOND":"KEY_NAME"});
    let a = binding_args();
    let scope = Scope::new(&cfg, &a).unwrap();
    assert_eq!(scope.entries[2].previous_worker, Some(0));
    for (i, value) in [
        (19, "other-worker"),
        (20, &"c".repeat(32)),
        (21, &"c".repeat(32)),
        (22, "CF_ALIAS"),
        (22, "cf_alias"),
    ] {
        let mut bad = a.clone();
        bad[i] = value.to_owned();
        assert!(Scope::new(&cfg, &bad).is_err(), "{i}");
    }
    let mut mixed = a;
    mixed[18] = "create".to_owned();
    let scope = Scope::new(&cfg, &mixed).unwrap();
    assert_eq!(scope.entries[2].previous_worker, Some(0));
}

#[test]
fn sync_run_worker_chain_rejects_split_preflight_drift_and_replay() {
    let p = Project::new();
    fs::write(
        p.0.join(CONFIG),
        serde_json::to_vec(&binding_config()).unwrap(),
    )
    .unwrap();
    p.call("bindings-split", "", 0, 26);
    assert!(!p.0.join(FILE).exists());
    let start = p.call("bindings-start", "", 0, 0);
    let run = start["run"].as_str().unwrap();
    assert_eq!(start["targets"][2]["previousWorkerPosition"], 1);
    p.call("bindings-send", run, 1, 0);
    p.call("bindings-send", run, 2, 0);
    let report = p.call("bindings-review", run, 0, 0);
    assert_eq!(
        report["targets"][2]["comparison"],
        "matches-prior-deployment"
    );
    let bytes = fs::read(p.0.join(FILE)).unwrap();
    let mut record: Record = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(record.version, 4);
    record.journal.targets[0].receipt = None;
    record.checksum = hash(&record.journal).unwrap();
    fs::write(p.0.join(FILE), serde_json::to_vec(&record).unwrap()).unwrap();
    p.call("bindings-send", run, 3, 26);
    fs::write(p.0.join(FILE), &bytes).unwrap();
    p.call("bindings-drift", run, 3, 26);
    assert_eq!(fs::read(p.0.join(FILE)).unwrap(), bytes);
    assert_eq!(p.sent("bindings"), 1);
    p.call("bindings-lost", run, 3, 26);
    p.call("bindings-send", run, 3, 26);
    let report = p.call("bindings-review", run, 0, 0);
    assert_eq!(report["targets"][2]["comparison"], "uncertain");
    assert_eq!(p.sent("bindings"), 2);
}

#[test]
fn sync_run_rejects_retargeted_pinned_worker_in_a_mixed_plan() {
    let mut cfg = config();
    let a = args();
    let pin = destination::worker_identity::digest(&a[13], &a[14], &a[15]).unwrap();
    let unbound = Scope::new(&cfg, &a).unwrap().binding;
    cfg["devkeyWorkerIdentities"] = json!({"demo-worker":pin});
    let bound = Scope::new(&cfg, &a).unwrap().binding;
    assert_ne!(bound, unbound);
    for index in [14, 15] {
        let mut other = a.clone();
        other[index] = "c".repeat(32);
        assert!(Scope::new(&cfg, &other).is_err());
    }
}
