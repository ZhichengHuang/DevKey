//! Read-only comparison with the owner's previous private development build.
//! Only the newly built, independently verified application can be installed.
use super::*;
use std::os::unix::fs::MetadataExt;

const INVALID: &str = "Cannot verify the previous private development build. Keep the installed app and check the original build directory.";
const INCOMPATIBLE: &str = "Development signing or Keychain access differs. Keep the installed app and check the team, App ID prefix and Keychain group.";

#[derive(PartialEq)]
pub(super) struct Previous {
    app: PathBuf,
    executable: Vec<u8>,
    pub(super) marker: String,
}

fn marker_valid(marker: &str) -> bool {
    marker.len() == 35
        && marker.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 17 | 26) {
                c == b'-'
            } else {
                c.is_ascii_digit() || (b'A'..=b'F').contains(&c)
            }
        })
}

// The new plan is already checked against the current profile. Development
// APNs may be added or removed without changing the application's own group.
fn compatible(mut old: Value, mut new: Value) -> bool {
    for rights in [&mut old, &mut new] {
        let Some(d) = rights.as_dictionary_mut() else {
            return false;
        };
        if d.remove("aps-environment")
            .is_some_and(|p| p.as_string() != Some("development"))
            || d.get(DEBUG).and_then(Value::as_boolean) != Some(true)
            || d.len() != 4
            || d.get(TEAM)
                .and_then(Value::as_string)
                .is_none_or(|v| !distribution::valid_team(v))
        {
            return false;
        }
        let Some(app) = d.get(APP_ID).and_then(Value::as_string) else {
            return false;
        };
        if !matches!(d.get(GROUPS).and_then(Value::as_array).map(Vec::as_slice), Some([one]) if one.as_string()==Some(app))
        {
            return false;
        }
    }
    old == new
}

fn check_files(dir: &Path) -> Result<PathBuf> {
    let meta = fs::symlink_metadata(dir)?;
    let owner = unsafe { libc::geteuid() };
    ensure!(
        meta.is_dir() && meta.uid() == owner && meta.mode() & 0o077 == 0,
        INVALID
    );
    let app = dir.canonicalize()?.join("verify/Payload/DevKey.app");
    ensure!(app.canonicalize()? == app, INVALID);
    for name in ["DevKey", "Info.plist"] {
        let m = fs::symlink_metadata(app.join(name))?;
        ensure!(
            m.is_file() && m.nlink() == 1 && m.uid() == owner && m.mode() & 0o022 == 0,
            INVALID
        );
    }
    Ok(app)
}

fn signed(app: &Path, bundle: &str, team: &str) -> Result<()> {
    ensure!(distribution::valid_team(team), INVALID);
    validate_id(bundle)?;
    let requirement = format!(
        r#"-R=anchor apple generic and identifier "{bundle}" and certificate leaf[subject.OU] = "{team}""#
    );
    output(
        preflight::tool(SIGN)
            .args(["--verify", "--deep", "--strict", &requirement])
            .arg(app),
    )
    .context(INVALID)?;
    Ok(())
}

pub(super) fn read(dir: &Path, device: &Device) -> Result<Previous> {
    let team = device.settings.team.as_deref().context(INVALID)?;
    let bundle = &device.settings.id;
    let app = check_files(dir).context(INVALID)?;
    let executable = hash(&app)?;
    signed(&app, bundle, team)?;
    let data = Value::from_file(app.join("Info.plist"))
        .ok()
        .context(INVALID)?;
    let dict = data.as_dictionary().context(INVALID)?;
    info(dict, bundle, true).context(INVALID)?;
    let marker = dict
        .get(BUILD_KEY)
        .and_then(Value::as_string)
        .filter(|v| marker_valid(v))
        .context(INVALID)?
        .to_owned();
    let bytes = output(
        preflight::tool(SIGN)
            .args(["--display", "--entitlements", "-", "--xml"])
            .arg(&app),
    )
    .context(INVALID)?;
    let old = Value::from_reader_xml(bytes.as_slice())
        .ok()
        .context(INVALID)?;
    ensure!(compatible(old, device.plan.rights.clone()), INCOMPATIBLE);
    signed(&app, bundle, team)?;
    ensure!(
        check_files(dir)? == app && hash(&app)? == executable,
        INVALID
    );
    Ok(Previous {
        app,
        executable,
        marker,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upgrade_compares_own_group_and_all_rights_except_development_push() {
        let app = "OLDPREFIX1.org.example.devkey";
        let mut d = Dictionary::new();
        d.insert(APP_ID.into(), app.into());
        d.insert(TEAM.into(), "TEAM000001".into());
        d.insert(DEBUG.into(), true.into());
        d.insert(GROUPS.into(), Value::Array(vec![app.into()]));
        let old = Value::Dictionary(d.clone());
        d.insert("aps-environment".into(), "development".into());
        let push = Value::Dictionary(d.clone());
        assert!(compatible(old.clone(), push.clone()));
        assert!(compatible(push.clone(), old.clone()));
        for (key, value) in [
            (TEAM, "TEAM000002".into()),
            (DEBUG, false.into()),
            ("other", true.into()),
            ("aps-environment", "production".into()),
            (GROUPS, Value::Array(vec!["OLDPREFIX1.*".into()])),
        ] {
            let mut other = d.clone();
            other.insert(key.into(), value);
            assert!(!compatible(Value::Dictionary(other), push.clone()));
        }
        let replacement = "TEAM000001.org.example.devkey";
        d.insert(APP_ID.into(), replacement.into());
        d.insert(GROUPS.into(), Value::Array(vec![replacement.into()]));
        assert!(!compatible(old, Value::Dictionary(d)));
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn upgrade_refuses_an_unrelated_local_test_binary() {
        let test = env::current_exe().unwrap();
        assert!(signed(&test, "org.example.devkey", "TEAM000001").is_err());
    }
    #[test]
    fn upgrade_requires_four_exact_public_build_id_groups() {
        let id = "A0B10234-01234567-89ABCDEF-FEDCBA98";
        assert!(marker_valid(id));
        for value in [
            id.to_lowercase(),
            id.replace('-', "_"),
            id.replace("89AB", "8ZAB"),
            id[..34].into(),
            format!("{id} "),
        ] {
            assert!(!marker_valid(&value));
        }
    }
}
