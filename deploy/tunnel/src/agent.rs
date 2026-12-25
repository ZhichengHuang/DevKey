//! Stage one opt-in user LaunchAgent. Nothing here calls launchctl or
//! writes into an automatically loaded LaunchAgents directory.
use super::*;
use plist::{Dictionary, Value};

fn render(exe: &Path, args: &[OsString], label: &str) -> Result<Vec<u8>> {
    let mut argv = Vec::new();
    for item in [exe.as_os_str(), "run".as_ref()]
        .into_iter()
        .chain(args.iter().map(|s| s.as_os_str()))
    {
        let text = item.to_str().ok_or(USAGE)?;
        if text.chars().any(char::is_control) {
            return Err(USAGE);
        }
        argv.push(Value::String(text.to_owned()));
    }
    let mut job = Dictionary::new();
    job.insert("Label".into(), label.into());
    job.insert("ProgramArguments".into(), Value::Array(argv));
    job.insert("LimitLoadToSessionType".into(), "Aqua".into());
    job.insert("RunAtLoad".into(), true.into());
    job.insert("StartInterval".into(), 90_i64.into());
    job.insert("ThrottleInterval".into(), 60_i64.into());
    job.insert("ProcessType".into(), "Background".into());
    job.insert("Umask".into(), 63_i64.into());
    let mut bytes = Vec::new();
    Value::Dictionary(job)
        .to_writer_xml(&mut bytes)
        .map_err(|_| UNSAFE)?;
    Ok(bytes)
}

pub(super) fn file(path: &Path, args: &[OsString], create: bool) -> Result<()> {
    let uid = user()?;
    let bridge = check(args)?;
    let mode = if bridge.system { "system" } else { "preview" };
    let label = format!("dev.devkey.tunnel.{mode}");
    if path.file_name().and_then(|x| x.to_str()) != Some(&format!("{label}.plist")) {
        return Err(
            "Use dev.devkey.tunnel.preview.plist or dev.devkey.tunnel.system.plist for the selected mode.",
        );
    }
    let parent = path.parent().ok_or(UNSAFE)?;
    let m = trusted(parent, uid)?;
    if !m.is_dir() || m.uid() != uid || m.mode() & 0o022 != 0 {
        return Err(UNSAFE);
    }
    let exe = env::current_exe()
        .map_err(|_| UNSAFE)?
        .canonicalize()
        .map_err(|_| UNSAFE)?;
    executable(&exe, uid)?;
    let bytes = render(&exe, args, &label)?;
    if create {
        if m.mode() & 0o7777 != 0o700
            || parent.starts_with(Path::new(&args[1]))
            || parent.starts_with(bridge.credentials.parent().ok_or(UNSAFE)?)
            || parent.components().any(|part| {
                ["LaunchAgents", "LaunchDaemons"].iter().any(|name| {
                    part.as_os_str()
                        .as_encoded_bytes()
                        .eq_ignore_ascii_case(name.as_bytes())
                })
            })
        {
            return Err(
                "Stage the agent in a separate private directory outside the plan and login folders.",
            );
        }
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(path)
            .map_err(|_| "Cannot create agent. Use a new file.")?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|_| UNSAFE)?;
    }
    if *PrivateFile::Agent.read(path, uid, 65536)? != bytes {
        return Err("Agent does not match this executable and plan.");
    }
    println!("Verified {label}. No job was loaded.");
    Ok(())
}
