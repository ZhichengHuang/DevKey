//! Offline operator command. Never exposed via the service socket or MCP.
#[cfg(any(target_os = "macos", test))]
use anyhow::Context;
use anyhow::{Result, bail, ensure};
use devkey::catalog::Policy;
use std::{
    fs::OpenOptions,
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

pub(super) fn policy(home: &Path) -> Result<Option<Policy>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(home.join("model-catalog.json"))
    {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.uid() == crate::uid()
            && meta.mode() & 0o022 == 0
            && meta.len() <= 4096,
        "invalid model catalog policy"
    );
    let mut buf = Vec::new();
    file.take(4097).read_to_end(&mut buf)?;
    ensure!(buf.len() <= 4096, "oversized model catalog policy");
    serde_json::from_slice(&buf)
        .map(Some)
        .map_err(|_| anyhow::anyhow!("invalid model-catalog.json"))
}

#[cfg(not(target_os = "macos"))]
pub(super) fn run(_: &Path, _: &[String]) -> Result<()> {
    bail!("model-key requires a local macOS terminal")
}

#[cfg(any(target_os = "macos", test))]
mod edit {
    use super::*;
    use devkey::catalog::valid_secret;
    use devkey_protocol::catalog::Provider;
    use zeroize::Zeroizing;

    pub(super) enum Change<'a> {
        Add(&'a [u8]),
        Replace(&'a [u8]),
        Remove,
    }

    pub(super) fn apply(
        home: &Path,
        args: &[String],
        mut prompt: impl FnMut(&str) -> Result<Zeroizing<Vec<u8>>>,
        commit: impl FnOnce(&str, Change<'_>) -> Result<()>,
    ) -> Result<()> {
        let [verb, env, provider] = args else {
            bail!("model-key add|replace|remove ENV PROVIDER")
        };
        ensure!(
            matches!(verb.as_str(), "add" | "replace" | "remove"),
            "unknown model-key action"
        );
        let provider = match provider.as_str() {
            "openai" => Provider::Openai,
            "anthropic" => Provider::Anthropic,
            _ => bail!("unknown model provider"),
        };
        let _lock = crate::server_lock(home, false)?;
        let target = || -> Result<String> {
            crate::devices::config(home, false)
                .map_err(|_| anyhow::anyhow!("initialized preview required"))?;
            policy(home)?
                .context("missing model-catalog.json")?
                .model_account(env, provider)
        };
        let account = target()?;
        let confirmation = format!("{} {account}", verb.to_ascii_uppercase());
        let reply = prompt(&format!(
            "Current user's default Keychain only. This cannot revoke a provider key.\nType {confirmation} to confirm (hidden): "
        ))?;
        ensure!(reply.as_slice() == confirmation.as_bytes(), "cancelled");
        let secret;
        let change = if verb == "remove" {
            Change::Remove
        } else {
            secret = prompt("New API key (hidden): ")?;
            ensure!(valid_secret(&secret), "invalid model key format");
            ensure!(
                secret == prompt("Repeat new API key (hidden): ")?,
                "entries differ"
            );
            if verb == "add" {
                Change::Add(&secret)
            } else {
                Change::Replace(&secret)
            }
        };
        ensure!(account == target()?, "target changed");
        commit(&account, change)
    }
}

#[cfg(target_os = "macos")]
pub(super) fn run(home: &Path, args: &[String]) -> Result<()> {
    use security_framework::os::macos::keychain::SecKeychain;
    use std::io::{self, IsTerminal};
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal(),
        "model-key requires a local macOS terminal"
    );
    let chain = SecKeychain::default()
        .ok()
        .context("default Keychain unavailable")?;
    edit::apply(home, args, mac::prompt, |account, change| {
        mac::commit(&chain, account, change)?;
        println!("Updated local Keychain item for {account}. Provider access unchanged.");
        Ok(())
    })
}

#[cfg(target_os = "macos")]
pub(crate) use mac::prompt as hidden_prompt;

#[cfg(target_os = "macos")]
mod mac {
    use super::{edit::Change, *};
    use devkey::catalog::KEYCHAIN_SERVICE;
    use security_framework::{
        item::{ItemClass, ItemSearchOptions, Limit, Reference, SearchResult},
        os::macos::keychain::SecKeychain,
    };
    use zeroize::Zeroizing;

