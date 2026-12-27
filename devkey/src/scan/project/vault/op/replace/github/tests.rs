use super::super::super::tests::SERIAL;
use super::super::tests::{Fake, ID, OLD, target};
use super::*;
use std::cell::Cell;

fn project() -> Value {
    json!({"project":"demo","vault":"Demo Vault","providers":{"Test Provider":{"fields":["KEY_NAME"]}},"targets":{"github":{"owner/repository":{"ALIAS":"KEY_NAME"}}}})
}
fn args(action: &str) -> [String; 10] {
    [
        action,
        "dev",
        "owner/repository",
        "42",
        "ALIAS",
        "KEY_NAME",
        target().account,
        target().vault_id,
        ID,
        &"0".repeat(64),
    ]
    .map(str::to_owned)
}

#[derive(Default)]
struct Remote {
    present: bool,
    mode: &'static str,
    checks: Cell<usize>,
    writes: Cell<usize>,
}

impl GitHub for Remote {
    fn call(&self, args: &[&str], input: Option<&[u8]>) -> Result<Zeroizing<Vec<u8>>> {
        assert!(args.iter().all(|v| !v.contains(OLD)));
        if let Some(value) = input {
            assert!(value == OLD.as_bytes());
            assert_eq!(
                args,
                [
                    "secret",
                    "set",
                    "ALIAS",
                    "--repo",
                    "github.com/owner/repository",
                    "--app",
                    "actions"
                ]
            );
            assert_eq!(self.checks.get(), 2);
            assert_eq!(self.writes.replace(1), 0);
            if self.mode == "lost" {
                bail!(OLD)
            }
            return Ok(Zeroizing::new(Vec::new()));
        }
        assert_eq!(&args[..3], ["api", "--hostname", "github.com"]);
        let next = self.checks.get() > 0;
        let submitted = self.writes.get() > 0;
        let owner = if self.mode == "account" && next {
            18
        } else {
            17
        };
        let out = match args[3] {
            "user" => json!({"id":owner,"login":"owner","type":"User"}),
            "repos/owner/repository" => json!({"id":if self.mode=="redirect"{43}else{42},
                "owner":{"id":owner,"login":"owner"},"full_name":"owner/repository",
                "permissions":{"admin":self.mode!="read"},"private":self.mode!="public","visibility":"private",
                "fork":self.mode=="fork","archived":false,"disabled":false}),
            "repos/owner/repository/actions/secrets?per_page=100" => {
                self.checks.set(self.checks.get() + 1);
                if submitted && self.mode == "failed" {
                    bail!(OLD)
                }
                let updated = (submitted && self.mode != "stale") || (next && self.mode == "drift");
                let mut rows = vec![];
                if self.present || updated {
                    rows.push(json!({"name":"ALIAS","updated_at":if updated{"2026-01-02T00:00:00Z"}else{"2026-01-01T00:00:00Z"}}));
                }
                if self.mode == "full" || self.mode == "one-free" {
                    let count = if self.mode == "full" { 100 } else { 99 };
                    rows.extend((0..count).map(|i| json!({"name":format!("OTHER_{i}")})));
                }
                if self.mode == "duplicate" {
                    rows.push(json!({"name":"alias"}))
                }
                json!({"total_count":if self.mode=="partial"{101}else{rows.len()},"secrets":rows})
            }
            _ => panic!("unexpected route"),
        };
        Ok(Zeroizing::new(serde_json::to_vec(&out)?))
    }
}

fn run(action: &str, op: &Fake, gh: &impl GitHub, cancel: usize, drift: usize) -> Result<Value> {
    let data = project();
    let inputs = args(action);
    let r = Request::new(&data, &inputs)?;
    assert_eq!(r.sha, inputs[9]);
    let mut n = 0;
    let mut state = 0;
    execute(
        &r,
        op,
        gh,
        batch::Tracking::Unrecorded,
        || {
            state += 1;
            state != drift
        },
        |msg| {
            n += 1;
            assert!(
                msg.contains("owner/repository") && msg.contains("ALIAS") && !msg.contains(OLD)
            );
            let answer = match n {
                _ if n == cancel => String::new(),
                1 => "REVIEW dddddd 7".into(),
                2 => format!("{} owner/repository 42 ALIAS", action.to_ascii_uppercase()),
                _ => panic!("unexpected prompt"),
            };
            Ok(Zeroizing::new(answer.into_bytes()))
        },
    )
}

