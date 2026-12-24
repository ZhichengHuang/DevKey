//! Populate normal compiler caches with the production target and check
//! the staged layout. The temporary app is never an input to a later build.
use anyhow::{Context, Result, bail, ensure};
use std::{
    env, fs,
    io::Read,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::Path,
};

#[derive(Clone, Copy)]
pub(super) enum Target {
    Mac,
    Iphone,
}

impl Target {
    pub(super) fn parse(name: &str) -> Result<Self> {
        match name {
            "mac" => Ok(Self::Mac),
            "iphone" => Ok(Self::Iphone),
            _ => bail!("expected mac or iphone"),
        }
    }
}

fn temporary(build: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let base = env::temp_dir().canonicalize()?;
    let mut bytes = [0; 16];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let dir = base.join(format!(
        "devkey-prebuild-{:032x}",
        u128::from_be_bytes(bytes)
    ));
    fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let original = dir.symlink_metadata()?;
    let result = build(&dir);
    // Do not clean a replacement, even when the build failed.
    let after = dir
        .symlink_metadata()
        .context("prebuild directory unavailable")?;
    ensure!(
        after.is_dir() && original.ino() == after.ino() && original.dev() == after.dev(),
        "prebuild directory changed"
    );
    fs::remove_dir_all(&dir).context("could not clean temporary prebuild")?;
    result
}

pub(super) fn run(root: &Path, target: Target) -> Result<()> {
    temporary(|dir| match target {
        Target::Mac => crate::build_mac(root, dir, true).map(|_| ()),
        Target::Iphone => crate::ios::prebuild(root, dir),
    })?;
    let name = match target {
        Target::Mac => "mac",
        Target::Iphone => "iphone",
    };
    println!(
        "prebuild {name} passed (temporary app removed, no developer signing or installation)"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_staging_is_fresh_and_cleaned_after_success_or_failure() -> Result<()> {
        let mut paths = Vec::new();
        for fail in [false, true] {
            let result = temporary(|dir| {
                paths.push(dir.to_owned());
                let m = dir.symlink_metadata()?;
                assert_eq!(m.mode() & 0o777, 0o700);
                assert_eq!(fs::read_dir(dir)?.count(), 0);
                fs::create_dir(dir.join("DevKey.app"))?;
                fs::write(dir.join("DevKey.app/Info.plist"), b"fixture")?;
                ensure!(!fail, "simulated build failure");
                Ok(())
            });
            assert_eq!(result.is_err(), fail);
            assert!(!paths.last().unwrap().try_exists()?);
        }
        assert_ne!(paths[0], paths[1]);
        Ok(())
    }
}
