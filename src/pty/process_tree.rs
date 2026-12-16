//! Cross-platform PTY process-tree termination helpers.
//!
//! - **Unix (macOS / Linux):** snapshots the PTY foreground process group (`tcgetpgrp`) and
//!   all descendant processes/process groups of the shell session before signaling, then sends
//!   `SIGHUP` (+ `SIGCONT`), waits briefly for clean exit, escalates to `SIGTERM`, and finally
//!   `SIGKILL` so dev servers (`yarn dev`, `node`, `vite`, etc.) never outlive a closed tab or window.
//! - **Windows:** attaches each spawned shell process to a Win32 Job Object configured with
//!   `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK`, ensuring the entire
//!   child process tree terminates atomically on tab close, window close, or app crash.

#[cfg(all(unix, test))]
pub(crate) use unix_impl::is_pid_alive;
#[cfg(unix)]
pub(crate) use unix_impl::{escalate_and_reap, snapshot_unix_targets};

#[cfg(all(windows, test))]
pub(crate) use win_impl::is_pid_alive;
#[cfg(windows)]
pub(crate) use win_impl::WinProcessJob;

#[cfg(any(unix, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProcEntry {
    pid: i32,
    ppid: i32,
    pgid: i32,
    sid: Option<i32>,
}

/// Pure-Rust parser for `ps -axo pid=,ppid=,pgid=` output (macOS / BSD / fallback Unix).
#[cfg(any(all(unix, not(target_os = "linux")), test))]
fn parse_ps_output(output: &str) -> Vec<ProcEntry> {
    let mut entries = Vec::new();
    for line in output.lines() {
        let mut parts = line.split_whitespace();
        let (Some(pid_s), Some(ppid_s), Some(pgid_s)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let (Ok(pid), Ok(ppid), Ok(pgid)) = (
            pid_s.parse::<i32>(),
            ppid_s.parse::<i32>(),
            pgid_s.parse::<i32>(),
        ) else {
            continue;
        };
        if pid > 1 {
            entries.push(ProcEntry {
                pid,
                ppid,
                pgid,
                sid: None,
            });
        }
    }
    entries
}

/// Pure-Rust parser for a Linux `/proc/<pid>/stat` line.
///
/// Format: `<pid> (<comm>) <state> <ppid> <pgrp> <session> ...`
/// Uses `rfind(')')` because `<comm>` may contain spaces or parentheses.
#[cfg(any(target_os = "linux", test))]
fn parse_proc_stat_line(line: &str) -> Option<ProcEntry> {
    let open = line.find('(')?;
    let close = line.rfind(')')?;
    if close <= open {
        return None;
    }
    let pid = line[..open].trim().parse::<i32>().ok()?;
    let rest = line.get(close + 1..)?;
    let mut fields = rest.split_whitespace();
    let _state = fields.next()?;
    let ppid = fields.next()?.parse::<i32>().ok()?;
    let pgid = fields.next()?.parse::<i32>().ok()?;
    let sid = fields.next()?.parse::<i32>().ok()?;
    if pid <= 1 {
        return None;
    }
    Some(ProcEntry {
        pid,
        ppid,
        pgid,
        sid: Some(sid),
    })
}

/// Collect all target process groups and descendant PIDs rooted at `shell_pid` (and/or `fg_pgid`)
/// while strictly excluding PIDs `<= 1`, `self_pid`, and `self_pgid`.
#[cfg(any(unix, test))]
fn collect_unix_targets_from_table(
    entries: &[ProcEntry],
    shell_pid: Option<i32>,
    fg_pgid: Option<i32>,
    self_pid: i32,
    self_pgid: i32,
) -> (Vec<i32>, Vec<i32>) {
    let mut pgids: Vec<i32> = Vec::new();
    let mut pids: Vec<i32> = Vec::new();

    let push_safe_pgid = |list: &mut Vec<i32>, pgid: i32| {
        if pgid > 1 && pgid != self_pgid && pgid != self_pid && !list.contains(&pgid) {
            list.push(pgid);
        }
    };
    let push_safe_pid = |list: &mut Vec<i32>, pid: i32| {
        if pid > 1 && pid != self_pid && !list.contains(&pid) {
            list.push(pid);
        }
    };

    // Prioritize foreground process group first so active jobs (e.g. `yarn dev`) are signaled right away.
    if let Some(pg) = fg_pgid {
        push_safe_pgid(&mut pgids, pg);
    }

    // BFS over parent->child relationships plus matching session ID / foreground PGID.
    let mut frontier: Vec<i32> = Vec::new();
    if let Some(spid) = shell_pid {
        if spid > 1 && spid != self_pid {
            frontier.push(spid);
        }
    }

    // Seed with processes already in the shell's session or foreground process group.
    for entry in entries {
        let in_session = shell_pid.is_some_and(|spid| entry.sid == Some(spid));
        let in_fg_pgid = fg_pgid.is_some_and(|pg| pg > 1 && entry.pgid == pg);
        let in_shell_pgid = shell_pid.is_some_and(|spid| spid > 1 && entry.pgid == spid);
        if (in_session || in_fg_pgid || in_shell_pgid)
            && entry.pid != self_pid
            && !frontier.contains(&entry.pid)
        {
            frontier.push(entry.pid);
        }
    }

    let mut idx = 0;
    while idx < frontier.len() {
        let parent = frontier[idx];
        idx += 1;
        for entry in entries {
            if entry.ppid == parent && entry.pid != self_pid && !frontier.contains(&entry.pid) {
                frontier.push(entry.pid);
            }
        }
    }

    // Record descendant PGIDs and PIDs (excluding the shell itself first, then adding shell last).
    for &pid in &frontier {
        if Some(pid) == shell_pid {
            continue;
        }
        push_safe_pid(&mut pids, pid);
        if let Some(entry) = entries.iter().find(|e| e.pid == pid) {
            push_safe_pgid(&mut pgids, entry.pgid);
        }
    }

    if let Some(spid) = shell_pid {
        push_safe_pgid(&mut pgids, spid);
        push_safe_pid(&mut pids, spid);
    }

    (pgids, pids)
}

#[cfg(unix)]
#[allow(unsafe_code)]
mod unix_impl {
    #[cfg(not(target_os = "linux"))]
    use std::process::{Command, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};

    use portable_pty::Child;

    use super::{collect_unix_targets_from_table, ProcEntry};

    const SIGHUP: i32 = 1;
    const SIGKILL: i32 = 9;
    const SIGTERM: i32 = 15;
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    const SIGCONT: i32 = 19;
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    )))]
    const SIGCONT: i32 = 18;

    const EPERM: i32 = 1;

    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
        fn getpgrp() -> i32;
    }

    /// Snapshot of Unix process groups and descendant PIDs belonging to a PTY session.
    #[derive(Debug, Clone, Default)]
    pub(crate) struct UnixTerminationTargets {
        pgids: Vec<i32>,
        pids: Vec<i32>,
    }

    impl UnixTerminationTargets {
        pub(crate) fn is_empty(&self) -> bool {
            self.pgids.is_empty() && self.pids.is_empty()
        }

        /// Send `SIGHUP` followed by `SIGCONT` (waking any Ctrl+Z stopped jobs) to all targets.
        pub(crate) fn send_hangup(&self) {
            self.signal_all(SIGHUP);
            self.signal_all(SIGCONT);
        }

        fn signal_all(&self, sig: i32) {
            for &pgid in &self.pgids {
                if pgid > 1 {
                    // SAFETY: `pgid > 1` guarantees `-pgid < -1`, targeting only that process group.
                    unsafe {
                        let _ = kill(-pgid, sig);
                    }
                }
            }
            for &pid in &self.pids {
                if pid > 1 {
                    // SAFETY: `pid > 1` targets only that specific process ID.
                    unsafe {
                        let _ = kill(pid, sig);
                    }
                }
            }
        }

        pub(crate) fn prune_exited(&mut self) {
            self.pgids.retain(|&pgid| is_target_alive(-pgid));
            self.pids.retain(|&pid| is_target_alive(pid));
        }
    }

    fn is_target_alive(target: i32) -> bool {
        if target == 0 || target == 1 || target == -1 {
            return false;
        }
        // SAFETY: signal 0 performs only an existence/permission check without delivering a signal.
        let res = unsafe { kill(target, 0) };
        if res == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() == Some(EPERM)
    }

    #[cfg(test)]
    pub(crate) fn is_pid_alive(pid: i32) -> bool {
        pid > 1 && is_target_alive(pid)
    }

    #[cfg(target_os = "linux")]
    fn list_process_table() -> Vec<ProcEntry> {
        let Ok(dir) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        let mut entries = Vec::new();
        for entry in dir.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if !name_str.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let stat_path = entry.path().join("stat");
            if let Ok(contents) = std::fs::read_to_string(stat_path) {
                if let Some(proc_entry) = super::parse_proc_stat_line(&contents) {
                    entries.push(proc_entry);
                }
            }
        }
        entries
    }

    #[cfg(not(target_os = "linux"))]
    fn list_process_table() -> Vec<ProcEntry> {
        let Ok(output) = Command::new("/bin/ps")
            .args(["-axo", "pid=,ppid=,pgid="])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        else {
            return Vec::new();
        };
        if !output.status.success() {
            return Vec::new();
        }
        super::parse_ps_output(&String::from_utf8_lossy(&output.stdout))
    }

    /// Snapshot all Unix process groups and descendant PIDs for a PTY session before killing it.
    pub(crate) fn snapshot_unix_targets(
        shell_pid: Option<u32>,
        fg_pgid: Option<i32>,
    ) -> UnixTerminationTargets {
        let self_pid = i32::try_from(std::process::id()).unwrap_or(0);
        // SAFETY: `getpgrp()` takes no arguments and always succeeds.
        let self_pgid = unsafe { getpgrp() };
        let shell_pid_i32 = shell_pid.and_then(|p| i32::try_from(p).ok());
        let entries = list_process_table();
        let (pgids, pids) =
            collect_unix_targets_from_table(&entries, shell_pid_i32, fg_pgid, self_pid, self_pgid);
        UnixTerminationTargets { pgids, pids }
    }

    fn wait_until_exited(
        targets: &mut UnixTerminationTargets,
        child: &mut Option<Box<dyn Child + Send + Sync>>,
        timeout: Duration,
        poll_interval: Duration,
    ) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(c) = child.as_mut() {
                match c.try_wait() {
                    Ok(Some(_)) | Err(_) => {
                        *child = None;
                    }
                    Ok(None) => {}
                }
            }
            targets.prune_exited();
            if child.is_none() && targets.is_empty() {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            thread::sleep(poll_interval.min(deadline - now));
        }
    }

    /// Gracefully wait for `SIGHUP` termination, escalate to `SIGTERM`, then `SIGKILL`, and reap `child`.
    pub(crate) fn escalate_and_reap(
        mut targets: UnixTerminationTargets,
        mut child: Option<Box<dyn Child + Send + Sync>>,
    ) {
        const POLL_INTERVAL: Duration = Duration::from_millis(25);
        const SIGHUP_GRACE: Duration = Duration::from_millis(150);
        const SIGTERM_GRACE: Duration = Duration::from_millis(150);

        if wait_until_exited(&mut targets, &mut child, SIGHUP_GRACE, POLL_INTERVAL) {
            return;
        }

        // Phase 2: SIGTERM gives servers (Node/Vite/Next/Python) that catch SIGTERM a clean exit path.
        targets.signal_all(SIGTERM);
        if wait_until_exited(&mut targets, &mut child, SIGTERM_GRACE, POLL_INTERVAL) {
            return;
        }

        // Phase 3: SIGKILL guarantees no orphaned background/foreground server remains alive.
        targets.signal_all(SIGKILL);
        if let Some(mut c) = child {
            if c.process_id().is_none() {
                let _ = c.kill();
            }
            let _ = c.wait();
        }
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod win_impl {
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};
    use std::ptr::{null, null_mut};

    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: u32 = 9;
    const JOB_OBJECT_LIMIT_BREAKAWAY_OK: u32 = 0x0000_0800;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;

    #[repr(C)]
    struct JobObjectBasicLimitInformation {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    struct IoCounters {
        read_operation_count: u64,
        write_operation_count: u64,
        other_operation_count: u64,
        read_transfer_count: u64,
        write_transfer_count: u64,
        other_transfer_count: u64,
    }

    #[repr(C)]
    struct JobObjectExtendedLimitInformation {
        basic_limit_information: JobObjectBasicLimitInformation,
        io_info: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(lp_job_attributes: *mut c_void, lp_name: *const u16) -> *mut c_void;
        fn SetInformationJobObject(
            h_job: *mut c_void,
            job_object_information_class: u32,
            lp_job_object_information: *const c_void,
            cb_job_object_information_length: u32,
        ) -> i32;
        fn AssignProcessToJobObject(h_job: *mut c_void, h_process: *mut c_void) -> i32;
        fn TerminateJobObject(h_job: *mut c_void, u_exit_code: u32) -> i32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
        #[cfg(test)]
        fn OpenProcess(
            dw_desired_access: u32,
            b_inherit_handle: i32,
            dw_process_id: u32,
        ) -> *mut c_void;
        #[cfg(test)]
        fn GetExitCodeProcess(h_process: *mut c_void, lp_exit_code: *mut u32) -> i32;
    }

    #[cfg(test)]
    pub(crate) fn is_pid_alive(pid: u32) -> bool {
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        const STILL_ACTIVE: u32 = 259;
        if pid == 0 {
            return false;
        }
        // SAFETY: Win32 query handle opened and closed within this function.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return false;
            }
            let mut exit_code: u32 = 0;
            let ok = GetExitCodeProcess(handle, &mut exit_code);
            let _ = CloseHandle(handle);
            ok != 0 && exit_code == STILL_ACTIVE
        }
    }

    /// Owned Win32 Job Object handle configured with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
    pub(crate) struct WinProcessJob {
        handle: *mut c_void,
    }

    // SAFETY: Win32 Job Object handles are kernel handles safe to transfer across threads;
    // mutation/termination requires exclusive `&mut self` or `Drop`.
    unsafe impl Send for WinProcessJob {}

    impl WinProcessJob {
        /// Create an anonymous Job Object with `KILL_ON_JOB_CLOSE | BREAKAWAY_OK` and assign
        /// the spawned shell process handle to it. Returns `None` if the OS declines assignment.
        pub(crate) fn attach(process_handle: *mut c_void) -> Option<Self> {
            let invalid = (-1_isize) as *mut c_void;
            if process_handle.is_null() || process_handle == invalid {
                return None;
            }
            // SAFETY: Null security attributes and null name create an anonymous Job Object.
            let job = unsafe { CreateJobObjectW(null_mut(), null()) };
            if job.is_null() || job == invalid {
                return None;
            }

            // SAFETY: `JobObjectExtendedLimitInformation` is a plain C struct of integer fields.
            let mut info: JobObjectExtendedLimitInformation = unsafe { zeroed() };
            info.basic_limit_information.limit_flags =
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;

            // SAFETY: `job` is a valid Job Object handle and `info` matches Win32 layout & size.
            let set_ok = unsafe {
                SetInformationJobObject(
                    job,
                    JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                    std::ptr::from_ref(&info).cast(),
                    size_of::<JobObjectExtendedLimitInformation>() as u32,
                )
            };
            if set_ok == 0 {
                // SAFETY: `job` is exclusively owned here.
                unsafe {
                    let _ = CloseHandle(job);
                }
                return None;
            }

            // SAFETY: `job` is valid and `process_handle` is borrowed from the live `portable_pty::Child`.
            let assign_ok = unsafe { AssignProcessToJobObject(job, process_handle) };
            if assign_ok == 0 {
                // SAFETY: `job` is exclusively owned here.
                unsafe {
                    let _ = CloseHandle(job);
                }
                return None;
            }

            Some(Self { handle: job })
        }

        /// Immediately terminate every process in the job object and close the handle.
        pub(crate) fn terminate_and_close(&mut self) {
            if !self.handle.is_null() {
                let handle = self.handle;
                self.handle = null_mut();
                // SAFETY: `handle` is an owned, valid Job Object handle.
                unsafe {
                    let _ = TerminateJobObject(handle, 1);
                    let _ = CloseHandle(handle);
                }
            }
        }
    }

    impl Drop for WinProcessJob {
        fn drop(&mut self) {
            self.terminate_and_close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ps_output_extracts_valid_entries() {
        let sample = "\
   1    0    1
 500  100  500
 510  500  510
 511  510  510
invalid line
 512  511  510
";
        let entries = parse_ps_output(sample);
        assert_eq!(
            entries,
            vec![
                ProcEntry {
                    pid: 500,
                    ppid: 100,
                    pgid: 500,
                    sid: None,
                },
                ProcEntry {
                    pid: 510,
                    ppid: 500,
                    pgid: 510,
                    sid: None,
                },
                ProcEntry {
                    pid: 511,
                    ppid: 510,
                    pgid: 510,
                    sid: None,
                },
                ProcEntry {
                    pid: 512,
                    ppid: 511,
                    pgid: 510,
                    sid: None,
                },
            ]
        );
    }

    #[test]
    fn parse_proc_stat_line_handles_spaces_and_parentheses_in_comm() {
        let line = "2048 (node (vite dev)) S 1024 2000 1000 34816 2000 4194304 0";
        let entry = parse_proc_stat_line(line).expect("should parse /proc stat line");
        assert_eq!(
            entry,
            ProcEntry {
                pid: 2048,
                ppid: 1024,
                pgid: 2000,
                sid: Some(1000),
            }
        );
        assert!(parse_proc_stat_line("1 (systemd) S 0 1 1 0").is_none());
    }

    #[test]
    fn collect_unix_targets_captures_fg_bg_and_deep_descendants_without_self() {
        let table = vec![
            // daX itself
            ProcEntry {
                pid: 100,
                ppid: 1,
                pgid: 100,
                sid: Some(100),
            },
            // unrelated process
            ProcEntry {
                pid: 999,
                ppid: 1,
                pgid: 999,
                sid: Some(999),
            },
            // shell (zsh)
            ProcEntry {
                pid: 500,
                ppid: 100,
                pgid: 500,
                sid: Some(500),
            },
            // foreground yarn -> node -> vite
            ProcEntry {
                pid: 510,
                ppid: 500,
                pgid: 510,
                sid: Some(500),
            },
            ProcEntry {
                pid: 511,
                ppid: 510,
                pgid: 510,
                sid: Some(500),
            },
            ProcEntry {
                pid: 512,
                ppid: 511,
                pgid: 510,
                sid: Some(500),
            },
            // background job started earlier in same shell
            ProcEntry {
                pid: 520,
                ppid: 500,
                pgid: 520,
                sid: Some(500),
            },
            // grandchild that moved to its own pgid
            ProcEntry {
                pid: 521,
                ppid: 520,
                pgid: 521,
                sid: Some(500),
            },
        ];

        let (pgids, pids) = collect_unix_targets_from_table(&table, Some(500), Some(510), 100, 100);

        assert_eq!(pgids[0], 510, "foreground pgid should be signaled first");
        assert!(
            pgids.contains(&520),
            "background job pgid should be included"
        );
        assert!(pgids.contains(&521), "grandchild pgid should be included");
        assert!(pgids.contains(&500), "shell pgid should be included");
        assert!(!pgids.contains(&100), "self pgid must never be signaled");
        assert!(!pgids.contains(&999), "unrelated pgid must not be signaled");

        for expected in [510, 511, 512, 520, 521, 500] {
            assert!(
                pids.contains(&expected),
                "expected pid {expected} in {pids:?}"
            );
        }
        assert!(!pids.contains(&100));
        assert!(!pids.contains(&999));
    }
}