#[test]
fn github_sync_requires_bound_repository_mapping_and_pinned_binary() {
    let mut config = project();
    for (i, v) in [
        (0, "set"),
        (2, "owner/other"),
        (3, "0"),
        (3, "042"),
        (4, "alias"),
        (4, "GITHUB_A"),
        (5, "ALIAS"),
        (6, "bad"),
        (7, "bad"),
        (8, "bad"),
        (9, "bad"),
    ] {
        let mut a = args("check");
        a[i] = v.to_owned();
        assert!(Request::new(&config, &a).is_err(), "{i}");
    }
    config["targets"]["github"]["owner/repository"]["ALIAS"] =
        json!("op://Demo Vault/Test Provider/demo-dev/KEY_NAME");
    assert!(Request::new(&config, &args("create")).is_ok());
    assert!(
        Request::new(&config, &{
            let mut a = args("check");
            a[1] = "prod".into();
            a
        })
        .is_err()
    );
    assert!(pinned(Path::new("/bin/sh"), &"0".repeat(64)).is_err());
}

#[test]
fn github_sync_checks_metadata_and_requires_two_confirmations_for_a_single_write() {
    let _lease = SERIAL.lock().unwrap();
    for present in [false, true] {
        let gh = Remote {
            present,
            ..Default::default()
        };
        let op = Fake::default();
        let result = run("check", &op, &gh, 1, 0).unwrap();
        assert_eq!(result["exists"], present);
        assert_eq!((op.reads.get(), gh.writes.get()), (0, 0));
        let gh = Remote {
            present,
            ..Default::default()
        };
        let result = run(if present { "replace" } else { "create" }, &op, &gh, 0, 0).unwrap();
        assert_eq!(result["metadataConfirmed"], true);
        assert_eq!(result["valuesVerified"], false);
        assert!(!result.to_string().contains(OLD));
        assert_eq!(
            (
                gh.checks.get(),
                gh.writes.get(),
                op.reads.get(),
                op.edits.get()
            ),
            (3, 1, 2, 0)
        );
    }
}

#[test]
fn github_sync_refuses_ambiguous_state_drift_and_cancelled_prompts() {
    let _lease = SERIAL.lock().unwrap();
    for mode in [
        "public",
        "redirect",
        "read",
        "fork",
        "account",
        "partial",
        "duplicate",
        "drift",
    ] {
        let gh = Remote {
            mode,
            present: true,
            ..Default::default()
        };
        assert_eq!(
            run("replace", &Fake::default(), &gh, 0, 0)
                .unwrap_err()
                .to_string(),
            BEFORE,
            "{mode}"
        );
        assert_eq!(gh.writes.get(), 0);
    }
    let gh = Remote::default();
    for mode in [
        "archive",
        "duplicate",
        "user",
        "version",
        "stale",
        "malformed",
    ] {
        let op = Fake {
            mode,
            ..Default::default()
        };
        assert_eq!(
            run("create", &op, &gh, 0, 0).unwrap_err().to_string(),
            BEFORE
        );
    }
    for (action, cancel, drift, reads) in [
        ("create", 1, 0, 0),
        ("create", 2, 0, 1),
        ("create", 0, 5, 2),
        ("replace", 0, 0, 0),
    ] {
        let op = Fake::default();
        assert!(run(action, &op, &gh, cancel, drift).is_err());
        assert_eq!(op.reads.get(), reads);
    }
    assert_eq!(gh.writes.get(), 0);
    let gh = Remote {
        present: true,
        ..Default::default()
    };
    assert!(run("create", &Fake::default(), &gh, 0, 0).is_err());
    assert_eq!(gh.writes.get(), 0);
}

