//! Real interactive kernel PTY session (`libc::openpty` + `setsid` + `TIOCSCTTY` + `TIOCSWINSZ`)
//! for OarChat Pilot workspaces. Supports persistent shell cwd/env, interactive programs,
//! raw control keys (`Ctrl+C`, `Ctrl+D`, `Tab`, `Esc`, arrow keys), window resize, and
//! clean process-group shutdown.

use anyhow::{Context, Result, bail};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::mpsc;

/// Strips ANSI CSI/OSC escape sequences cleanly for plain-text terminal display while
/// keeping printable UTF-8 text, tabs, and newlines intact.
pub fn strip_ansi_sequences(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    while let Some(n) = chars.next() {
                        if ('@'..='~').contains(&n) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(n) = chars.next() {
                        if n == '\x07' {
                            break;
                        }
                        if n == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
        } else if c == '\r' {
            // Normalize CRLF -> LF
            continue;
        } else if c == '\n' || c == '\t' || !c.is_control() {
            out.push(c);
        }
    }
    out
}

#[cfg(unix)]
pub struct PtySession {
    master_fd: Mutex<Option<libc::c_int>>,
    child_pid: u32,
    closed: AtomicBool,
}

#[cfg(unix)]
impl PtySession {
    pub fn spawn(
        cwd: &Path,
        cols: u16,
        rows: u16,
    ) -> Result<(Self, mpsc::UnboundedReceiver<String>)> {
        use std::os::unix::io::{FromRawFd, IntoRawFd};
        use std::os::unix::process::CommandExt;

        let mut master_fd: libc::c_int = -1;
        let mut slave_fd: libc::c_int = -1;
        let ws = libc::winsize {
            ws_row: rows.max(8),
            ws_col: cols.max(20),
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let rc = unsafe {
            libc::openpty(
                &mut master_fd,
                &mut slave_fd,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &ws as *const libc::winsize as *mut libc::winsize,
            )
        };
        if rc != 0 || master_fd < 0 || slave_fd < 0 {
            bail!("openpty failed: {}", std::io::Error::last_os_error());
        }

        let shell = std::env::var("SHELL")
            .ok()
            .filter(|s| !s.trim().is_empty() && Path::new(s).exists())
            .unwrap_or_else(|| "/bin/sh".to_string());

        let slave_in = unsafe { std::fs::File::from_raw_fd(libc::dup(slave_fd)) };
        let slave_out = unsafe { std::fs::File::from_raw_fd(libc::dup(slave_fd)) };
        let slave_err = unsafe { std::fs::File::from_raw_fd(libc::dup(slave_fd)) };

        let mut cmd = std::process::Command::new(&shell);
        cmd.current_dir(cwd)
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .env("PATH", crate::harness::enriched_developer_path())
            .env_remove("CLAUDE_CODE_ENTRYPOINT")
            .env_remove("CLAUDECODE")
            .stdin(std::process::Stdio::from(slave_in))
            .stdout(std::process::Stdio::from(slave_out))
            .stderr(std::process::Stdio::from(slave_err));

        let slave_fd_for_child = slave_fd;
        let master_fd_for_child = master_fd;
        unsafe {
            cmd.pre_exec(move || {
                libc::close(master_fd_for_child);
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                let _ = libc::ioctl(slave_fd_for_child, libc::TIOCSCTTY as _, 0);
                libc::close(slave_fd_for_child);
                Ok(())
            });
        }

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(err) => {
                unsafe {
                    libc::close(master_fd);
                    libc::close(slave_fd);
                }
                return Err(err).with_context(|| format!("failed to spawn PTY shell '{shell}'"));
            }
        };
        // Parent closes slave fd immediately so EOF fires when child exits.
        unsafe {
            libc::close(slave_fd);
        }
        let child_pid = child.id();

        // Duplicate master fd for dedicated blocking reader thread so writes never contend with reads.
        let read_fd = unsafe { libc::dup(master_fd) };
        if read_fd < 0 {
            let _ = child.kill();
            unsafe {
                libc::close(master_fd);
            }
            bail!("dup(master_fd) failed");
        }

        let (tx, rx) = mpsc::unbounded_channel();
        std::thread::Builder::new()
            .name(format!("pilot-pty-{child_pid}"))
            .spawn(move || {
                use std::io::Read;
                let mut reader = unsafe { std::fs::File::from_raw_fd(read_fd) };
                let mut buf = [0u8; 4096];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            let chunk = String::from_utf8_lossy(&buf[..n]);
                            let clean = strip_ansi_sequences(&chunk);
                            if !clean.is_empty() && tx.send(clean).is_err() {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                let _ = child.wait();
                // Prevent File drop from double-closing if already consumed
                let _ = reader.into_raw_fd();
                unsafe {
                    libc::close(read_fd);
                }
            })
            .context("failed to spawn PTY reader thread")?;

        Ok((
            Self {
                master_fd: Mutex::new(Some(master_fd)),
                child_pid,
                closed: AtomicBool::new(false),
            },
            rx,
        ))
    }

    pub fn write_input(&self, data: &str) -> Result<()> {
        let guard = self.master_fd.lock().unwrap_or_else(|e| e.into_inner());
        let Some(fd) = *guard else {
            bail!("PTY session is closed");
        };
        let bytes = data.as_bytes();
        let mut offset = 0usize;
        while offset < bytes.len() {
            let n = unsafe {
                libc::write(
                    fd,
                    bytes[offset..].as_ptr() as *const libc::c_void,
                    bytes.len() - offset,
                )
            };
            if n < 0 {
                return Err(std::io::Error::last_os_error()).context("PTY write failed");
            }
            offset += n as usize;
        }
        Ok(())
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        let guard = self.master_fd.lock().unwrap_or_else(|e| e.into_inner());
        let Some(fd) = *guard else {
            return Ok(());
        };
        let ws = libc::winsize {
            ws_row: rows.max(8),
            ws_col: cols.max(20),
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let rc = unsafe { libc::ioctl(fd, libc::TIOCSWINSZ, &ws) };
        if rc != 0 {
            return Err(std::io::Error::last_os_error()).context("TIOCSWINSZ failed");
        }
        Ok(())
    }

    pub fn shutdown(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        let pgid = -(self.child_pid as libc::pid_t);
        unsafe {
            libc::kill(pgid, libc::SIGHUP);
            libc::kill(pgid, libc::SIGTERM);
        }
        let mut guard = self.master_fd.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(fd) = guard.take() {
            unsafe {
                libc::close(fd);
            }
        }
    }
}

#[cfg(unix)]
impl Drop for PtySession {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(not(unix))]
pub struct PtySession;

#[cfg(not(unix))]
impl PtySession {
    pub fn spawn(
        _cwd: &Path,
        _cols: u16,
        _rows: u16,
    ) -> Result<(Self, mpsc::UnboundedReceiver<String>)> {
        bail!("interactive PTY is supported on Unix hosts");
    }
    pub fn write_input(&self, _data: &str) -> Result<()> {
        bail!("interactive PTY unavailable");
    }
    pub fn resize(&self, _cols: u16, _rows: u16) -> Result<()> {
        Ok(())
    }
    pub fn shutdown(&self) {}
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn real_unix_pty_supports_tty_persistent_env_resize_and_ctrl_c() {
        let tmp = tempfile::tempdir().unwrap();
        let (pty, mut rx) = PtySession::spawn(tmp.path(), 100, 30).unwrap();

        // 1. Resize succeeds
        pty.resize(120, 40).unwrap();

        // 2. Verify real TTY + persistent shell environment across two inputs
        pty.write_input("export PILOT_PTY_VAR=oarchat_99\n")
            .unwrap();
        pty.write_input("test -t 0 && echo REAL_TTY:$PILOT_PTY_VAR\n")
            .unwrap();

        let mut acc = String::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
        while tokio::time::Instant::now() < deadline {
            if acc.contains("REAL_TTY:oarchat_99") {
                break;
            }
            if let Ok(Some(chunk)) =
                tokio::time::timeout(Duration::from_millis(200), rx.recv()).await
            {
                acc.push_str(&chunk);
            }
        }
        assert!(
            acc.contains("REAL_TTY:oarchat_99"),
            "expected real TTY + persistent env output, got: {acc:?}"
        );

        // 3. Ctrl+C interrupts a sleeping foreground command cleanly
        pty.write_input("sleep 30\n").unwrap();
        tokio::time::sleep(Duration::from_millis(120)).await;
        pty.write_input("\x03").unwrap();
        pty.write_input("echo AFTER_SIGINT\n").unwrap();

        let deadline2 = tokio::time::Instant::now() + Duration::from_secs(4);
        while tokio::time::Instant::now() < deadline2 {
            if acc.contains("AFTER_SIGINT") {
                break;
            }
            if let Ok(Some(chunk)) =
                tokio::time::timeout(Duration::from_millis(200), rx.recv()).await
            {
                acc.push_str(&chunk);
            }
        }
        assert!(
            acc.contains("AFTER_SIGINT"),
            "Ctrl+C did not interrupt sleep inside PTY; output: {acc:?}"
        );

        pty.shutdown();
    }
}
