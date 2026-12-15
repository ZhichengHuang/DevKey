//! Bounded subprocess transport for the signed desktop CLI.
//! No inherited project environment, no shell, no captured write responses.
use super::*;
use std::{
    os::fd::{AsRawFd, RawFd},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(90);
const MAX_OUTPUT: usize = 2 * 1024 * 1024;

pub(super) struct Op<'a> {
    account: &'a str,
    home: PathBuf,
    #[cfg(test)]
    stub: Option<PathBuf>,
}

#[cfg(target_os = "macos")]
const BIN: &str = "/usr/local/bin/op";

#[cfg(target_os = "macos")]
fn verify(path: &Path) -> Result<()> {
    let requirement = r#"=anchor apple generic and identifier "com.1password.op" and certificate leaf[subject.OU] = "2BUA8C4S2C" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists"#;
    let mut check = Command::new("/usr/bin/codesign");
    check
        .args([
            "--verify",
            "--strict",
            "--all-architectures",
            "-R",
            requirement,
        ])
        .arg(path)
        .current_dir("/")
        .env_clear();
    transport(check, None, false, Duration::from_secs(15))?;
    Ok(())
}

impl<'a> Op<'a> {
    #[cfg(target_os = "macos")]
    pub(super) fn local(account: &'a str) -> Result<Self> {
        let home = PathBuf::from(std::env::var_os("HOME").context(CHECK)?);
        let meta = fs::symlink_metadata(&home)?;
        ensure!(
            home.is_absolute()
                && meta.is_dir()
                && meta.uid() == crate::uid()
                && meta.mode() & 0o022 == 0,
            CHECK
        );
        Ok(Self {
            account,
            home,
            #[cfg(test)]
            stub: None,
        })
    }

    fn binary(&self) -> Result<&Path> {
        #[cfg(test)]
        if let Some(path) = &self.stub {
            return Ok(path);
        }
        #[cfg(target_os = "macos")]
        {
            let path = Path::new(BIN);
            for parent in path.ancestors() {
                let meta = fs::symlink_metadata(parent)?;
                ensure!(
                    (meta.uid() == 0 || meta.uid() == crate::uid())
                        && meta.mode() & 0o022 == 0
                        && if parent == path {
                            meta.is_file() && meta.nlink() == 1 && meta.mode() & 0o6000 == 0
                        } else {
                            meta.is_dir()
                        },
                    CHECK
                );
            }
            verify(path)?;
            Ok(path)
        }
        #[cfg(not(target_os = "macos"))]
        bail!(CHECK)
    }

    fn command(&self, args: &[&str]) -> Result<Command> {
        let mut command = Command::new(self.binary()?);
        command
            .current_dir("/")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &self.home)
            .env("OP_BIOMETRIC_UNLOCK_ENABLED", "true")
            .args(["--account", self.account, "--cache=false", "--format=json"])
            .args(args);
        Ok(command)
    }
}
impl Client for Op<'_> {
    fn metadata(&self, args: &[&str]) -> Result<Value> {
        let body = transport(self.command(args)?, None, true, TIMEOUT)?;
        draft::unique_json(&body)
    }
    fn create(&self, vault_id: &str, data: &[u8]) -> Result<()> {
        let cmd = self.command(&["item", "create", "--vault", vault_id, "-"])?;
        transport(cmd, Some(data), false, TIMEOUT)?;
        Ok(())
    }
}

impl replace::Editor for Op<'_> {
    fn read_item(&self, vault: &str, id: &str) -> Result<Zeroizing<Vec<u8>>> {
        let cmd = self.command(&["item", "get", id, "--vault", vault])?;
        transport(cmd, None, true, TIMEOUT)
    }
    fn edit(&self, vault: &str, id: &str, bytes: &[u8]) -> Result<()> {
        let cmd = self.command(&["item", "edit", id, "--vault", vault])?;
        transport(cmd, Some(bytes), false, TIMEOUT)?;
        Ok(())
    }
}

