//! An operator utility, never part of the public Worker or Codex toolset.
mod account;
mod approvals;
mod batch;
mod devices;
mod https;
mod inspection;
mod operation;
mod roster;
mod site_link;
use devkey_site::site::{Accounts, verify_accounts};
use operation::{Action, Id, Status};
use serde_json::Value;
use std::{
    env,
    ffi::OsString,
    io::{self, BufRead, IsTerminal, Read, Write},
    process::{Command, ExitCode, Stdio},
};

type Result<T> = std::result::Result<T, &'static str>;
const USAGE: &str = "Usage: devkey-accounts site-link [--qr] PLAN_ARGS | status|approve|cancel|logout-all|disable --local|--remote ZONE PLAN --accounts WORKER DATABASE D1_UUID LIMIT_NAMESPACE [other devkey-site options]. Supply one public account ID on stdin. Or: devkey-accounts check-account --local|--remote --expect-enabled|--expect-disabled PLAN_ARGS | review-devices|review-text-access --local|--remote PLAN_ARGS < LIST | revoke-device|disable-text-access --local|--remote --reviewed SHA256 PLAN_ARGS | plan-approve-list|plan-cancel-list --local|--remote --list FILE PLAN_ARGS | approve-list|cancel-list --local|--remote --reviewed TIME.SHA256 --list FILE PLAN_ARGS | review-approvals --local|--remote PLAN_ARGS < LIST | cancel --local|--remote --reviewed SHA256 PLAN_ARGS | check-https --remote [--all-routes] PLAN_ARGS | check-history --local|--remote --catalog|--paid PLAN_ARGS | check-site --local|--remote [--roster-stdin] PLAN_ARGS | check-restore --local|--remote [--roster-stdin] --expect-accounts N --expect-disabled D --expect-sessions S PLAN_ARGS.";
const FAILED: &str = "Could not verify D1 result. Check Wrangler, migration 0004 and access. Check status before retrying any change.";
const UNCERTAIN: &str =
    "Change unconfirmed. Check status on the same database before taking further action.";

fn wrangler() -> Command {
    let mut cmd = Command::new("wrangler");
    cmd.env("WRANGLER_SEND_METRICS", "false")
        .env("WRANGLER_HIDE_BANNER", "true")
        .stdin(Stdio::null());
    cmd
}

// An explicit config and the DB binding resolve to the verified UUID.
// No shell or caller-provided SQL. Never echo Wrangler output or diagnostics.
fn execute(target: &Accounts, remote: bool, sql: &str) -> Result<Value> {
    row(&query(target, remote, sql)?)
}

fn query(target: &Accounts, remote: bool, sql: &str) -> Result<Vec<u8>> {
    let output = wrangler()
        .args([
            "d1",
            "execute",
            "DB",
            if remote { "--remote" } else { "--local" },
            "--config",
        ])
        .arg(&target.config)
        .args(["--json", "--command", sql])
        .output()
        .map_err(|_| FAILED)?;
    if !output.status.success() {
        return Err(FAILED);
    }
    Ok(output.stdout)
}

fn results(data: &[u8]) -> Result<Vec<Value>> {
    let mut result: Value = serde_json::from_slice(data).map_err(|_| FAILED)?;
    let [only] = result.as_array_mut().ok_or(FAILED)?.as_mut_slice() else {
        return Err(FAILED);
    };
    if only["success"] != true {
        return Err(FAILED);
    }
    let rows = only
        .get_mut("results")
        .and_then(Value::as_array_mut)
        .ok_or(FAILED)?;
    Ok(std::mem::take(rows))
}

fn row(data: &[u8]) -> Result<Value> {
    let [one]: [Value; 1] = results(data)?.try_into().map_err(|_| FAILED)?;
    Ok(one)
}

// Wrangler local D1 omits meta.changes. Count only the constant receipts
// returned by this specific statement, never session identifiers or hashes.
fn logout_receipt(data: &[u8]) -> Result<Value> {
    let rows = results(data)?;
    let revoked = serde_json::json!({"result":1});
    if rows.is_empty() || rows.iter().any(|row| row != &revoked) {
        return Err(FAILED);
    }
    Ok(serde_json::json!({"result":rows.len()}))
}

fn confirm(action: Action, id: &Id, target: &Accounts, before: &Status) -> Result<()> {
    eprintln!(
        "REMOTE · {} · {} · {}\nAccount {}\n{}",
        target.host,
        target.database,
        target.uuid,
        id.as_str(),
        action.effect()
    );
    if action == Action::Disable {
        eprintln!(
            "{}\nAll sessions, including new logins, will be revoked. Client registrations remain.",
            before.account_summary()?
        );
    }
    if action == Action::LogoutAll {
        eprintln!(
            "Active sessions at preflight: {}. Count must still match, individual sessions may change.",
            before.active()
        );
    }
    challenge(action.name())
}

