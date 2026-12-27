use super::*;

pub(super) fn selection(kind: &str) -> Vec<String> {
    let mut a = args();
    match kind {
        "github" => a.truncate(11),
        "cloudflare" => {
            a.drain(5..11);
        }
        _ => unreachable!(),
    }
    a.insert(0, "--single".to_owned());
    a
}

#[test]
fn sync_run_single_requires_explicit_opt_in_and_exactly_one_destination() {
    let cfg = config();
    for kind in ["github", "cloudflare"] {
        let mut one = selection(kind);
        let scope = Scope::new(&cfg, &one).unwrap();
        assert_eq!(scope.entries.len(), 1);
        assert_eq!(scope.entries[0].kind, kind);
        assert!(Scope::new(&cfg, &one[1..]).is_err());
        for len in 0..one.len() {
            assert!(Scope::new(&cfg, &one[..len]).is_err());
        }
        let both = args();
        one.extend_from_slice(if kind == "github" {
            &both[11..]
        } else {
            &both[5..11]
        });
        assert!(Scope::new(&cfg, &one).is_err());
        assert!(Scope::new(&cfg, &one[1..]).is_ok());
    }
}

#[test]
fn sync_run_single_archives_and_reviews_both_destinations_without_replay() {
    let p = Project::new();
    for (prefix, other, kind) in [("gh", "cf", "github"), ("cf", "gh", "cloudflare")] {
        let call =
            |step: &str, run: &str, code| p.call(&format!("{prefix}-one-{step}"), run, 1, code);
        let start = call("start", "", 0);
        let run = start["run"].as_str().unwrap();
        assert_eq!(start["next"], 1);
        assert_eq!(start["targets"][0]["target"], kind);
        p.call("send", run, 1, 26);
        p.call(&format!("{other}-one-send"), run, 1, 26);
        p.call(&format!("{prefix}-one-send"), run, 2, 26);
        call("cancel", run, 26);
        call("drift", run, 26);
        assert_eq!(p.sent(kind), 0);
        let sent = call("send", run, 0);
        assert_eq!(sent["complete"], true);
        assert!(sent["next"].is_null());
        call("send", run, 26);
        p.call("archive", run, 0, 0);
        let review = call("review", run, 0);
        assert_eq!(review["archived"], true);
        assert_eq!(review["targets"][0]["comparison"], "matches-receipt");
        assert_eq!(review["attentionRequired"], false);
        assert_eq!(review["valuesVerified"], false);
        assert_eq!(call("review-version", run, 0)["attentionRequired"], true);
        let history = call("history-scope", run, 0);
        assert_eq!(history["scopeMatches"], 1);
        let row = history["runs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["matchesScope"] == true)
            .unwrap();
        assert_eq!(row["run"], run);
        assert_eq!(row["recordedReceipts"], 1);
        assert_eq!(p.sent(kind), 1);
    }
    assert_eq!(p.call("history", "", 0, 0)["completed"], 2);
}

#[test]
fn sync_run_single_lost_and_interrupted_submissions_stay_uncertain() {
    for (mode, code, sent) in [
        ("crash-before", 27, 0),
        ("crash-after", 28, 1),
        ("lost", 26, 1),
    ] {
        let p = Project::new();
        let start = p.call("cf-one-start", "", 0, 0);
        let run = start["run"].as_str().unwrap();
        p.call(&format!("cf-one-{mode}"), run, 1, code);
        p.call("cf-one-send", run, 1, 26);
        p.call("single", run, 1, 26);
        p.call("gh-one-start", "", 0, 26);
        p.call("archive", run, 0, 26);
        assert_eq!(p.call("status", run, 0, 0)["uncertain"], true);
        let review = p.call("cf-one-review", run, 0, 0);
        assert_eq!(review["targets"][0]["comparison"], "uncertain");
        assert_eq!(review["attentionRequired"], true);
        p.call("abandon", run, 0, 0);
        let h = p.call("gh-one-history-scope", "", 0, 0);
        assert_eq!(h["scopeMatches"], 0);
        assert_eq!(h["uncertain"], 1);
        assert_eq!(h["abandoned"], 1);
        assert_eq!(p.sent("cloudflare"), sent);
    }
}

#[test]
fn sync_run_single_rejects_legacy_versions_and_incomplete_receipts() {
    let p = Project::new();
    let start = p.call("gh-one-start", "", 0, 0);
    let run = start["run"].as_str().unwrap();
    let path = p.0.join(FILE);
    let get = || serde_json::from_slice::<Record>(&fs::read(&path).unwrap()).unwrap();
    let mut r = get();
    assert_eq!(r.version, 5);
    for v in 1..5 {
        r.version = v;
        fs::write(&path, serde_json::to_vec(&r).unwrap()).unwrap();
        p.call("gh-one-send", run, 1, 26);
    }
    r.version = 5;
    fs::write(&path, serde_json::to_vec(&r).unwrap()).unwrap();
    p.call("gh-one-send", run, 1, 0);
    let mut done = get();
    assert_eq!(done.version, 5);
    done.journal.targets[0].receipt = None;
    done.checksum = hash(&done.journal).unwrap();
    fs::write(&path, serde_json::to_vec(&done).unwrap()).unwrap();
    p.call("history", "", 0, 26);
    p.call("archive", run, 0, 26);
    assert_eq!(p.sent("github"), 1);
}

pub(super) fn direct(scope: &Scope, op: &Fake, mode: &str) -> Result<Value> {
    let [entry] = scope.entries.as_slice() else {
        panic!("one target only")
    };
    let mut raw = vec!["--record".to_owned()];
    raw.extend(entry.args.clone());
    let (inputs, tracking) = Tracking::parse(scope.config, entry.kind, &raw)?;
    let mut prompts = 0;
    sync::execute(
        &FakeSite {
            slot: None,
            kind: entry.kind,
            mode,
        },
        &inputs[0],
        (&scope.target, scope.item_id),
        op,
        tracking,
        || scope.unchanged(),
        |message| {
            prompts += 1;
            assert!(message.contains("record private sync run") && message.contains(entry.kind));
            assert!(!message.contains(OLD));
            let answer = match prompts {
                1 if mode == "cancel-read" => String::new(),
                1 => "REVIEW dddddd 7".to_string(),
                2 if mode == "cancel-send" => String::new(),
                2 => {
                    if mode == "occupied" {
                        fs::write(FILE, b"do not overwrite")?;
                    }
                    format!("{} {}", entry.args[0], entry.kind)
                }
                _ => panic!("unexpected prompt"),
            };
            Ok(Zeroizing::new(answer.into_bytes()))
        },
    )
}

#[test]
fn sync_run_direct_record_round_trips_arguments_and_rejects_checks() {
    let cfg = config();
    for kind in ["github", "cloudflare"] {
        let params = selection(kind);
        let scope = Scope::new(&cfg, &params).unwrap();
        let inputs = &scope.entries[0].args;
        let (plain, tracking) = Tracking::parse(&cfg, kind, inputs).unwrap();
        assert!(matches!(tracking, Tracking::Unrecorded));
        assert_eq!(plain, inputs);
        let mut recorded = vec!["--record".to_string()];
        recorded.extend(inputs.clone());
        let (actual, tracking) = Tracking::parse(&cfg, kind, &recorded).unwrap();
        assert_eq!(actual, inputs);
        assert!(matches!(tracking, Tracking::Record(_)));
        let other = if kind == "github" {
            "cloudflare"
        } else {
            "github"
        };
        assert!(Tracking::parse(&cfg, other, &recorded).is_err());
        for len in 1..recorded.len() {
            assert!(Tracking::parse(&cfg, kind, &recorded[..len]).is_err());
        }
        for action in ["check", "--record", "delete"] {
            recorded[1] = action.into();
            assert!(Tracking::parse(&cfg, kind, &recorded).is_err());
        }
        recorded[1] = inputs[0].clone();
        recorded.push("surplus".into());
        assert!(Tracking::parse(&cfg, kind, &recorded).is_err());
    }
}

#[test]
fn sync_run_direct_record_is_private_reviewable_and_blocks_repeat_sends() {
    let p = Project::new();
    for (prefix, kind) in [("gh", "github"), ("cf", "cloudflare")] {
        let invoke =
            |step: &str, run: &str, code| p.call(&format!("{prefix}-one-{step}"), run, 1, code);
        for mode in ["direct-cancel-read", "direct-cancel-send"] {
            invoke(mode, "", 26);
            assert!(!p.0.join(FILE).exists());
            assert_eq!(p.sent(kind), 0);
        }
        let sent = invoke("direct-send", "", 0);
        let run = sent["run"].as_str().unwrap();
        assert_eq!(sent["complete"], true);
        assert_eq!(sent["uncertain"], false);
        assert_eq!(sent["valuesVerified"], false);
        assert_eq!(sent["targets"][0]["target"], kind);
        assert_eq!(sent["targets"][0]["state"], "metadata-confirmed");
        let path = p.0.join(FILE);
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        let json = fs::read_to_string(&path).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&json).unwrap()["version"], 5);
        for private in [
            OLD,
            ID,
            "KEY_NAME",
            "owner/repository",
            "demo-worker",
            "GH_ALIAS",
            "CF_ALIAS",
            target().account,
            target().vault_id,
        ] {
            assert!(!json.contains(private));
        }
        invoke("direct-send", "", 26);
        invoke("send", run, 26);
        assert_eq!(p.sent(kind), 1);
        assert_eq!(invoke("history-scope", run, 0)["scopeMatches"], 1);
        p.call("archive", run, 0, 0);
        let review = invoke("review", run, 0);
        assert_eq!(review["archived"], true);
        assert_eq!(review["targets"][0]["comparison"], "matches-receipt");
        assert_eq!(review["attentionRequired"], false);
        assert_eq!(invoke("history-scope", run, 0)["scopeMatches"], 1);
    }
    assert_eq!(p.call("history", "", 0, 0)["completed"], 2);
}

