//! A private disposable directory for compile checks and new local builds.
use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    io::Read,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::Path,
};

pub(crate) fn temporary<T>(build: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
    temporary_in(&env::temp_dir().canonicalize()?, build)
}

pub(crate) fn temporary_in<T>(base: &Path, build: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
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
