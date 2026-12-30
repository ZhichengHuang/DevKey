use super::keychain::CHANGED;
use super::*;
use std::{fs, path::PathBuf};
use std::{
    os::unix::fs::{PermissionsExt, symlink},
    sync::atomic::{AtomicUsize, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

const HASH: &str = "0001020304050607080900010203040506070809";
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        Self::at(SystemTime::now())
    }
    fn at(now: SystemTime) -> Self {
        // Parallel tests can see the same clock tick on macOS.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let nonce = now.duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = env::temp_dir().join(format!(
            "devkey-selection-{}-{nonce}-{id}",
            std::process::id()
        ));
        fs::create_dir(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        fs::create_dir(dir.join("repo")).unwrap();
        Self(dir)
    }
    fn fake(&self, name: &str) -> PathBuf {
        let file = self.0.join(name);
        fs::write(&file, b"not a keychain").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        file
    }
    fn pick(&self, path: &Path) -> Result<Keychain> {
        Keychain::resolve(Some(&self.0.join("repo")), Some(path))
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn concurrent_keychain_fixtures_are_isolated_on_the_same_clock_tick() {
    let tick = SystemTime::now();
    let fixtures = std::thread::scope(|scope| {
        let workers = (0..8)
            .map(|_| scope.spawn(|| Fixture::at(tick)))
            .collect::<Vec<_>>();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect::<Vec<_>>()
    });
    let paths = fixtures
        .iter()
        .map(|f| f.fake("same.keychain-db"))
        .collect::<Vec<_>>();
    drop(fixtures);
    assert!(paths.iter().all(|path| !path.exists()));
}

#[test]
fn lookup_and_sign_use_one_keychain_without_changing_default_search() -> Result<()> {
    let fixture = Fixture::new();
    let path = fixture.fake("PRIVATE FILE.keychain-db");
    let chain = fixture.pick(&path)?;
    let lookup = chain.lookup();
    let sign = chain.command(HASH)?;
    assert_eq!(lookup.get_program(), "/usr/bin/security");
    assert_eq!(sign.get_program(), "/usr/bin/codesign");
    let names = |cmd: &Command| {
        cmd.get_args()
            .map(|s| s.to_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    let filename = path.to_str().unwrap();
    assert_eq!(
        names(&lookup),
        ["find-identity", "-v", "-p", "codesigning", filename]
    );
    assert_eq!(
        names(&sign),
        ["--force", "--sign", HASH, "--keychain", filename]
    );
    assert!(chain.command("-").is_err());
    assert!(chain.command("Apple Development: PRIVATE").is_err());
    let system = Keychain::resolve(Some(&fixture.0), None)?;
    assert_eq!(
        names(&system.lookup()),
        ["find-identity", "-v", "-p", "codesigning"]
    );
    assert_eq!(names(&system.command("-")?), ["--force", "--sign", "-"]);
    Ok(())
}

#[test]
fn no_fallback_on_missing_shared_or_replaced_keychain() -> Result<()> {
    let f = Fixture::new();
    let file = f.fake("PRIVATE");
    let bound = f.pick(&file)?;
    let alias = f.0.join("alias");
    symlink(&file, &alias)?;
    for invalid in [
        PathBuf::new(),
        PathBuf::from("PRIVATE"),
        f.0.join("missing"),
        alias,
        f.0.clone(),
        f.fake("repo/PRIVATE"),
        f.fake("PRIVATE\n"),
    ] {
        let err = f.pick(&invalid).err().unwrap();
        assert!(!format!("{err:#}").contains("PRIVATE"));
    }
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640))?;
    assert!(bound.command(HASH).is_err());
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600))?;
    fs::hard_link(&file, f.0.join("second"))?;
    assert!(bound.check().is_err());
    fs::remove_file(f.0.join("second"))?;
    bound.check()?;
    fs::rename(&file, f.0.join("original"))?;
    assert!(bound.check().is_err());
    f.fake("PRIVATE");
    assert!(bound != f.pick(&file)?);
    assert!(
        bound
            .sign(HASH, |_| panic!("never sign with a replacement"))
            .is_err()
    );
    Ok(())
}

