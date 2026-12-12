use devkey_gateway::{Gateway, MAX_POLICY, MAX_STORE, MAX_TOKEN, Pool};
use std::{
    env,
    fs::File,
    io::{self, IsTerminal, Read},
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

fn check() -> Option<Pool> {
    let [policy, store, environment, provider]: [String; 4] = env::args_os()
        .skip(1)
        .map(|s| s.into_string().ok())
        .collect::<Option<Vec<_>>>()?
        .try_into()
        .ok()?;
    let input = io::stdin();
    if input.is_terminal() {
        return None;
    }
    let mut token = Zeroizing::new(String::new());
    input
        .lock()
        .take(MAX_TOKEN as u64 + 3)
        .read_to_string(&mut token)
        .ok()?;
    let token = token
        .strip_suffix("\r\n")
        .or_else(|| token.strip_suffix('\n'))
        .unwrap_or(&token);
    let read = |path: String, limit: usize| {
        let mut buf = Vec::new();
        File::open(path)
            .ok()?
            .take(limit as u64 + 1)
            .read_to_end(&mut buf)
            .ok()?;
        Some(buf)
    };
    let gateway = Gateway::from_policy(&read(policy, MAX_POLICY)?).ok()?;
    let revocations = read(store, MAX_STORE)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis()
        .try_into()
        .ok()?;
    gateway
        .authorize(token, &environment, &provider, Some(&revocations), now)
        .ok()
}
fn main() -> ExitCode {
    match check() {
        Some(Pool::Test) => println!("allowed test"),
        Some(Pool::Prod) => println!("allowed prod"),
        None => {
            eprintln!("denied");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
