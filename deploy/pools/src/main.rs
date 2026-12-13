use devkey_pools::{MAX_INPUT, inspect};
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
    let [mode, key, provider, origin, floor] = args.as_slice() else {
        return None;
    };
    if !matches!(mode.as_str(), "verify" | "preview") {
        return None;
    }
    let mut bytes = Vec::new();
    io::stdin()
        .take((MAX_INPUT + 4097 + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_INPUT + 4097 {
        return None;
    }
    let (input, scenario) = if mode == "preview" {
        let (line, rest) = std::str::from_utf8(&bytes).ok()?.split_once('\n')?;
        (line.as_bytes(), Some(rest.as_bytes()))
    } else {
        (bytes.as_slice(), None)
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis()
        .try_into()
        .ok()?;
    let report = inspect(
        input,
        key,
        provider,
        origin,
        now,
        floor.parse().ok()?,
        scenario,
    )?;
    writeln!(io::stdout(), "{}", serde_json::to_string(&report).ok()?).ok()
}
fn main() -> ExitCode {
    if run().is_some() {
        ExitCode::SUCCESS
    } else {
        eprintln!(
            "Pool check refused. Expected verify|preview PUBLIC_KEY PROVIDER ORIGIN MINIMUM_AT_MS and signed input on stdin."
        );
        ExitCode::FAILURE
    }
}