    pub(super) fn prompt(message: &str) -> Result<Zeroizing<Vec<u8>>> {
        // Darwin readpassphrase(3) opens /dev/tty, disables echo and restores
        // terminal state on interrupted reads. Never fall back to stdin.
        unsafe extern "C" {
            fn readpassphrase(
                prompt: *const libc::c_char,
                buf: *mut libc::c_char,
                size: usize,
                flags: libc::c_int,
            ) -> *mut libc::c_char;
        }
        const RPP_REQUIRE_TTY: libc::c_int = 0x02;
        let message = std::ffi::CString::new(message)?;
        // One extra byte beyond the maximum and one NUL terminator.
        let mut buf = Zeroizing::new(vec![0_u8; 514]);
        let ptr = buf.as_mut_ptr().cast();
        // SAFETY: valid NUL-terminated prompt and exclusive buffer of size buf.len().
        let result = unsafe { readpassphrase(message.as_ptr(), ptr, buf.len(), RPP_REQUIRE_TTY) };
        ensure!(result == ptr, "could not read terminal");
        let n = buf
            .iter()
            .position(|b| *b == 0)
            .context("invalid terminal input")?;
        ensure!(
            n <= 512 && buf[n..].iter().all(|b| *b == 0),
            "invalid terminal input"
        );
        buf.truncate(n);
        Ok(buf)
    }