#[test]
fn diagnostic_classes_do_not_expose_keys_or_assume_a_locked_screen() {
    for (msg, expected) in [
        (
            "User interaction is not allowed.",
            "requires user interaction",
        ),
        ("errSecInteractionNotAllowed", "requires user interaction"),
        ("User canceled", "cancelled"),
        ("no identity found", "cannot locate"),
        (
            "Warning: unable to build chain to self-signed root\nerrSecInternalComponent",
            "certificate trust",
        ),
        (
            "The timestamp service is not available.",
            "timestamp service",
        ),
        ("errSecInternalComponent", "does not establish"),
        ("other error", "codesign failed"),
    ] {
        let result = diagnostic(format!("PRIVATE.keychain-db: {msg}").as_bytes());
        assert!(result.contains(expected));
        assert!(!result.contains("PRIVATE"));
    }
    assert!(!diagnostic(b"\xffPRIVATE\n").contains("PRIVATE"));
}

#[test]
fn signing_process_reaps_on_timeout_and_never_retries_or_echoes_stderr() -> Result<()> {
    // Fixed local subprocess fixtures only. No Apple tools, keys or prompts.
    let f = Fixture::new();
    let mut blocked = Command::new("/bin/sh");
    blocked
        .current_dir(&f.0)
        .args(["-c", "echo once >> count; exec /bin/sleep 30"]);
    let start = Instant::now();
    let err = execute(&mut blocked, Duration::from_secs(1)).unwrap_err();
    assert_eq!(err.to_string(), TIMEOUT);
    assert!(start.elapsed() < Duration::from_secs(15));
    assert_eq!(fs::read(f.0.join("count"))?, b"once\n");

    let mut failed = Command::new("/bin/sh");
    failed.args([
        "-c",
        "echo PRIVATE; echo 'PRIVATE: errSecInteractionNotAllowed' >&2; exit 1",
    ]);
    let err = execute(&mut failed, Duration::from_secs(5)).unwrap_err();
    assert!(err.to_string().contains("requires user interaction"));
    assert!(!format!("{err:#}").contains("PRIVATE"));

    let mut verbose = Command::new("/bin/sh");
    verbose.args(["-c", "printf '%100000s' PRIVATE >&2; exit 0"]);
    execute(&mut verbose, Duration::from_secs(10))?;
    Ok(())
}

#[test]
fn keychain_read_checks_the_selected_file_on_both_sides_and_skips_search_list() -> Result<()> {
    assert_eq!(Keychain::default().state(|_| panic!())?, State::NotSelected);
    let fixture = Fixture::new();
    let path = fixture.fake("PRIVATE FILE.keychain-db");
    let chain = fixture.pick(&path)?;
    for (reading, state) in [
        (Some(true), State::Unlocked),
        (Some(false), State::Locked),
        (None, State::Unavailable),
    ] {
        assert_eq!(
            chain.state(|f| {
                assert_eq!(f.path, path);
                reading
            })?,
            state
        );
    }
    let err = chain
        .state(|f| {
            fs::rename(&f.path, fixture.0.join("old")).unwrap();
            fixture.fake("PRIVATE FILE.keychain-db");
            Some(true)
        })
        .unwrap_err();
    assert_eq!(err.to_string(), CHANGED);
    assert!(chain.state(|_| panic!()).is_err());
    Ok(())
}

#[test]
fn signing_queries_require_complete_bounded_output_and_hide_private_data() -> Result<()> {
    let run = |script: &str, task| {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", script]);
        capture(&mut cmd, task, Duration::from_secs(8))
    };
    for task in [Task::Identities, Task::Profile] {
        let bytes = run(
            "if read -r secret; then exit 3; fi; printf '%100000s' PRIVATE >&2; printf '%100000s' OK",
            task,
        )?;
        assert_eq!(bytes.len(), 100000);
        assert!(bytes.ends_with(b"OK"));
        let err = run("echo PRIVATE >&2; echo PRIVATE; exit 1", task).unwrap_err();
        assert!(!format!("{err:#}").contains("PRIVATE"));
        assert!(
            err.to_string().contains(if task == Task::Identities {
                "signing identities"
            } else {
                "provisioning profile"
            }),
            "unexpected signing query error: {err:#}"
        );
    }
    // Reaching the boundary is valid, returning a truncated success is not.
    let exact = run("printf '%1048576s' OK", Task::Identities)?;
    assert_eq!(exact.len(), IDENTITY_BYTES);
    assert!(exact.ends_with(b"OK"));
    let err = run("echo PRIVATE; printf '%1048576s' tail", Task::Identities).unwrap_err();
    assert!(err.to_string().contains("output limit"));
    assert!(!format!("{err:#}").contains("PRIVATE"));
    Ok(())
}