#[test]
fn sync_run_direct_uncertainty_survives_crashes_and_conflicts_stop_before_submit() {
    for (prefix, kind) in [("gh", "github"), ("cf", "cloudflare")] {
        for (mode, code, count) in [
            ("crash-before", 27, 0),
            ("crash-after", 28, 1),
            ("lost", 26, 1),
            ("occupied", 26, 0),
        ] {
            let p = Project::new();
            p.call(&format!("{prefix}-one-direct-{mode}"), "", 1, code);
            assert_eq!(p.sent(kind), count);
            if mode == "occupied" {
                assert_eq!(fs::read(p.0.join(FILE)).unwrap(), b"do not overwrite");
                continue;
            }
            let history = p.call(&format!("{prefix}-one-history-scope"), "", 1, 0);
            assert_eq!(history["scopeMatches"], 1);
            assert_eq!(history["uncertain"], 1);
            let row = &history["runs"][0];
            assert_eq!(row["recordedReceipts"], 0);
            assert!(row["next"].is_null());
            let run = row["run"].as_str().unwrap();
            p.call(&format!("{prefix}-one-send"), run, 1, 26);
            p.call(&format!("{prefix}-one-direct-send"), "", 1, 26);
            p.call("archive", run, 0, 26);
            p.call("abandon", run, 0, 0);
            assert_eq!(p.sent(kind), count);
            assert_eq!(p.call("history", "", 0, 0)["uncertain"], 1);
        }
    }
}
