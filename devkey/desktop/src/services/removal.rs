//! Keep the original control connection through bridge removal. A second
//! connection might reach a new authority without the original stop latch.
use super::{Result, State, maintenance};
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    time::Duration,
};

const LOST: &str =
    "无法复核原授权服务的停止状态，已取消注销授权服务。手机桥可能已停用，请重新检查服务和网络。";
const RECOVERY: &str = "无法确认网络已恢复，已取消注销授权服务。请保留恢复记录并核对网络。";
const LIMIT: u64 = 256 * 1024;

fn socket(home: &Path) -> Result<(u64, u64)> {
    let meta = fs::symlink_metadata(home.join("control.sock")).map_err(|_| LOST)?;
    if !meta.file_type().is_socket() {
        return Err(LOST.into());
    }
    Ok((meta.dev(), meta.ino()))
}

struct Session {
    peer: BufReader<UnixStream>,
    id: (u64, u64),
}

impl Session {
    fn verify(&mut self, home: &Path, system: bool, stop: bool) -> Result<()> {
        if socket(home)? != self.id {
            return Err(LOST.into());
        }
        let kind = if stop { "stop" } else { "status" };
        let stream = self.peer.get_mut();
        stream
            .set_read_timeout(Some(Duration::from_secs(if stop { 45 } else { 7 })))
            .map_err(|_| LOST)?;
        writeln!(stream, "{{\"kind\":\"{kind}\"}}").map_err(|_| LOST)?;
        let mut line = Vec::new();
        (&mut self.peer)
            .take(LIMIT)
            .read_until(b'\n', &mut line)
            .map_err(|_| LOST)?;
        if line.last() != Some(&b'\n') || !self.peer.buffer().is_empty() || socket(home)? != self.id
        {
            return Err(LOST.into());
        }
        let reply: Value = serde_json::from_slice(&line).map_err(|_| LOST)?;
        let envelope = reply.as_object().filter(|v| v.len() == 1).ok_or(LOST)?;
        maintenance::verify_stop(envelope.get("result").ok_or(LOST)?, system)
    }
}

pub(super) fn prepare(
    home: PathBuf,
    system: bool,
    state: State,
) -> Result<impl FnOnce() -> Result<()>> {
    // Pending approval may have no running helper yet. Never downgrade a
    // failed exchange or lost connection to this absent-at-both-ends case.
    let mut session = if state == State::Approval && maintenance::absent(&home, "control.sock") {
        None
    } else {
        let id = socket(&home)?;
        let stream = UnixStream::connect(home.join("control.sock")).map_err(|_| LOST)?;
        stream
            .set_write_timeout(Some(Duration::from_secs(7)))
            .map_err(|_| LOST)?;
        let mut session = Session {
            peer: BufReader::new(stream),
            id,
        };
        session.verify(&home, system, true)?;
        Some(session)
    };
    if !maintenance::absent(&home, "pending-network.json") {
        return Err(RECOVERY.into());
    }
    Ok(move || {
        if let Some(peer) = &mut session {
            peer.verify(&home, system, false)?;
        } else if !maintenance::absent(&home, "control.sock") {
            return Err(LOST.into());
        }
        if !maintenance::absent(&home, "pending-network.json") {
            return Err(RECOVERY.into());
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests;
