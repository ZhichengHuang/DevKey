//! Check the one archived app, not an arbitrary path named by its metadata.
use crate::xcode;
use anyhow::{Context, Result, ensure};
use sha1::{Digest, Sha1};
use std::{ffi::CString, fs, io, os::unix::ffi::OsStrExt, path::Path, process::Command};

fn directory(path: &Path) -> Result<()> {
    ensure!(path.symlink_metadata()?.is_dir(), "归档目录无效。");
    Ok(())
}
fn read(path: &Path) -> Result<Vec<u8>> {
    let m = path.symlink_metadata()?;
    ensure!(
        m.is_file() && (1..=4 * 1024 * 1024).contains(&m.len()),
        "归档文件无效。"
    );
    Ok(fs::read(path)?)
}
fn info(dir: &Path) -> Result<plist::Value> {
    Ok(plist::Value::from_reader(io::Cursor::new(read(
        &dir.join("Info.plist"),
    )?))?)
}
pub(super) fn verify(
    archive: &Path,
    mac: bool,
    bundle: &str,
    identity: &str,
    mut run: impl FnMut(Command) -> Result<()>,
) -> Result<()> {
    directory(archive)?;
    let products = archive.join("Products");
    directory(&products)?;
    let apps = products.join("Applications");
    directory(&apps)?;
    let mut entries = fs::read_dir(&apps)?;
    let entry = entries.next().context("归档缺少主应用。")??;
    let app = entry.path();
    ensure!(
        entries.next().is_none() && app.extension().is_some_and(|s| s == "app"),
        "需要单个应用归档。"
    );
    directory(&app)?;
    let metadata = info(archive)?;
    let props = metadata
        .as_dictionary()
        .and_then(|d| d.get("ApplicationProperties"))
        .and_then(|p| p.as_dictionary())
        .context("归档应用信息缺失。")?;
    let relative = app
        .strip_prefix(&products)?
        .to_str()
        .context("归档路径无效。")?;
    ensure!(
        props.get("ApplicationPath").and_then(|v| v.as_string()) == Some(relative)
            && props.get("CFBundleIdentifier").and_then(|v| v.as_string()) == Some(bundle),
        "归档元数据不匹配。"
    );
    let base = if mac {
        app.join("Contents")
    } else {
        app.clone()
    };
    directory(&base)?;
    let metadata = info(&base)?;
    let fields = metadata.as_dictionary().context("主应用信息无效。")?;
    ensure!(
        fields.get("CFBundleIdentifier").and_then(|v| v.as_string()) == Some(bundle)
            && fields
                .get("CFBundlePackageType")
                .and_then(|v| v.as_string())
                == Some("APPL")
            && fields.get("DTPlatformName").and_then(|v| v.as_string())
                == Some(if mac { "macosx" } else { "iphoneos" }),
        "主应用或目标平台不匹配。"
    );
    let mut check = xcode::clean("/usr/bin/codesign");
    check.args(["--verify", "--strict", "--deep"]).arg(&app);
    run(check)?;
    // Use a fresh directory to avoid accepting a stale or pre-created codesign0.
    crate::staging::temporary_in(archive.parent().unwrap(), |inspection| {
        let mut extract = xcode::clean("/usr/bin/codesign");
        extract
            .current_dir(inspection)
            .args(["--display", "--extract-certificates"])
            .arg(&app);
        run(extract)?;
        let leaf = read(&inspection.join("codesign0"))?;
        // security find-identity selects by this certificate fingerprint.
        ensure!(
            format!("{:X}", Sha1::digest(leaf)) == identity,
            "主应用的签名证书与预期不符。"
        );
        Ok(())
    })
}

// Never overwrite an archive created between the last check and publication.
pub(super) fn publish(from: &Path, to: &Path) -> Result<()> {
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both C strings live through the call. Same-volume no-replace rename.
    #[cfg(target_os = "macos")]
    let ret = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    #[cfg(target_os = "linux")]
    let ret = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if ret != 0 {
        return Err(io::Error::last_os_error()).context("无法独占保存归档。");
    }
    Ok(())
}
