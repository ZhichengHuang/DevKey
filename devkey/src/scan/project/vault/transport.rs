//! Bounded CLI pipes shared by the local vault adapters.
//! Callers choose the executable, arguments and environment before entering here.
use super::*;
use std::{
    os::fd::{AsRawFd, RawFd},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const MAX_OUTPUT: usize = 2 * 1024 * 1024;
const CHECK: &str = "Vault CLI output unavailable, failed or over budget.";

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
