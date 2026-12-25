//! Shared by the standalone grant and tunnel CLIs. Only display a
//! locally rendered QR on the caller's private foreground terminal.
use qrcodegen::QrCode;
use std::{
    env,
    io::{self, IsTerminal, Read, Write},
};
type Result<T> = std::result::Result<T, &'static str>;

use super::TTY;
const INK: &str = "\x1b[0;38;2;0;0;0;48;2;255;255;255m";
const RESET: &str = "\x1b[0m";

pub(crate) fn terminal() -> Result<(usize, usize)> {
    if !io::stdin().is_terminal() {
        return Err(TTY);
    }
    foreground(libc::STDIN_FILENO)
}

// A paid request reads its prompt from a pipe. Use only a foreground
// terminal shared by both output streams for the optional locator.
pub(super) fn foreground(peer: libc::c_int) -> Result<(usize, usize)> {
    if !io::stdout().is_terminal()
        || [
            "SSH_CONNECTION",
            "SSH_TTY",
            "SSH_CLIENT",
            "CODEX_THREAD_ID",
            "CODEX_CI",
            "CI",
        ]
        .iter()
        .any(|k| env::var_os(k).is_some())
        || !env::var("TERM").is_ok_and(|v| !v.is_empty() && v != "dumb")
    {
        return Err(TTY);
    }
    // SAFETY: both descriptors are borrowed standard streams. The ioctl
    // fills one writable winsize. fstat fills each stat before it is read.
    unsafe {
        let mut input: libc::stat = std::mem::zeroed();
        let mut output: libc::stat = std::mem::zeroed();
        let mut size: libc::winsize = std::mem::zeroed();
        if libc::tcgetpgrp(peer) != libc::getpgrp()
            || libc::fstat(peer, &mut input) != 0
            || libc::fstat(1, &mut output) != 0
            || input.st_rdev != output.st_rdev
            || libc::ioctl(1, libc::TIOCGWINSZ, &mut size) != 0
        {
            return Err(TTY);
        }
        Ok((size.ws_col.into(), size.ws_row.into()))
    }
}

// Two square modules per cell, black foreground on white, including the
// quiet zone. The last row gets an extra white half-cell for odd QR sizes.
pub(crate) fn cells(qr: &QrCode) -> String {
    let height = (qr.size() as usize + 8).div_ceil(2);
    let mut screen = String::new();
    for row in 0..height {
        screen.push_str(INK);
        let y = row as i32 * 2 - 4;
        for x in -4..qr.size() + 4 {
            screen.push(match (qr.get_module(x, y), qr.get_module(x, y + 1)) {
                (false, false) => ' ',
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
            });
        }
        screen.push_str(RESET);
        screen.push_str("\r\n");
    }
    screen
}

pub(super) fn display(screen: &str, seconds: u64) -> Result<()> {
    let mut out = io::stdout().lock();
    // Make Ctrl-C interrupt poll and let the normal exit path restore the
    // screen. The single-purpose CLI exits immediately after display.
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    static STOP: AtomicBool = AtomicBool::new(false);
    extern "C" fn interrupt(_: libc::c_int) {
        STOP.store(true, Ordering::Relaxed);
    }
    // SAFETY: initialized sigaction with an empty mask and a signal-safe
    // C handler. Install it only after all helper processes have exited.
    let previous = unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = interrupt as *const () as libc::sighandler_t;
        libc::sigemptyset(&mut action.sa_mask);
        if libc::sigaction(libc::SIGINT, &action, &mut old) != 0 {
            return Err(TTY);
        }
        old
    };
    let shown = (|| -> io::Result<()> {
        write!(out, "\x1b[?1049h\x1b[2J\x1b[H{screen}")?;
        out.flush()?;
        let mut fd = libc::pollfd {
            fd: 0,
            events: libc::POLLIN,
            revents: 0,
        };
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(seconds) {
            if STOP.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            // SAFETY: one initialized pollfd for the terminal checked above.
            match unsafe { libc::poll(&mut fd, 1, 200) } {
                0 => continue,
                1 if fd.revents == libc::POLLIN => {
                    return io::stdin().read(&mut [0; 4096]).map(|_| ());
                }
                _ => return Err(io::Error::last_os_error()),
            }
        }
        Ok(())
    })();
    let restored = write!(out, "{RESET}\x1b[2J\x1b[H\x1b[?1049l")
        .and_then(|_| out.flush())
        .map_err(|_| TTY);
    // SAFETY: restore the disposition returned above.
    unsafe {
        libc::sigaction(libc::SIGINT, &previous, std::ptr::null_mut());
    }
    restored?;
    shown.map_err(|_| TTY)
}

#[cfg(test)]
pub(super) fn decode(screen: &str) -> (usize, String) {
    let mut pixels = Vec::new();
    for line in screen.lines().take_while(|s| s.starts_with(INK)) {
        let cells = line.strip_prefix(INK).unwrap().strip_suffix(RESET).unwrap();
        for top in [true, false] {
            pixels.push(
                cells
                    .chars()
                    .map(|c| match c {
                        ' ' => false,
                        '█' => true,
                        '▀' => top,
                        '▄' => !top,
                        _ => panic!(),
                    })
                    .collect::<Vec<_>>(),
            );
        }
    }
    let n = pixels[0].len();
    assert_eq!(pixels.len(), n + 1);
    assert!(pixels.iter().all(|row| row.len() == n));
    let mut img =
        rqrr::PreparedImage::prepare_from_bitmap(n * 4, (n + 1) * 4, |x, y| pixels[y / 4][x / 4]);
    let grids = img.detect_grids();
    assert_eq!(grids.len(), 1);
    let (_, url) = grids[0].decode().unwrap();
    (n, url)
}
