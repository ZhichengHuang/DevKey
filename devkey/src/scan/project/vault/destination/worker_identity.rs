//! Optional local comparison of an operator-reviewed Cloudflare destination.
//! No token, script source, credential material or network access.
use super::*;

pub(in crate::scan::project) const KEY: &str = "devkeyWorkerIdentities";

pub(in crate::scan::project) fn validate(config: &Value) -> Result<()> {
    let Some(pins) = config.get(KEY) else {
        return Ok(());
    };
    let pins = pins.as_object().context(MAPPING)?;
    let targets = config["targets"]["cloudflare"]
        .as_object()
        .context(MAPPING)?;
    ensure!(
        (1..=LIMIT_TARGETS).contains(&pins.len()) && targets.len() <= LIMIT_TARGETS,
        MAPPING
    );
    for (name, pin) in pins {
        Target::select("cloudflare", name)?;
        let digest = pin.as_str().context(MAPPING)?;
        ensure!(
            targets.contains_key(name)
                && crate::codex_config::valid(digest)
                && digest.bytes().any(|b| b != b'0'),
            MAPPING
        );
    }
    Ok(())
}

fn id(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        && s.bytes().any(|c| c != b'0')
}

pub(in crate::scan::project) fn digest(name: &str, account: &str, tag: &str) -> Result<String> {
    Target::select("cloudflare", name)?;
    ensure!(id(account) && id(tag) && account != tag, MAPPING);
    Ok(crate::policy::digest(&serde_json::to_vec(&(
        "devkey.worker.identity.v1",
        name,
        account,
        tag,
    ))?))
}

// Existing configurations need not opt in. An explicit offline comparison
// must always fail if there is no pin to compare against.
pub(in crate::scan::project) fn matches(
    config: &Value,
    name: &str,
    account: &str,
    tag: &str,
) -> Result<bool> {
    let expected = digest(name, account, tag)?;
    let Some(pins) = config.get(KEY) else {
        return Ok(false);
    };
    let Some(pin) = pins.as_object().context(MAPPING)?.get(name) else {
        return Ok(false);
    };
    ensure!(pin.as_str() == Some(expected.as_str()), MAPPING);
    Ok(true)
}