#[test]
fn signing_query_timeout_reaps_once_even_with_a_valid_prefix_or_closed_pipe() -> Result<()> {
    let fixture = Fixture::new();
    for (task, script, expected) in [
        (
            Task::Identities,
            "echo once >> identities; echo PRIVATE; exec /bin/sleep 30",
            "identity lookup timed out",
        ),
        (
            Task::Profile,
            "echo once >> profile; echo PRIVATE; exec 1>&-; exec /bin/sleep 30",
            "profile decoding timed out",
        ),
    ] {
        let mut blocked = Command::new("/bin/sh");
        blocked.current_dir(&fixture.0).args(["-c", script]);
        let start = Instant::now();
        let err = capture(&mut blocked, task, Duration::from_secs(1)).unwrap_err();
        assert!(start.elapsed() < Duration::from_secs(10));
        assert!(err.to_string().contains(expected));
        assert!(!format!("{err:#}").contains("PRIVATE"));
    }
    for file in ["identities", "profile"] {
        assert_eq!(fs::read(fixture.0.join(file))?, b"once\n");
    }
    Ok(())
}

#[test]
fn identity_diagnostics_are_exact_redacted_and_independent_of_the_listing() -> Result<()> {
    for (line, expected) in [
        (
            "security: User interaction is not allowed.",
            QueryIssue::InteractionBlocked,
        ),
        (
            "security: SecIdentitySearchCopyNext: errSecInteractionNotAllowed",
            QueryIssue::InteractionBlocked,
        ),
        (
            "security: SecItemCopyMatching: User canceled the operation.",
            QueryIssue::Cancelled,
        ),
        ("security: errSecUserCanceled", QueryIssue::Cancelled),
    ] {
        let diagnostic = format!("PRIVATE_TEST\n{line}\r\n{line}\n");
        let err = identity_diagnostic(diagnostic.as_bytes()).unwrap_err();
        assert_eq!(err.downcast_ref(), Some(&expected));
        assert!(!format!("{err:#}").contains("PRIVATE_TEST"));
    }
    for line in [
        "Developer ID Application: security: errSecUserCanceled",
        "security: /Users/PRIVATE_TEST: errSecInteractionNotAllowed",
        "security: SecItemCopyMatching: User interaction is not allowed. PRIVATE_TEST",
        "security: errSecInteractionNotAllowed extra",
        "errSecUserCanceled",
    ] {
        identity_diagnostic(line.as_bytes())?;
    }
    let conflict = identity_diagnostic(
        b"security: errSecUserCanceled\nPRIVATE_TEST\nsecurity: errSecInteractionNotAllowed",
    )
    .unwrap_err();
    assert!(conflict.downcast_ref::<QueryIssue>().is_none());
    assert!(!format!("{conflict:#}").contains("PRIVATE_TEST"));
    Ok(())
}

#[test]
fn identity_streams_are_bounded_and_drained_before_trusting_success() -> Result<()> {
    let run = |script| {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", script]);
        capture(&mut cmd, Task::Identities, Duration::from_secs(8))
    };
    // Text on stdout can be part of a label. Never use it as a diagnostic.
    let listing =
        run("echo 'security: errSecInteractionNotAllowed'; printf '%131072s' PRIVATE >&2")?;
    assert_eq!(listing, b"security: errSecInteractionNotAllowed\n");
    for (script, expected) in [
        (
            "printf '%131073s' PRIVATE >&2; echo OK",
            QueryIssue::Oversize,
        ),
        (
            "printf '%100000s' PRIVATE; printf '%100000s\\n' PRIVATE >&2; echo 'security: User interaction is not allowed.' >&2",
            QueryIssue::InteractionBlocked,
        ),
        (
            "echo PRIVATE; exec 1>&-; echo 'security: errSecUserCanceled' >&2; exit 1",
            QueryIssue::Cancelled,
        ),
    ] {
        let err = run(script).unwrap_err();
        assert_eq!(err.downcast_ref(), Some(&expected));
        assert!(!format!("{err:#}").contains("PRIVATE"));
    }
    Ok(())
}