#[test]
fn github_sync_lost_reply_or_stale_metadata_is_never_retried() {
    let _lease = SERIAL.lock().unwrap();
    for mode in ["lost", "failed", "stale"] {
        let gh = Remote {
            mode,
            present: true,
            ..Default::default()
        };
        assert_eq!(
            run("replace", &Fake::default(), &gh, 0, 0)
                .unwrap_err()
                .to_string(),
            AFTER
        );
        assert_eq!(gh.writes.get(), 1);
    }
}

#[test]
#[ignore = "requires checks/github-sync.py isolated TLS server and gh"]
fn github_sync_isolated_cli() -> Result<()> {
    let home = PathBuf::from(std::env::var("DEVKEY_TEST_GH_ROOT")?);
    let sha = std::env::var("DEVKEY_TEST_GH_SHA")?;
    let gh = Gh {
        binary: PathBuf::from(std::env::var("DEVKEY_TEST_GH_BINARY")?),
        fixture: Some((
            std::env::var("DEVKEY_TEST_GH_HOST")?,
            home.join("fixture.crt"),
        )),
        home,
        sha: &sha,
    };
    let result = run("create", &Fake::default(), &gh, 0, 0)?;
    assert_eq!(result["metadataConfirmed"], true);
    assert_eq!(result["valuesVerified"], false);
    Ok(())
}

#[test]
fn sync_run_github_metadata_review_checks_owner_timestamp_and_inventory_without_writing() {
    let cfg = project();
    let inputs = args("replace");
    let req = Request::new(&cfg, &inputs).unwrap();
    for mode in ["stable", "account", "drift", "partial", "public"] {
        let gh = Remote {
            present: true,
            mode,
            ..Default::default()
        };
        let dest = Actions(&req, &gh);
        let before = batch::observe(&dest);
        if matches!(mode, "partial" | "public") {
            assert!(before.is_none());
        } else {
            let after = batch::observe(&dest).unwrap();
            assert_eq!(before.unwrap() == after, mode == "stable");
        }
        assert_eq!(gh.writes.get(), 0);
    }
}

#[test]
fn sync_run_aliases_reserve_enough_capacity_without_invalidating_prior_receipts() {
    use sync::Destination;
    let cfg = project();
    let inputs = args("create");
    let mut req = Request::new(&cfg, &inputs).unwrap();
    let gh = Remote::default();
    let mut state = observe(&gh, &req).unwrap();
    state.count = 99;
    assert!(Actions(&req, &gh).has_capacity(&state));
    req.pending_creates = 2;
    let dest = Actions(&req, &gh);
    assert!(!dest.has_capacity(&state));
    state.count = 98;
    assert!(dest.has_capacity(&state));
    let receipt = dest.fingerprint(&state).unwrap();
    state.count = 100;
    assert!(!dest.has_capacity(&state));
    assert_eq!(dest.fingerprint(&state).unwrap(), receipt);
    assert_eq!(gh.writes.get(), 0);
}

#[test]
fn sync_run_aliases_stop_before_prompts_when_the_list_cannot_fit_all_names() {
    let _lease = SERIAL.lock().unwrap();
    let cfg = project();
    let inputs = args("create");
    let mut r = Request::new(&cfg, &inputs).unwrap();
    let op = Fake::default();
    for (mode, slots) in [("full", 1), ("one-free", 2)] {
        let gh = Remote {
            mode,
            ..Default::default()
        };
        r.pending_creates = slots;
        assert!(
            batch::visit(
                &Actions(&r, &gh),
                r.action,
                (&r.target, r.item_id),
                &cfg,
                &op,
                None,
                |_| panic!("unexpected prompt")
            )
            .is_err()
        );
        assert!(
            execute(
                &r,
                &op,
                &gh,
                batch::Tracking::Unrecorded,
                || true,
                |_| panic!("unexpected prompt")
            )
            .is_err()
        );
        assert_eq!((op.reads.get(), gh.writes.get()), (0, 0));
    }
}

#[test]
fn github_source_rejects_other_environments_before_accessing_any_client() {
    let mut config = project();
    config["devkeyGitHubSources"] = json!({"owner/repository":"dev"});
    for action in ["check", "create", "replace"] {
        let mut a = args(action);
        assert!(Request::new(&config, &a).is_ok());
        a[1] = "prod".into();
        assert!(Request::new(&config, &a).is_err());
    }
}
