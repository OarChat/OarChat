use tokio::process::Command;

/// Configures a spawned agent/shell command in its own OS process group so that
/// archiving or cancelling a Pilot workspace cleanly tears down the entire
/// process tree (including nested `cargo`, `vite`, or MCP child processes).
pub fn configure_isolated_process_group(cmd: &mut Command) {
    #[cfg(unix)]
    {
        cmd.process_group(0);
    }
    #[cfg(not(unix))]
    {
        let _ = cmd;
    }
}

/// Sends SIGTERM to the entire process group, followed by SIGKILL after `grace_ms`
/// if the leader is still alive.
pub async fn terminate_process_group(pid: u32, grace_ms: u64) {
    #[cfg(unix)]
    {
        let pgid = -(pid as libc::pid_t);
        unsafe {
            libc::kill(pgid, libc::SIGTERM);
        }
        tokio::time::sleep(std::time::Duration::from_millis(grace_ms)).await;
        unsafe {
            if libc::kill(pgid, 0) == 0 {
                libc::kill(pgid, libc::SIGKILL);
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (pid, grace_ms);
    }
}