fn nonblocking(fd: RawFd) -> Result<()> {
    // SAFETY: both calls use the live descriptor owned by the child pipe.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    ensure!(
        flags >= 0 && unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } >= 0,
        CHECK
    );
    Ok(())
}

fn pump(
    child: &mut Child,
    mut input: Option<&[u8]>,
    timeout: Duration,
) -> Result<Zeroizing<Vec<u8>>> {
    let start = Instant::now();
    if let Some(fd) = child.stdin.as_ref() {
        nonblocking(fd.as_raw_fd())?
    }
    if let Some(fd) = child.stdout.as_ref() {
        nonblocking(fd.as_raw_fd())?
    }
    // Avoid leaving old allocations behind when reading a sensitive item.
    let mut output = Zeroizing::new(Vec::with_capacity(if child.stdout.is_some() {
        MAX_OUTPUT
    } else {
        0
    }));
    let mut buf = Zeroizing::new([0u8; 8192]);
    loop {
        ensure!(start.elapsed() < timeout, CHECK);
        if let Some(data) = input {
            let pipe = child.stdin.as_mut().context(CHECK)?;
            match pipe.write(data) {
                Ok(0) => bail!(CHECK),
                Ok(n) if n == data.len() => {
                    child.stdin.take();
                    input = None
                }
                Ok(n) => input = Some(&data[n..]),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) => {}
                Err(e) => return Err(e.into()),
            }
        }
        if let Some(pipe) = child.stdout.as_mut() {
            match pipe.read(buf.as_mut_slice()) {
                Ok(0) => {
                    child.stdout.take();
                }
                Ok(n) => {
                    ensure!(output.len() + n <= MAX_OUTPUT, CHECK);
                    output.extend_from_slice(&buf[..n]);
                    continue;
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) => {}
                Err(e) => return Err(e.into()),
            }
        }
        if let Some(status) = child.try_wait()? {
            ensure!(status.success() && input.is_none(), CHECK);
            if child.stdout.is_none() {
                return Ok(output);
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub(super) fn transport(
    mut command: Command,
    input: Option<&[u8]>,
    capture: bool,
    timeout: Duration,
) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(input.is_none() || !capture, CHECK);
    let mut child = command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(if capture {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(Stdio::null())
        .spawn()?;
    let result = pump(&mut child, input, timeout);
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transport_only_accepts_metadata_and_drops_all_create_output() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "printf '{\"ok\":true}'; printf CANARY >&2"]);
        assert_eq!(
            transport(cmd, None, true, TIMEOUT).unwrap().as_slice(),
            br#"{"ok":true}"#
        );
        let mut cmd = Command::new("/bin/cat");
        cmd.env_clear();
        assert!(
            transport(cmd, Some(b"CANARY"), false, TIMEOUT)
                .unwrap()
                .is_empty()
        );
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "exec /bin/sleep 10"]);
        assert!(transport(cmd, None, true, Duration::from_millis(40)).is_err());
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "while :; do printf '%4096s' x; done"]);
        assert!(transport(cmd, None, true, Duration::from_secs(5)).is_err());
    }

    #[test]
    fn fixed_arguments_do_not_inherit_environment_or_pass_secret_values() {
        let path = PathBuf::from("/usr/bin/false");
        let op = Op {
            account: "fixture",
            home: PathBuf::from("/tmp"),
            stub: Some(path),
        };
        let command = op
            .command(&["item", "create", "--vault", "EXAMPLE", "-"])
            .unwrap();
        assert_eq!(command.get_current_dir(), Some(Path::new("/")));
        let names = command
            .get_envs()
            .map(|(k, _)| k.to_str().unwrap())
            .collect::<BTreeSet<_>>();
        assert_eq!(
            names,
            BTreeSet::from(["HOME", "OP_BIOMETRIC_UNLOCK_ENABLED", "PATH"])
        );
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "--account",
                "fixture",
                "--cache=false",
                "--format=json",
                "item",
                "create",
                "--vault",
                "EXAMPLE",
                "-"
            ]
        );
    }
}

