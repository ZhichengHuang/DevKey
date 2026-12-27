//! Confirm that Xcode listed a test target in this build. Treat bundle
//! references as labels only. Never open paths or print data from a manifest.
use plist::Value;
use std::{
    fs::{self, File},
    io::{Cursor, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

const LIMIT: u64 = 8 * 1024 * 1024;

fn enabled(value: &Value) -> bool {
    value.as_dictionary().is_some_and(|d| {
        d.get("IsEnabled")
            .is_none_or(|flag| flag.as_boolean() == Some(true))
    })
}

fn target(value: &Value) -> bool {
    enabled(value)
        && value
            .as_dictionary()
            .and_then(|d| d.get("TestBundlePath"))
            .and_then(Value::as_string)
            .is_some_and(|path| path.ends_with(".xctest") && !path.chars().any(char::is_control))
}

fn listed(manifest: &Value) -> bool {
    let Some(root) = manifest.as_dictionary() else {
        return false;
    };
    // Test plans (format 2) can disable configurations. Do not fall back
    // to the older top-level layout when the plan is empty or malformed.
    if let Some(configs) = root.get("TestConfigurations") {
        return configs.as_array().is_some_and(|list| {
            list.iter().any(|config| {
                enabled(config)
                    && config
                        .as_dictionary()
                        .and_then(|d| d.get("TestTargets"))
                        .and_then(Value::as_array)
                        .is_some_and(|targets| targets.iter().any(target))
            })
        });
    }
    root.iter()
        .any(|(name, entry)| name != "__xctestrun_metadata__" && target(entry))
}

fn read_manifest(path: &Path) -> Option<Value> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.nlink() != 1 || meta.len() > LIMIT {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 != meta.len() {
        return None;
    }
    Value::from_reader(Cursor::new(bytes)).ok()
}

pub(super) fn confirmed(dir: &Path) -> bool {
    let mut products = dir.to_owned();
    for name in ["DerivedData", "Build", "Products"] {
        products.push(name);
        if !products.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return false;
        }
    }
    let Ok(entries) = fs::read_dir(products) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        path.extension().is_some_and(|ext| ext == "xctestrun")
            && entry.file_type().is_ok_and(|kind| kind.is_file())
            && read_manifest(&path).is_some_and(|value| listed(&value))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::staging;
    use std::os::unix::fs::symlink;

    fn example(path: &str) -> Value {
        Value::Dictionary(
            [("TestBundlePath".to_owned(), Value::String(path.into()))]
                .into_iter()
                .collect(),
        )
    }

    #[test]
    fn checks_enabled_test_targets_in_binary_and_xml_manifests() -> anyhow::Result<()> {
        staging::temporary(|dir| {
            let products = dir.join("DerivedData/Build/Products");
            fs::create_dir_all(&products)?;
            let file = products.join("Private Scheme.xctestrun");
            assert!(!confirmed(dir));
            let test = example("__TESTROOT__/Debug/Suite.xctest");
            let mut root = plist::Dictionary::new();
            root.insert("__xctestrun_metadata__".into(), test.clone());
            Value::Dictionary(root.clone()).to_file_xml(&file)?;
            assert!(!confirmed(dir));
            root.insert("Suite".into(), test.clone());
            Value::Dictionary(root.clone()).to_file_xml(&file)?;
            assert!(confirmed(dir));
            for (config, active, path, expected) in [
                (true, true, "__TESTHOST__/PlugIns/Suite.xctest", true),
                (false, true, "Suite.xctest", false),
                (true, false, "Suite.xctest", false),
                (true, true, "App.app", false),
            ] {
                let mut item = example(path);
                item.as_dictionary_mut()
                    .unwrap()
                    .insert("IsEnabled".into(), Value::Boolean(active));
                let mut plan = plist::Dictionary::new();
                plan.insert("IsEnabled".into(), Value::Boolean(config));
                plan.insert("TestTargets".into(), Value::Array(vec![item]));
                root.insert(
                    "TestConfigurations".into(),
                    Value::Array(vec![Value::Dictionary(plan)]),
                );
                Value::Dictionary(root.clone()).to_file_binary(&file)?;
                assert_eq!(confirmed(dir), expected);
            }
            Ok(())
        })
    }

    #[test]
    fn refuses_missing_invalid_oversized_and_redirected_test_manifests() -> anyhow::Result<()> {
        staging::temporary(|dir| {
            let products = dir.join("DerivedData/Build/Products");
            let file = products.join("Empty.xctestrun");
            let outside = dir.join("outside");
            fs::create_dir_all(&products)?;
            let mut root = plist::Dictionary::new();
            root.insert("Suite".into(), example("Suite.xctest"));
            Value::Dictionary(root).to_file_binary(&outside)?;
            symlink(&outside, &file)?;
            assert!(!confirmed(dir));
            fs::remove_file(&file)?;
            fs::hard_link(&outside, &file)?;
            assert!(!confirmed(dir));
            fs::remove_file(&file)?;
            fs::write(&file, b"invalid")?;
            assert!(!confirmed(dir));
            File::create(&file)?.set_len(LIMIT + 1)?;
            assert!(!confirmed(dir));
            fs::rename(&products, dir.join("elsewhere"))?;
            fs::copy(outside, dir.join("elsewhere/Valid.xctestrun"))?;
            symlink(dir.join("elsewhere"), &products)?;
            assert!(!confirmed(dir));
            Ok(())
        })
    }
}
