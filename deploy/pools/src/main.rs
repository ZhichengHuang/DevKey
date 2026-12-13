mod registry;
use devkey_pools::{MAX_INPUT, Pinned, inspect};
use sha2::{Digest, Sha256};
use std::{
    env,
    io::{self, Read, Write},
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};
fn run() -> Option<()> {
    let args = env::args_os()
        .skip(1)
        .map(|s| s.into_string().ok())
        .collect::<Option<Vec<_>>>()?;
    let registry = match args.as_slice() {
        [mode] if mode == "scope" => true,
        [mode, _, _] if mode == "retire" => true,
        [mode, _, _, _] if mode == "activate" => true,
        [mode, _, _, _, _] if matches!(mode.as_str(), "verify" | "preview" | "pin") => false,
        _ => return None,
    };
    let mut bytes = Vec::new();
    io::stdin()
        .take((MAX_INPUT + 4097 + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_INPUT + 4097 {
        return None;
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis()
        .try_into()
        .ok()?;
    if registry {
        let output = registry::statement(&args, &bytes, now)?;
        return writeln!(io::stdout(), "{output}").ok();
    }
    let [mode, key, provider, origin, floor] = args.as_slice() else {
        return None;
    };
    let (input, scenario) = if mode == "preview" {
        let (line, rest) = std::str::from_utf8(&bytes).ok()?.split_once('\n')?;
        (line.as_bytes(), Some(rest.as_bytes()))
    } else {
        (bytes.as_slice(), None)
    };
    let report = inspect(
        input,
        key,
        provider,
        origin,
        now,
        floor.parse().ok()?,
        scenario,
    )?;
    let mut report = serde_json::to_value(report).ok()?;
    if mode == "pin" {
        let pin = format!("{:x}", Sha256::digest(input));
        Pinned::load(input, key, &pin, provider, origin, now, false)?;
        report["POOL_DOCUMENT_SHA256"] = serde_json::Value::String(pin);
    }
    writeln!(io::stdout(), "{report}").ok()
}
fn main() -> ExitCode {
    if run().is_some() {
        ExitCode::SUCCESS
    } else {
        eprintln!(
            "Pool check refused. See deploy/pools/README.md for verify, preview, pin, scope, activate and retire."
        );
        ExitCode::FAILURE
    }
}