fn challenge(action: &str) -> Result<()> {
    // An account ID may come from a pasted multi-line message. The next
    // line cannot serve as an unattended, predictable confirmation.
    let mut bytes = [0_u8; 4];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut bytes))
        .map_err(|_| "No confirmation code available. Cancelled.")?;
    let response = format!("{} {:08x}", action, u32::from_ne_bytes(bytes));
    eprint!("Type {response} to continue > ");
    io::stderr().flush().map_err(|_| "Cancelled.")?;
    let mut typed = String::new();
    io::stdin()
        .lock()
        .take(64)
        .read_line(&mut typed)
        .map_err(|_| "Cancelled.")?;
    if typed != format!("{response}\n") {
        return Err("Cancelled.");
    }
    Ok(())
}

fn review_pin(pin: &OsString) -> Result<&str> {
    pin.to_str()
        .filter(|v| {
            v.len() == 64
                && v.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        .ok_or(USAGE)
}

fn check_version() -> Result<()> {
    let version = wrangler()
        .arg("--version")
        .output()
        .map_err(|_| "Install Wrangler 4.173.1 on PATH.")?;
    if !version.status.success() || version.stdout.trim_ascii() != b"4.173.1" {
        return Err("Expected Wrangler 4.173.1 on PATH.");
    }
    Ok(())
}

fn show_target(remote: bool, target: &Accounts) {
    eprintln!(
        "{} · {} · {} · {}",
        if remote { "REMOTE" } else { "LOCAL" },
        target.host,
        target.database,
        target.uuid
    );
}

fn run(args: &[OsString]) -> Result<()> {
    if let [action, plan @ ..] = args
        && action == "site-link"
    {
        return site_link::show(plan);
    }
    let [action, mode, plan @ ..] = args else {
        return Err(USAGE);
    };
    let name = action.to_str().ok_or(USAGE)?;
    let remote = match mode.to_str() {
        Some("--remote") => true,
        Some("--local") => false,
        _ => return Err(USAGE),
    };
    if name == "check-https" {
        if !remote {
            return Err(USAGE);
        }
        let (routes, plan) = match plan {
            [flag, rest @ ..] if flag == "--all-routes" => (https::Routes::All, rest),
            _ => (https::Routes::Basic, plan),
        };
        let target = verify_accounts(plan)?;
        https::check(&target.host, routes, || {
            if verify_accounts(plan)? != target {
                return Err("Deployment plan changed.");
            }
            Ok(())
        })?;
        println!(
            "check-https verified. host={} login=400 sessions=403 cache=no-store{}",
            target.host,
            match routes {
                https::Routes::Basic => "",
                https::Routes::All => " account-routes=8",
            }
        );
        return Ok(());
    }
    if matches!(
        name,
        "review-devices" | "revoke-device" | "review-text-access" | "disable-text-access"
    ) {
        return devices::run(remote, name, plan);
    }
    if matches!(
        name,
        "plan-approve-list" | "plan-cancel-list" | "approve-list" | "cancel-list"
    ) {
        return batch::run(name, remote, plan);
    }
    if name == "review-approvals" {
        if io::stdin().is_terminal() {
            return Err("Redirect a private approvals list on stdin.");
        }
        let target = verify_accounts(plan)?;
        let list = approvals::List::read(&target, io::stdin().lock())?;
        show_target(remote, &target);
        check_version()?;
        if verify_accounts(plan)? != target {
            return Err("Deployment plan changed.");
        }
        let row = execute(&target, remote, &approvals::List::query())?;
        if verify_accounts(plan)? != target {
            return Err("Deployment plan changed.");
        }
        let (report, complete) = list.review(&target, remote, &row)?;
        println!("{report}");
        if !complete {
            return Err(
                "Unlisted registration approvals. Reconcile the independent list before proceeding.",
            );
        }
        return Ok(());
    }
    if name == "check-history" {
        use inspection::HistoryTable;
        let (table, plan) = match plan {
            [flag, rest @ ..] if flag == "--catalog" => (HistoryTable::Catalog, rest),
            [flag, rest @ ..] if flag == "--paid" => (HistoryTable::Paid, rest),
            _ => return Err(USAGE),
        };
        let target = verify_accounts(plan)?;
        show_target(remote, &target);
        check_version()?;
        if verify_accounts(plan)? != target {
            return Err("Deployment plan changed.");
        }
        let report = execute(&target, remote, &table.backlog())?;
        if verify_accounts(plan)? != target {
            return Err("Deployment plan changed.");
        }
        println!("{}", table.report(&report)?);
        return Ok(());
    }
    if matches!(name, "check-site" | "check-restore") {
        let (exact, plan) = match plan {
            [flag, rest @ ..] if flag == "--roster-stdin" => (true, rest),
            _ => (false, plan),
        };
        let (inspection, plan) = inspection::Inspection::parse(name, plan)?;
        let target = verify_accounts(plan)?;
        inspection.plan(target.approved)?;
        let roster = if exact {
            if io::stdin().is_terminal() {
                return Err(
                    "Redirect a private UTF-8 roster file on stdin. Do not paste it into the terminal.",
                );
            }
            Some(roster::Roster::read(&target.host, io::stdin().lock())?)
        } else {
            None
        };
        show_target(remote, &target);
        check_version()?;
        if verify_accounts(plan)? != target {
            return Err("Deployment plan changed.");
        }
        let sql = roster
            .as_ref()
            .map_or_else(inspection::query, roster::Roster::query);
        let report = execute(&target, remote, &sql)?;
        if verify_accounts(plan)? != target {
            return Err("Deployment plan changed.");
        }
        let summary = inspection.verify(&report)?;
        if let Some(expected) = roster {
            expected.verify(&report)?;
            println!("{summary} roster=verified");
        } else {
            println!("{summary}");
        }
        return Ok(());
    }
    let (action, expected, plan) = if name == "check-account" {
        let (expected, plan) = account::Expected::parse(plan)?;
        (Action::Status, Some(expected), plan)
    } else {
        (Action::parse(name)?, None, plan)
    };
    let (reviewed, plan) = match plan {
        [flag, pin, rest @ ..] if flag == "--reviewed" && action == Action::Cancel => {
            let pin = review_pin(pin)?;
            (Some(pin), rest)
        }
        _ => (None, plan),
    };
    let interactive = io::stdin().is_terminal();
    if remote && action != Action::Status && !(interactive && io::stderr().is_terminal()) {
        return Err("Remote changes require an interactive terminal for confirmation.");
    }
    let target = verify_accounts(plan)?;
    if action == Action::Approve && !target.approved {
        return Err("Approval requires a verified --registration approved plan.");
    }
    show_target(remote, &target);
    if interactive {
        eprint!("Public account ID > ");
    }
    let id = Id::read(io::stdin().lock(), interactive)?;
    check_version()?;
    let check = || {
        if verify_accounts(plan)? != target {
            return Err("Deployment plan changed.");
        }
        Ok(())
    };
    let read = |sql: &str| -> Result<Value> {
        check()?;
        let result = execute(&target, remote, sql)?;
        check()?;
        Ok(result)
    };
    if let Some(expected) = expected {
        let row = read(&account::query(&id))?;
        println!("{}", expected.verify(&target.host, &id, &row)?);
        return Ok(());
    }
    let status = |after: bool| match action {
        Action::Disable | Action::LogoutAll => {
            let expected = if after && action == Action::Disable {
                account::Expected::Disabled
            } else {
                account::Expected::Enabled
            };
            expected.checked(&target.host, &id, &read(&account::query(&id))?)
        }
        _ => Status::parse(&read(&id.status_sql())?),
    };
    let before = status(false)?;
    if action == Action::Status {
        println!("{}", before.describe());
        return Ok(());
    }
    if let Some(pin) = reviewed {
        before.verify_review(&target, remote, &id, pin)?;
    }
    let sql = action.sql(&id, &before)?;
    if remote {
        confirm(action, &id, &target, &before)?;
    }
    check()?;
    let data = query(&target, remote, &sql).map_err(|_| UNCERTAIN)?;
    let receipt = if action == Action::LogoutAll {
        logout_receipt(&data)
    } else {
        row(&data)
    }
    .map_err(|_| UNCERTAIN)?;
    let after = status(true).map_err(|_| UNCERTAIN)?;
    action.verify(&before, &receipt, &after)?;
    if action == Action::LogoutAll {
        println!(
            "logout-all verified. revoked_sessions={} {}",
            before.active(),
            after.describe()
        );
    } else if action == Action::Disable {
        println!(
            "disable verified. {}",
            after.account_summary().map_err(|_| UNCERTAIN)?
        );
    } else {
        println!("{} verified. {}", action.name(), after.describe());
    }
    Ok(())
}

fn main() -> ExitCode {
    match run(&env::args_os().skip(1).collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;