    pub(super) fn commit(chain: &SecKeychain, account: &str, change: Change<'_>) -> Result<()> {
        if let Change::Add(key) = change {
            return chain
                .add_generic_password(KEYCHAIN_SERVICE, account, key)
                .map_err(|_| anyhow::anyhow!("cannot add item, check access or existing item"));
        }
        // Request only a reference. Replacing or removing an item does not
        // require loading its old password into the CLI.
        let mut query = ItemSearchOptions::new();
        query
            .keychains(std::slice::from_ref(chain))
            .class(ItemClass::generic_password())
            .service(KEYCHAIN_SERVICE)
            .account(account)
            .load_refs(true)
            .limit(Limit::All);
        let mut matches = query
            .search()
            .ok()
            .context("missing or inaccessible item")?;
        ensure!(matches.len() == 1, "expected exactly one Keychain item");
        let Some(SearchResult::Ref(Reference::KeychainItem(mut item))) = matches.pop() else {
            bail!("invalid Keychain reference")
        };
        match change {
            Change::Replace(key) => item.set_password(key).ok().context("cannot replace item"),
            Change::Remove => {
                item.delete();
                // The framework wrapper discards the status of SecKeychainItemDelete.
                const ITEM_NOT_FOUND: i32 = -25300;
                ensure!(
                    matches!(query.search(), Err(e) if e.code() == ITEM_NOT_FOUND),
                    "removal unconfirmed, check Keychain Access"
                );
                Ok(())
            }
            Change::Add(_) => unreachable!(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        edit::{Change, apply},
        *,
    };
    use crate::{Config, pauses, random, server_lock, storage, uid};
    use base64::{Engine, engine::general_purpose::STANDARD as B64};
    use p256::ecdsa::SigningKey;
    use std::{
        fs,
        os::unix::fs::{DirBuilderExt, symlink},
        path::PathBuf,
    };
    use zeroize::Zeroizing;

    struct Home(PathBuf);
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    const FILE: &str = "model-catalog.json";
    const POLICY: &[u8] =
        br#"{"environment":"demo","allowExternalRead":true,"providers":["openai"]}"#;
    fn init() -> Result<Home> {
        let path = std::env::temp_dir().join(random());
        fs::DirBuilder::new().mode(0o700).create(&path)?;
        let h = Home(path);
        let key = |n| {
            B64.encode(
                SigningKey::from_slice(&[n; 32])
                    .unwrap()
                    .verifying_key()
                    .to_encoded_point(false)
                    .as_bytes(),
            )
        };
        let cfg = Config {
            uid: uid(),
            mac: random(),
            service: "preview".into(),
            project: "test".into(),
            reader: key(1),
            approver: key(2),
        };
        storage::write(&h.0, "config.json", &serde_json::to_vec(&cfg)?)?;
        storage::write(&h.0, FILE, POLICY)?;
        Ok(h)
    }
    fn args(verb: &str) -> [String; 3] {
        [verb.into(), "demo".into(), "openai".into()]
    }

    #[test]
    fn offline_changes_preserve_pause_and_hold_lock_until_commit() -> Result<()> {
        let h = init()?;
        pauses::pause(&h.0, "demo")?;
        for verb in ["add", "replace", "remove"] {
            let confirmation = format!("{} demo:openai", verb.to_ascii_uppercase());
            let mut replies = vec![confirmation.as_str()];
            if verb != "remove" {
                replies.extend(["temporary-value_1"; 2]);
            }
            let mut replies = replies.into_iter();
            apply(
                &h.0,
                &args(verb),
                |_| {
                    assert!(server_lock(&h.0, false).is_err());
                    Ok(Zeroizing::new(replies.next().unwrap().as_bytes().to_vec()))
                },
                |account, change| {
                    assert!(server_lock(&h.0, false).is_err());
                    assert_eq!(account, "demo:openai");
                    match (verb, change) {
                        ("add", Change::Add(bytes)) | ("replace", Change::Replace(bytes)) => {
                            assert_eq!(bytes, b"temporary-value_1")
                        }
                        ("remove", Change::Remove) => (),
                        _ => panic!("unexpected operation"),
                    }
                    Ok(())
                },
            )?;
            assert!(replies.next().is_none());
            assert!(pauses::load(&h.0)?.contains("demo"));
        }
        Ok(())
    }

    #[test]
    fn rejects_bad_arguments_policy_and_busy_service_before_prompt() -> Result<()> {
        let h = init()?;
        let reject = |argv: &[String]| {
            let err = apply(
                &h.0,
                argv,
                |_| panic!("unexpected prompt"),
                |_, _| panic!("unexpected change"),
            )
            .unwrap_err();
            assert!(!format!("{err:#}").contains("synthetic-extra"));
        };
        reject(&args("print"));
        reject(&["replace", "demo", "openai", "synthetic-extra"].map(String::from));
        reject(&["replace", "other", "openai"].map(String::from));
        reject(&["add", "demo", "anthropic"].map(String::from));
        reject(&["add", "demo", "unlisted"].map(String::from));
        let lock = server_lock(&h.0, false)?;
        reject(&args("replace"));
        drop(lock);
        for bad in [
            br#"{"environment":"demo","allowExternalRead":false,"providers":["openai"]}"#
                .as_slice(),
            br#"{"environment":"demo","allowExternalRead":true,"providers":["openai","openai"]}"#,
            br#"{"synthetic-extra":0}"#,
            &[b'x'; 4097],
        ] {
            storage::write(&h.0, FILE, bad)?;
            reject(&args("remove"));
        }
        fs::remove_file(h.0.join(FILE))?;
        reject(&args("remove"));
        storage::write(&h.0, "other", POLICY)?;
        symlink("other", h.0.join(FILE))?;
        reject(&args("remove"));
        Ok(())
    }

    #[test]
    fn no_changes_on_mismatch_invalid_secret_or_policy_change() -> Result<()> {
        let h = init()?;
        let confirm = "REPLACE demo:openai";
        let key = "temporary-value_1";
        for replies in [
            vec!["ADD demo:openai"],
            vec![confirm, "short"],
            vec![confirm, "temporary-value_1\n"],
            vec![confirm, &"a".repeat(513)],
            vec![confirm, key, "temporary-value_2"],
            vec![confirm, key, key],
        ] {
            let mut replies = replies.into_iter();
            let err = apply(
                &h.0,
                &args("replace"),
                |_| {
                    let reply = replies.next().unwrap();
                    if replies.len() == 0 && reply == key {
                        storage::write(&h.0, FILE, b"{}")?;
                    }
                    Ok(Zeroizing::new(reply.as_bytes().to_vec()))
                },
                |_, _| panic!("unexpected change"),
            )
            .unwrap_err();
            assert!(!format!("{err:#}").contains("temporary-value"));
            assert!(replies.next().is_none());
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn disposable_keychain_lifecycle_on_macos_ci() -> Result<()> {
        use devkey::catalog::KEYCHAIN_SERVICE;
        use security_framework::os::macos::keychain::CreateOptions;
        if std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true") {
            return Ok(());
        }
        let path = PathBuf::from(std::env::var("RUNNER_TEMP")?).join(random());
        fs::DirBuilder::new().mode(0o700).create(&path)?;
        let h = Home(path);
        let chain = CreateOptions::new()
            .password(&random())
            .create(h.0.join("models.keychain"))?;
        let read = |name| {
            chain
                .find_generic_password(KEYCHAIN_SERVICE, name)
                .map(|(value, _)| value.to_vec())
        };
        let write = |name, change| mac::commit(&chain, name, change);
        let a = "demo:openai";
        let b = "other:openai";
        let old = b"synthetic-first-key";
        let new = b"synthetic-second-key";
        assert!(write(a, Change::Replace(new)).is_err());
        write(a, Change::Add(old))?;
        write(b, Change::Add(old))?;
        assert!(write(a, Change::Add(new)).is_err());
        assert_eq!(read(a)?, old);
        write(a, Change::Replace(new))?;
        assert_eq!(read(a)?, new);
        write(a, Change::Remove)?;
        assert!(matches!(read(a),Err(e) if e.code()==-25300));
        assert!(write(a, Change::Remove).is_err());
        assert_eq!(read(b)?, old);
        write(b, Change::Remove)?;
        Ok(())
    }
}
