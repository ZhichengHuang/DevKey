use super::*;

pub(super) const FILE: &str = ".devkey-rotation.json";

pub(super) fn step(mode: &str, run: &str) -> Result<Value> {
    let args = match mode {
        "rotate-begin" => vec!["start"],
        "rotate-begin-manual" => vec!["--manual", "start"],
        "rotate-saved-manual" => vec!["--manual", "record", run, "saved"],
        "rotate-saved" => vec!["record", run, "saved"],
        "rotate-rolled" => vec!["record", run, "rolled-and-saved"],
        "rotate-tested" => vec!["record", run, "tested"],
        "rotate-retired" => vec!["record", run, "retired"],
        "rotate-archive" => vec!["archive", run],
        _ => bail!(STOP),
    };
    destination::rotation(
        "dev",
        "KEY_NAME",
        &args.into_iter().map(str::to_owned).collect::<Vec<_>>(),
    )?;
    Ok(json!({}))
}

pub(super) fn id() -> String {
    let data: Value = serde_json::from_slice(&fs::read(FILE).unwrap()).unwrap();
    data["journal"]["run"].as_str().unwrap().to_owned()
}

impl Project {
    fn rotation(&self) -> Value {
        serde_json::from_slice(&fs::read(self.0.join(FILE)).unwrap()).unwrap()
    }
    fn begin(&self, config: &Value, manual: bool) -> String {
        fs::write(self.0.join(CONFIG), serde_json::to_vec(config).unwrap()).unwrap();
        self.call(
            if manual {
                "rotate-begin-manual"
            } else {
                "rotate-begin"
            },
            "",
            0,
            0,
        );
        self.rotation()["journal"]["run"]
            .as_str()
            .unwrap()
            .to_owned()
    }
    fn saved(&self) -> String {
        let rid = self.begin(&configured(), false);
        self.call("rotate-saved", &rid, 0, 0);
        rid
    }
    fn linked(&self, rid: &str) -> String {
        let r = self.call("start-linked", rid, 0, 0);
        assert_eq!(r["linkedRotation"], rid);
        r["run"].as_str().unwrap().to_owned()
    }
}

fn configured() -> Value {
    let mut cfg = config();
    cfg["rotation"] = json!({"KEY_NAME":{"rotator":"manual"}});
    cfg
}

#[test]
fn sync_run_rotation_checks_all_mappings_modes_and_saved_progress() {
    let p = Project::new();
    let rid = p.begin(&configured(), false);
    p.call("start-linked", &rid, 0, 26);
    p.call("rotate-saved", &rid, 0, 0);
    p.call("start-linked", &devkey::random(), 0, 26);
    p.call("start-manual", &rid, 0, 26);
    assert!(!p.0.join(super::FILE).exists());
    for extra in ["alias", "destination", "cloudflare"] {
        let p = Project::new();
        let mut c = configured();
        match extra {
            "alias" => c["targets"]["github"]["owner/repository"]["ANOTHER"] = json!("KEY_NAME"),
            "destination" => c["targets"]["cloudflare"]["another"] = json!(["KEY_NAME"]),
            _ => c["rotation"]["KEY_NAME"]["rotator"] = json!("cloudflare"),
        }
        let rid = p.begin(&c, false);
        p.call(
            if extra == "cloudflare" {
                "rotate-rolled"
            } else {
                "rotate-saved"
            },
            &rid,
            0,
            0,
        );
        p.call("start-linked", &rid, 0, 26);
        assert!(!p.0.join(super::FILE).exists());
    }
    let p = Project::new();
    let rid = p.begin(&config(), true);
    p.call("rotate-saved-manual", &rid, 0, 0);
    p.call("start-linked", &rid, 0, 26);
    let s = p.call("start-manual", &rid, 0, 0);
    assert_eq!(s["linkedRotation"], rid);
}

#[test]
fn sync_run_rotation_requires_current_receipts_and_only_advances_targets() {
    let p = Project::new();
    let rid = p.saved();
    let run = p.linked(&rid);
    let saved = p.rotation();
    p.call("record-blocked", &run, 0, 26);
    p.call("send", &run, 1, 0);
    p.call("record-blocked", &run, 0, 26);
    p.call("send", &run, 2, 0);
    p.call("record-wrong", &run, 0, 26);
    p.call("rotate-tested", &rid, 0, 26);
    let history = fs::read(p.0.join(super::FILE)).unwrap();
    assert_eq!(p.call("review", &run, 0, 0)["attentionRequired"], false);
    for mode in ["record-version", "record-offline", "record-updated"] {
        let check = p.call(mode, &run, 0, 0);
        assert_eq!(check["rotationRecorded"], false);
        assert_eq!(check["attentionRequired"], true);
        assert_eq!(p.rotation(), saved);
    }
    let ok = p.call("record-ok", &run, 0, 0);
    assert_eq!(ok["rotationRecorded"], true);
    assert_eq!(ok["valuesVerified"], false);
    assert_eq!(ok["submitted"], false);
    let progress = p.rotation();
    assert_eq!(progress["version"], 2);
    assert_eq!(
        progress["journal"]["steps"],
        json!(["saved", "target-1", "target-2"])
    );
    assert_eq!(progress["journal"]["reviewed_sync"], run);
    assert_eq!(fs::read(p.0.join(super::FILE)).unwrap(), history);
    for text in [
        OLD,
        ID,
        "owner/repository",
        "demo-worker",
        "GH_ALIAS",
        "CF_ALIAS",
        "KEY_NAME",
    ] {
        assert!(!progress.to_string().contains(text));
    }
    assert_eq!((p.sent("github"), p.sent("cloudflare")), (1, 1));
    p.call("record-blocked", &run, 0, 26);
    p.call("rotate-retired", &rid, 0, 26);
    p.call("rotate-archive", &rid, 0, 26);
    p.call("archive", &run, 0, 0);
    p.call("rotate-tested", &rid, 0, 0);
    p.call("rotate-retired", &rid, 0, 0);
    p.call("rotate-archive", &rid, 0, 0);
    assert!(p.0.join(format!(".devkey-rotation-{rid}.json")).exists());
}