#[test]
fn codesign_classification_ignores_paths_and_requires_consistent_complete_fields() {
    use failure::{Diagnostic::*, classify};
    for (text, expected) in [
        (
            "/PRIVATE/errSecInteractionNotAllowed.app: other failure",
            Unknown,
        ),
        (
            "Developer ID Application: User canceled (PRIVATE): no identity found",
            IdentityNotFound,
        ),
        (
            "PRIVATE: errSecInteractionNotAllowed because of some other text",
            Unknown,
        ),
        (
            "PRIVATE: errSecInteractionNotAllowed\r\nPRIVATE: errSecAuthFailed",
            Conflicting,
        ),
        (
            "PRIVATE: errSecAuthFailed\nerrSecInteractionNotAllowed",
            Conflicting,
        ),
        (
            "PRIVATE: errSecInteractionNotAllowed\nUser interaction is not permitted.",
            InteractionBlocked,
        ),
        (
            "Warning: unable to build chain to self-signed root for signer \"Apple Development: PRIVATE errSecUserCanceled\"\nPRIVATE: errSecInternalComponent",
            CertificateTrust,
        ),
        (
            "errSecInternalComponent\nPRIVATE: CSSMERR_TP_CERT_EXPIRED",
            CertificateTrust,
        ),
        ("PRIVATE: errSecAuthFailed", AuthenticationFailed),
        ("PRIVATE: errSecUserCanceled", Cancelled),
        (
            "PRIVATE: resource fork, Finder information, or similar detritus not allowed",
            BundleMetadata,
        ),
        ("PRIVATE: errSecUserCanceled\n\u{1b}[0m", Unknown),
        ("PRIVATE\0: errSecInteractionNotAllowed", Unknown),
    ] {
        assert_eq!(classify(text.as_bytes()), expected);
        assert!(!expected.message().contains("PRIVATE"));
    }
    assert_eq!(classify(b"errSecInteractionNotAllowed\n\xff"), Unknown);
    let mut input = b"errSecUserCanceled\n".to_vec();
    input.resize(failure::LIMIT, b' ');
    assert_eq!(classify(&input), Cancelled);
    input.push(b' ');
    assert_eq!(classify(&input), Unknown);
}

#[test]
fn codesign_never_classifies_a_truncated_diagnostic_prefix() -> Result<()> {
    let mut failed = Command::new("/bin/sh");
    failed.args([
        "-c",
        "echo 'PRIVATE: errSecInteractionNotAllowed' >&2; printf '%70000s' PRIVATE >&2; exit 1",
    ]);
    let err = execute(&mut failed, Duration::from_secs(10)).unwrap_err();
    assert!(
        err.to_string()
            .contains("codesign failed. Verify signing settings")
    );
    assert!(!format!("{err:#}").contains("PRIVATE"));
    Ok(())
}

#[test]
fn post_exit_pipe_grace_accepts_only_prompt_eof_never_late_output() -> Result<()> {
    use std::{io::Write, os::unix::net::UnixStream};
    let ms = Duration::from_millis;
    let start = || -> Result<_> {
        let (reader, mut writer) = UnixStream::pair()?;
        let mut pipe = Pipe::new(reader, 1024)?;
        writer.write_all(b"original")?;
        assert!(pipe.drain(true, false, ms(10))?);
        assert!(!pipe.drain(true, false, ms(11))?);
        assert!(!pipe.eof);
        Ok((pipe, writer))
    };
    let (mut pipe, writer) = start()?;
    drop(writer);
    assert!(!pipe.drain(true, false, ms(12))?);
    assert!(pipe.eof && !pipe.partial);
    assert_eq!(pipe.bytes, b"original");

    for late_data in [false, true] {
        for diagnostic in [false, true] {
            let (mut pipe, mut writer) = start()?;
            let elapsed = if late_data {
                writer.write_all(b"late")?;
                ms(12)
            } else {
                assert!(!pipe.drain(true, diagnostic, ms(60))?);
                ms(61)
            };
            let result = pipe.drain(true, diagnostic, elapsed);
            if diagnostic {
                assert!(!result? && pipe.eof && pipe.partial);
            } else {
                assert_eq!(
                    result.unwrap_err().downcast_ref::<QueryIssue>(),
                    Some(&QueryIssue::Incomplete)
                );
            }
            assert_eq!(pipe.bytes, b"original");
        }
    }
    Ok(())
}
