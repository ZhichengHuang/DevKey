//! Pause records are local preview policy. Only the service lock holder
//! writes them. If interrupted during resume the union keeps the pause.
use crate::{
    server_lock,
    storage::{private_file, write},
};
use anyhow::{Result, ensure};
use devkey_protocol::grant::name;
use std::{collections::BTreeSet, fs::File, path::Path};

const FILES: [&str; 2] = [
    "paused-environments.json",
    "paused-environments.mirror.json",
];
// Reserve space for active grants in the bounded encrypted inbox.
const MAX_NAMES: usize = 128;
const LIMIT: u64 = 16 * 1024;
type Names = BTreeSet<String>;

fn read(home: &Path, file: &str) -> Result<Option<Names>> {
    let Some(bytes) = private_file(&home.join(file), LIMIT)? else {
        return Ok(None);
    };
    let names: Names = serde_json::from_slice(&bytes)?;
    ensure!(
        names.len() <= MAX_NAMES && names.iter().all(|n| name(n)),
        "invalid paused environment"
    );
    Ok(Some(names))
}

fn commit(home: &Path, names: &Names) -> Result<()> {
    let bytes = serde_json::to_vec(names)?;
    ensure!(
        names.len() <= MAX_NAMES && bytes.len() as u64 <= LIMIT,
        "pause registry full"
    );
    for file in FILES {
        write(home, file, &bytes)?;
    }
    for file in FILES {
        ensure!(
            read(home, file)?.as_ref() == Some(names),
            "pause verification failed"
        );
    }
    Ok(())
}

pub(crate) fn offline_history(home: &Path) -> Result<Option<Names>> {
    let first = read(home, FILES[0])?;
    ensure!(first == read(home, FILES[1])?, "inconsistent pause history");
    Ok(first)
}

pub fn load(home: &Path) -> Result<Names> {
    let a = read(home, FILES[0])?;
    let b = read(home, FILES[1])?;
    if a == b {
        return Ok(a.unwrap_or_default());
    }
    let all = a.into_iter().chain(b).flatten().collect();
    commit(home, &all)?;
    Ok(all)
}

pub fn pause(home: &Path, env: &str) -> Result<()> {
    ensure!(name(env), "invalid environment");
    let mut names = load(home)?;
    if names.insert(env.to_owned()) {
        commit(home, &names)?;
    } else {
        File::open(home)?.sync_all()?;
    }
    Ok(())
}

pub fn resume(home: &Path, env: &str) -> Result<()> {
    ensure!(name(env), "invalid environment");
    let _lock = server_lock(home, false)?;
    let mut names = load(home)?;
    ensure!(names.remove(env), "environment not paused");
    commit(home, &names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::DirBuilderExt};
    #[test]
    fn interrupted_resume_retains_the_pause_and_preserves_other_names() -> Result<()> {
        let home = std::env::temp_dir().join(crate::random());
        fs::DirBuilder::new().mode(0o700).create(&home)?;
        pause(&home, "demo")?;
        pause(&home, "other")?;
        write(&home, FILES[0], br#"["other"]"#)?;
        let both = load(&home)?;
        assert!(both.contains("demo") && both.contains("other"));
        assert_eq!(read(&home, FILES[0])?, read(&home, FILES[1])?);
        resume(&home, "demo")?;
        assert_eq!(load(&home)?, Names::from(["other".to_string()]));
        let mut names = Names::new();
        for i in 0..=MAX_NAMES {
            names.insert(format!("test-{i}"));
        }
        assert!(commit(&home, &names).is_err());
        assert_eq!(load(&home)?, Names::from(["other".to_string()]));
        write(&home, FILES[1], &serde_json::to_vec(&names)?)?;
        assert!(load(&home).is_err());
        fs::remove_dir_all(home)?;
        Ok(())
    }
}