#[test]
fn sync_run_rotation_rejects_older_unlinked_archived_and_uncertain_sync() {
    for case in ["unlinked", "archived", "lost"] {
        let p = Project::new();
        let rid = p.saved();
        let saved = p.rotation();
        let run = if case == "unlinked" {
            p.start()
        } else {
            p.linked(&rid)
        };
        p.call("send", &run, 1, 0);
        if case == "lost" {
            p.call("lost", &run, 2, 26);
        } else {
            p.call("send", &run, 2, 0);
        }
        if case == "archived" {
            p.call("archive", &run, 0, 0);
        }
        p.call("record-blocked", &run, 0, 26);
        assert_eq!(p.rotation(), saved);
    }
}

#[test]
fn sync_run_rotation_rechecks_under_lock_and_records_once_across_processes() {
    let p = Project::new();
    let rid = p.saved();
    let run = p.linked(&rid);
    let saved = p.rotation();
    p.call("send-swap", &run, 1, 26);
    assert_eq!(p.sent("github"), 0);
    fs::rename(p.0.join("rot-away"), p.0.join(FILE)).unwrap();
    p.call("send", &run, 1, 0);
    p.call("send", &run, 2, 0);
    p.call("record-swap", &run, 0, 26);
    fs::rename(p.0.join("rot-away"), p.0.join(FILE)).unwrap();
    assert_eq!(p.rotation(), saved);
    let accepted = std::thread::scope(|s| {
        let jobs = (0..4)
            .map(|_| s.spawn(|| p.invoke("record-ok", &run, 0)))
            .collect::<Vec<_>>();
        jobs.into_iter()
            .map(|j| {
                let code = j.join().unwrap().status.code().unwrap();
                assert!(matches!(code, 0 | 26));
                usize::from(code == 0)
            })
            .sum::<usize>()
    });
    assert_eq!(accepted, 1);
    assert_eq!(p.rotation()["journal"]["reviewed_sync"], run);
    assert_eq!((p.sent("github"), p.sent("cloudflare")), (1, 1));
}

#[test]
fn sync_run_rotation_aliases_require_every_receipt_before_recording_each_destination_once() {
    for with_worker in [false, true] {
        let p = Project::new();
        let mut c = configured();
        c["targets"]["github"]["owner/repository"]["GH_SECOND"] = json!("KEY_NAME");
        if !with_worker {
            c["targets"].as_object_mut().unwrap().remove("cloudflare");
        }
        let rid = p.begin(&c, false);
        p.call("rotate-saved", &rid, 0, 0);
        let saved = p.rotation();
        let start = p.call("aliases-start-linked", &rid, 0, 0);
        let run = start["run"].as_str().unwrap();
        let n = if with_worker { 3 } else { 2 };
        assert_eq!(start["targets"].as_array().unwrap().len(), n);
        p.call("aliases-send", run, 1, 0);
        p.call("aliases-reordered", run, 2, 26);
        p.call("aliases-record-blocked", run, 0, 26);
        assert_eq!((p.sent("GH_ALIAS"), p.sent("GH_SECOND")), (1, 0));
        p.call("aliases-send", run, 2, 0);
        p.call("aliases-send", run, 2, 26);
        if with_worker {
            p.call("aliases-send", run, 3, 0);
        }
        let drift = p.call("aliases-record-alias-drift", run, 0, 0);
        assert_eq!(drift["targets"][0]["comparison"], "matches-receipt");
        assert_eq!(drift["targets"][1]["comparison"], "changed");
        assert_eq!(drift["rotationRecorded"], false);
        assert_eq!(p.rotation(), saved);
        let verdict = p.call("aliases-record-ok", run, 0, 0);
        assert_eq!(verdict["rotationRecorded"], true);
        assert_eq!(verdict["submitted"], false);
        assert_eq!(
            p.rotation()["journal"]["steps"],
            if with_worker {
                json!(["saved", "target-1", "target-2"])
            } else {
                json!(["saved", "target-1"])
            }
        );
        assert_eq!(p.rotation()["journal"]["reviewed_sync"], run);
        p.call("rotate-retired", &rid, 0, 26);
        p.call("archive", run, 0, 0);
        p.call("rotate-tested", &rid, 0, 0);
        p.call("rotate-retired", &rid, 0, 0);
        p.call("rotate-archive", &rid, 0, 0);
        assert_eq!((p.sent("GH_ALIAS"), p.sent("GH_SECOND")), (1, 1));
    }
}

