//! Separate operator-only signer for the single-app check. Never install on
//! the agent host. The 32-byte Ed25519 seed is unrelated to Apple's .p8.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use devkey_edge::asc::App;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::json;
use std::{
    env,
    io::{self, IsTerminal, Read, Write},
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

fn run() -> Option<()> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let target = match args.as_slice() {
        [op] if op == "public" => None,
        [op, host, environment, id, bundle, expected]
            if op == "issue" && !io::stdout().is_terminal() =>
        {
            Some((
                App::new(host, environment, id, bundle, expected)?,
                environment,
                expected,
            ))
        }
        _ => return None,
    };
    if io::stdin().is_terminal() {
        return None;
    }
    let mut seed = Zeroizing::new([0u8; 32]);
    let mut input = io::stdin().lock();
    input.read_exact(seed.as_mut()).ok()?;
    if input.read(&mut [0]).ok()? != 0 {
        return None;
    }
    let signer = SigningKey::from_bytes(&seed);
    let public = B64.encode(signer.verifying_key().to_bytes());
    let Some((app, environment, expected)) = target else {
        return writeln!(io::stdout().lock(), "{public}").ok();
    };
    if *expected != public {
        return None;
    }
    let mut random = [0; 18];
    getrandom::getrandom(&mut random).ok()?;
    let gid = format!("asc-{}", B64.encode(random));
    let iat = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    let exp = iat.checked_add(60)?;
    let claims = json!({"v":1,"gid":gid,"p":["asc"],"env":environment,"aud":app.audience(),"iat":iat,"exp":exp});
    let payload = serde_json::to_vec(&claims).ok()?;
    app.expiry(&payload, iat)?;
    let signed = format!("sk1.{}", B64.encode(payload));
    let grant = Zeroizing::new(format!(
        "{signed}.{}",
        B64.encode(signer.sign(signed.as_bytes()).to_bytes())
    ));
    writeln!(
        io::stderr().lock(),
        "{}",
        json!({"gid":gid,"iat":iat,"exp":exp})
    )
    .ok()?;
    writeln!(io::stdout().lock(), "{}", grant.as_str()).ok()
}

fn main() -> ExitCode {
    if run().is_some() {
        return ExitCode::SUCCESS;
    }
    eprintln!(
        "Use devkey-asc-issuer public | issue HOST ENV APP_ID BUNDLE_ID GRANT_PUBLIC_KEY. See edge/ASC.md."
    );
    ExitCode::FAILURE
}
