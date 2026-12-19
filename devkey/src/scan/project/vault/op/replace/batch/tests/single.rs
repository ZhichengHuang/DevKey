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
