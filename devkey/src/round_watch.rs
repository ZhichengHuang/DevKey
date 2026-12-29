//! One local test owned by the caller. This helper never launches user code.
//! Read from an async pipe so a caller holding stdin open cannot prevent
//! cancellation, including while the daemon or original MCP disappears.
use anyhow::{Result, bail, ensure};
use devkey::round_guard::{self, Failure, Mode};
use devkey_protocol::LEASE_SECONDS;
use serde_json::json;
use std::{io, os::fd::AsFd, path::Path, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::unix::pipe::{Receiver, Sender},
    time::timeout,
};

const USAGE: &str =
    "watch-network-round OPERATION SECONDS (1..299), use private stdin and stdout pipes";
const INVALID: &str = "invalid network watch input or pipe";
const BEFORE: &str = "network round not confirmed before test; do not start";
const DURING: &str = "network watch interrupted; stop tests and inspect the original round";
const AFTER: &str = "network round not confirmed after test; do not replay";
const LIMIT: Duration = Duration::from_secs(5);

fn pipes() -> io::Result<(Receiver, Sender)> {
    let input = Receiver::from_owned_fd(io::stdin().as_fd().try_clone_to_owned()?)?;
    let output = Sender::from_owned_fd(io::stdout().as_fd().try_clone_to_owned()?)?;
    Ok((input, output))
}

async fn input_pin(input: &mut Receiver, op: &str) -> Option<String> {
    // Fixed ASCII layout: nr1- + canonical UUID + LF. The pin never appears
    // in arguments, environment overrides, event output or diagnostics.
    let mut line = [0u8; 41];
    input.read_exact(&mut line).await.ok()?;
    let pin = std::str::from_utf8(&line).ok()?.strip_suffix('\n')?;
    round_guard::valid_round(op, pin).then(|| pin.to_owned())
}

async fn complete(input: &mut Receiver, id: &str) -> io::Result<()> {
    // The caller must echo the fresh watch ID, then close its write end.
    // An EOF, stale completion or arbitrary input is never test success.
    let expected = format!("done {id}\n");
    for byte in expected.bytes() {
        if input.read_u8().await? != byte {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    if input.read(&mut [0]).await? != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

pub(super) async fn run(home: &Path, system: bool, args: &[String]) -> Result<()> {
    let [op, raw] = args else { bail!(USAGE) };
    let Ok(seconds) = raw.parse::<u64>() else {
        bail!(USAGE)
    };
    ensure!(
        seconds.to_string() == *raw && (1..LEASE_SECONDS).contains(&seconds),
        USAGE
    );
    let (mut input, mut output) = pipes().map_err(|_| anyhow::anyhow!(INVALID))?;
    let Some(pin) = timeout(LIMIT, input_pin(&mut input, op))
        .await
        .ok()
        .flatten()
    else {
        bail!(INVALID)
    };
    let mode = if system {
        Mode::System
    } else {
        Mode::Preview(home)
    };
    let id = devkey::random();
    let line = |event: &str| {
        format!(
            "{}\n",
            json!({"event":event,"operation":op,"preview":!system,"seconds":seconds,"watchId":id})
        )
    };
    let watched = round_guard::run(mode, op, &pin, seconds, || async {
        output.write_all(line("ready").as_bytes()).await?;
        complete(&mut input, &id).await
    })
    .await;
    match watched {
        Err(Failure::Before(_)) => bail!(BEFORE),
        Err(Failure::During(_) | Failure::Action(_)) => bail!(DURING),
        Err(Failure::After(_)) => bail!(AFTER),
        Ok(()) => {}
    }
    // Only emit the second event after the original service has independently
    // reconfirmed the same activation and deadline.
    ensure!(
        matches!(
            timeout(LIMIT, output.write_all(line("checked").as_bytes())).await,
            Ok(Ok(()))
        ),
        AFTER
    );
    Ok(())
}