#[test]
fn sync_run_rotation_aliases_lost_second_reply_stops_retry_and_later_worker() {
    let p = Project::new();
    let mut c = configured();
    c["targets"]["github"]["owner/repository"]["GH_SECOND"] = json!("KEY_NAME");
    let rid = p.begin(&c, false);
    p.call("rotate-saved", &rid, 0, 0);
    let start = p.call("aliases-start-linked", &rid, 0, 0);
    let run = start["run"].as_str().unwrap();
    p.call("aliases-send", run, 1, 0);
    p.call("aliases-lost", run, 2, 26);
    for i in 1..=3 {
        p.call("aliases-send", run, i, 26);
    }
    p.call("aliases-record-blocked", run, 0, 26);
    let report = p.call("aliases-review", run, 0, 0);
    assert_eq!(report["uncertain"], true);
    assert_eq!(report["targets"][1]["comparison"], "uncertain");
    assert_eq!(report["completed"], 1);
    assert_eq!(p.rotation()["journal"]["steps"], json!(["saved"]));
    assert_eq!(
        (
            p.sent("GH_ALIAS"),
            p.sent("GH_SECOND"),
            p.sent("cloudflare")
        ),
        (1, 1, 0)
    );
}

#[test]
fn sync_run_rotation_checks_all_worker_receipts_against_the_last_deployment() {
    let p = Project::new();
    let mut cfg = binding_config();
    cfg["rotation"] = configured()["rotation"].clone();
    let rid = p.begin(&cfg, false);
    p.call("rotate-saved", &rid, 0, 0);
    let saved = p.rotation();
    p.call("start-linked", &rid, 0, 26);
    let start = p.call("bindings-start-linked", &rid, 0, 0);
    let run = start["run"].as_str().unwrap();
    for i in 1..=3 {
        p.call("bindings-send", run, i, 0);
    }
    let receipt: Record =
        serde_json::from_slice(&fs::read(p.0.join(super::FILE)).unwrap()).unwrap();
    let entries = receipt.journal.targets;
    assert_ne!(entries[0].receipt, entries[2].receipt);
    for (mode, result) in [
        ("bindings-record-deployment-drift", "changed"),
        ("bindings-record-binding-missing", "missing"),
    ] {
        let report = p.call(mode, run, 0, 0);
        assert_eq!(report["targets"][0]["comparison"], result);
        assert_eq!(report["rotationRecorded"], false);
        assert_eq!(p.rotation(), saved);
    }
    let ok = p.call("bindings-record-ok", run, 0, 0);
    assert_eq!(ok["targets"][0]["comparison"], "matches-latest-deployment");
    assert_eq!(ok["targets"][0]["deploymentReceiptPosition"], 3);
    assert_eq!(ok["targets"][2]["comparison"], "matches-receipt");
    assert_eq!(ok["rotationRecorded"], true);
    assert_eq!(
        p.rotation()["journal"]["steps"],
        json!(["saved", "target-1", "target-2"])
    );
    p.call("archive", run, 0, 0);
    let history = p.call("bindings-review", run, 0, 0);
    assert_eq!(
        history["targets"][0]["comparison"],
        "matches-latest-deployment"
    );
    assert_eq!(p.sent("bindings"), 2);
}

#[test]
fn sync_run_single_rotation_requires_full_coverage_and_current_receipt() {
    let p = Project::new();
    let rid = p.saved();
    p.call("gh-one-start-linked", &rid, 0, 26);
    assert!(!p.0.join(super::FILE).exists());
    for (prefix, kind, excluded, drift) in [
        ("gh-one", "github", "cloudflare", "record-updated"),
        ("cf-one", "cloudflare", "github", "record-deployment-drift"),
    ] {
        let p = Project::new();
        let mut cfg = configured();
        cfg["targets"].as_object_mut().unwrap().remove(excluded);
        let rid = p.begin(&cfg, false);
        p.call("rotate-saved", &rid, 0, 0);
        let call = |step: &str, id: &str, code| p.call(&format!("{prefix}-{step}"), id, 1, code);
        let start = call("start-linked", &rid, 0);
        let run = start["run"].as_str().unwrap();
        let before = p.rotation();
        call("record-blocked", run, 26);
        call("send", run, 0);
        assert_eq!(call(drift, run, 0)["rotationRecorded"], false);
        assert_eq!(p.rotation(), before);
        assert_eq!(call("record-ok", run, 0)["rotationRecorded"], true);
        assert_eq!(
            p.rotation()["journal"]["steps"],
            json!(["saved", "target-1"])
        );
        call("record-blocked", run, 26);
        assert_eq!(p.sent(kind), 1);
    }
}