#[cfg(test)]
mod process_tests {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    struct Lab(PathBuf);
    impl Lab {
        fn new() -> Self {
            let path = std::env::temp_dir().join(devkey::random());
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn op_list_process_requests_only_metadata_and_returns_counts() {
        let _lease = super::super::tests::SERIAL.lock().unwrap();
        let lab = Lab::new();
        let program = lab.0.join("simulated-op");
        fs::write(&program, include_str!("fixture.py")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(lab.0.join("listing"), []).unwrap();
        let account = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let vault = "cccccccccccccccccccccccccc";
        let client = Op {
            account,
            home: lab.0.clone(),
            stub: Some(program),
        };
        let config = json!({"project":"demo","vault":"Demo Vault",
            "providers":{"Test (Provider)":{"fields":["KEY_NAME","NOT_SELECTED"]}}});
        let scope = listing::Scope::new(&config, Backend::Op, "dev", account, vault).unwrap();
        let result = listing::checked(&client, &scope, false, || true).unwrap();
        assert!(result.details.is_empty());
        assert_eq!(
            result.counts,
            json!({"configuredItems":1,"configuredFields":2,
            "matched":1,"missing":0,"ambiguous":0,"caseMismatch":0,"archiveOnly":0,
            "otherCategory":0,"fieldsVerified":false,"valuesRead":false})
        );
        assert_eq!(fs::read_to_string(lab.0.join("calls")).unwrap(), "UVLALUV");
        assert!(!lab.0.join("tag").exists());
    }

    #[test]
    fn op_process_receives_one_concealed_field_on_stdin_and_returns_only_metadata() {
        let _lease = super::super::tests::SERIAL.lock().unwrap();
        let lab = Lab::new();
        let program = lab.0.join("simulated-op");
        fs::write(&program, include_str!("fixture.py")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let account = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let vault = "cccccccccccccccccccccccccc";
        let client = Op {
            account,
            home: lab.0.clone(),
            stub: Some(program),
        };
        let config = json!({"project":"demo","vault":"Demo Vault",
            "providers":{"Test (Provider)":{"fields":["KEY_NAME","NOT_SELECTED"]}}});
        let target =
            Target::from_config(&config, Backend::Op, "dev", "KEY_NAME", account, vault).unwrap();
        let mut input = ["CREATE KEY_NAME cccccc", "SYNTHETIC_123", "SYNTHETIC_123"].into_iter();
        let result = execute(
            &client,
            &target,
            true,
            || true,
            |_| Ok(Zeroizing::new(input.next().unwrap().as_bytes().to_vec())),
        )
        .unwrap();
        assert_eq!(result["titleAndTagVerified"], true);
        assert!(!result.to_string().contains("SYNTHETIC"));
        assert_eq!(
            fs::read_to_string(lab.0.join("calls")).unwrap(),
            "UVLUVLCUVL"
        );
        assert!(execute(&client, &target, true, || true, |_| panic!()).is_err());
        assert_eq!(
            fs::read_to_string(lab.0.join("calls")).unwrap(),
            "UVLUVLCUVLUVL"
        );
    }

    #[test]
    fn multiple_fields_process_preserves_other_sections_and_refuses_uncertain_results() {
        let _lease = super::super::tests::SERIAL.lock().unwrap();
        for mode in [
            "update", "add", "section", "drift", "changed", "corrupt", "lost",
        ] {
            let lab = Lab::new();
            let program = lab.0.join("simulated-op");
            fs::write(&program, include_str!("replace/fields_fixture.py")).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
            fs::write(lab.0.join("scenario"), mode).unwrap();
            let account = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
            let vault = "cccccccccccccccccccccccccc";
            let id = "dddddddddddddddddddddddddd";
            let client = Op {
                account,
                home: lab.0.clone(),
                stub: Some(program),
            };
            let config = json!({"project":"demo","vault":"Demo Vault","providers":{"Test (Provider)":{"fields":["KEY_NAME","PEER"]}}});
            let t = Target::from_config(&config, Backend::Op, "dev", "KEY_NAME", account, vault)
                .unwrap();
            let add = matches!(mode, "add" | "section");
            let scope = replace::fields::Scope::new(
                &config,
                &t,
                "dev",
                add,
                &["--preserve".into(), "staging".into()],
            )
            .unwrap();
            let mut answers = [
                "REVIEW dddddd 7",
                if add {
                    "ADD KEY_NAME dddddd 7"
                } else {
                    "UPDATE KEY_NAME dddddd 7"
                },
                "SYNTHETIC_NEW_42",
                "SYNTHETIC_NEW_42",
            ]
            .into_iter();
            let result = replace::fields::execute(
                &client,
                &t,
                id,
                &scope,
                || true,
                |msg| {
                    assert!(!msg.contains("SYNTHETIC"));
                    if msg.contains("REVIEW dddddd") {
                        assert!(msg.contains("demo-staging"));
                    }
                    Ok(Zeroizing::new(answers.next().unwrap().as_bytes().to_vec()))
                },
            );
            let calls = fs::read_to_string(lab.0.join("calls")).unwrap();
            match mode {
                "drift" => {
                    assert!(
                        result
                            .unwrap_err()
                            .to_string()
                            .contains("before submission")
                    );
                    assert_eq!(calls, "UVAUVLUVAUVLGUVAUVLG");
                }
                "lost" | "changed" | "corrupt" => {
                    assert!(result.unwrap_err().to_string().contains("uncertain"));
                    assert_eq!(
                        calls,
                        if mode == "lost" {
                            "UVAUVLUVAUVLGUVAUVLGE"
                        } else {
                            "UVAUVLUVAUVLGUVAUVLGEUVAUVLG"
                        }
                    );
                }
                _ => {
                    assert_eq!(
                        result.unwrap(),
                        json!({"added":add,"updated":!add,"preservedFields":if mode=="section"{1}else{2},"valuesRead":true,"valueVerified":true,"version":8})
                    );
                    assert_eq!(calls, "UVAUVLUVAUVLGUVAUVLGEUVAUVLG");
                }
            }
        }
    }

    #[test]
    fn replacement_process_receives_only_the_reviewed_template_on_stdin() {
        let _lease = super::super::tests::SERIAL.lock().unwrap();
        let lab = Lab::new();
        let program = lab.0.join("simulated-op");
        fs::write(&program, include_str!("replace/fixture.py")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let account = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let vault = "cccccccccccccccccccccccccc";
        let id = "dddddddddddddddddddddddddd";
        let client = Op {
            account,
            home: lab.0.clone(),
            stub: Some(program),
        };
        let config = json!({"project":"demo","vault":"Demo Vault",
            "providers":{"Test (Provider)":{"fields":["KEY_NAME"]}}});
        let target =
            Target::from_config(&config, Backend::Op, "dev", "KEY_NAME", account, vault).unwrap();
        let mut input = [
            "REVIEW dddddd 7",
            "REPLACE KEY_NAME dddddd 7",
            "SYNTHETIC_NEW_42",
            "SYNTHETIC_NEW_42",
        ]
        .into_iter();
        let result = replace::execute(
            &client,
            &target,
            id,
            || true,
            |_| Ok(Zeroizing::new(input.next().unwrap().as_bytes().to_vec())),
        )
        .unwrap();
        assert_eq!(
            result,
            json!({"replaced":true,"valuesRead":true,"valueVerified":true,"version":8})
        );
        assert_eq!(
            fs::read_to_string(lab.0.join("calls")).unwrap(),
            "UVAUVLUVAUVLGUVAUVLGEUVAUVLG"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "Requires the pinned, uninstalled Apple CLI package from the Mac workflow"]
    fn signed_op_package_identity_and_unrelated_binary_refusal() {
        let path = PathBuf::from(std::env::var_os("DEVKEY_TEST_OP_PACKAGE_BIN").unwrap());
        verify(&path).unwrap();
        assert!(verify(Path::new("/bin/echo")).is_err());
    }
}
