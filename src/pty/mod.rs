//! Native PTY session management (Windows ConPTY and Unix/Linux/macOS POSIX PTY).

mod process_tree;

pub use process_tree::TabProcessInfo;

use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use portable_pty::{native_pty_system, Child, MasterPty, PtySize};

use crate::shell::build_launch_command;
use crate::types::ShellProfile;

/// Maximum buffered PTY output bytes before draining oldest data (prevents unbounded growth).
const MAX_PTY_BUFFER_BYTES: usize = 8 * 1024 * 1024;
/// Capacity retained after an exceptional PTY burst is drained so steady traffic avoids reallocations.
const PTY_BUFFER_RETAIN_CAP: usize = 256 * 1024;
/// Capacity threshold above which a drained PTY buffer shrinks back to `PTY_BUFFER_RETAIN_CAP`.
const PTY_BUFFER_SHRINK_THRESHOLD: usize = 1024 * 1024;
/// Bounded queue capacity for asynchronous PTY stdin writes (prevents UI deadlocks on stalled PTY pipes).
const PTY_WRITE_QUEUE_CAP: usize = 256;

fn push_pty_bytes(buf: &mut VecDeque<u8>, data: &[u8]) {
    buf.extend(data);
    if buf.len() > MAX_PTY_BUFFER_BYTES {
        let excess = buf.len() - MAX_PTY_BUFFER_BYTES;
        buf.drain(..excess);
    }
}

fn drain_pty_all(buf: &mut VecDeque<u8>) -> Vec<u8> {
    let mut out = Vec::with_capacity(buf.len());
    let (a, b) = buf.as_slices();
    out.extend_from_slice(a);
    out.extend_from_slice(b);
    buf.clear();
    if buf.capacity() > PTY_BUFFER_SHRINK_THRESHOLD {
        buf.shrink_to(PTY_BUFFER_RETAIN_CAP);
    }
    out
}

fn drain_pty_up_to(buf: &mut VecDeque<u8>, max_bytes: usize) -> (Vec<u8>, bool) {
    if buf.is_empty() {
        return (Vec::new(), false);
    }
    let limit = max_bytes.max(1);
    if buf.len() <= limit {
        (drain_pty_all(buf), false)
    } else {
        let chunk: Vec<u8> = buf.drain(..limit).collect();
        (chunk, true)
    }
}

/// Active PTY session backed by the native OS PTY (Windows ConPTY or Unix/Linux/macOS POSIX PTY via `portable-pty`).
pub struct PtySession {
    master: Option<Box<dyn MasterPty + Send>>,
    write_tx: Option<SyncSender<Vec<u8>>>,
    child: Option<Box<dyn Child + Send + Sync>>,
    #[cfg(windows)]
    job: Option<process_tree::WinProcessJob>,
    buffer: Arc<Mutex<VecDeque<u8>>>,
    repaint_queued: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    reader_thread: Option<JoinHandle<()>>,
    writer_thread: Option<JoinHandle<()>>,
}

impl PtySession {
    /// Spawn a new shell inside a native PTY (Windows ConPTY or Unix/Linux/macOS POSIX PTY) with a dedicated reader thread.
    ///
    /// `on_data` is invoked with coalescing (at most once until the UI drains buffered bytes,
    /// plus once on EOF) so high-throughput TUIs cannot flood the native/winit event queue.
    pub fn spawn(
        profile: &ShellProfile,
        cols: u16,
        rows: u16,
        cwd: Option<&Path>,
        on_data: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let pty_system = native_pty_system();
        let size = PtySize {
            rows: rows.max(1),
            cols: cols.max(1),
            pixel_width: 0,
            pixel_height: 0,
        };

        let pair = pty_system
            .openpty(size)
            .map_err(|e| format!("Failed to open PTY: {e}"))?;

        let cmd = build_launch_command(profile, cwd)?;
        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("Failed to spawn '{}': {e}", profile.executable))?;

        // Drop the slave side in the parent so EOF is observed promptly when the child exits.
        drop(pair.slave);

        // On Windows, attach the shell process to a Job Object with KILL_ON_JOB_CLOSE so
        // descendant dev servers (e.g. `yarn dev`, `node`, `vite`) always terminate with the tab.
        #[cfg(windows)]
        let job = child
            .as_raw_handle()
            .and_then(process_tree::WinProcessJob::attach);

        let mut reader = match pair.master.try_clone_reader() {
            Ok(r) => r,
            Err(e) => {
                reap_child_blocking(&mut child);
                return Err(format!("Failed to clone PTY reader: {e}"));
            }
        };
        let mut writer = match pair.master.take_writer() {
            Ok(w) => w,
            Err(e) => {
                reap_child_blocking(&mut child);
                return Err(format!("Failed to acquire PTY writer: {e}"));
            }
        };

        let (write_tx, write_rx) = mpsc::sync_channel::<Vec<u8>>(PTY_WRITE_QUEUE_CAP);
        let writer_thread = match thread::Builder::new()
            .name(format!("dax-pty-writer-{}", profile.kind.short_label()))
            .spawn(move || {
                while let Ok(bytes) = write_rx.recv() {
                    if writer.write_all(&bytes).is_err() || writer.flush().is_err() {
                        break;
                    }
                }
            }) {
            Ok(handle) => handle,
            Err(e) => {
                reap_child_blocking(&mut child);
                return Err(format!("Failed to spawn PTY writer thread: {e}"));
            }
        };

        let buffer = Arc::new(Mutex::new(VecDeque::<u8>::new()));
        let repaint_queued = Arc::new(AtomicBool::new(false));
        let alive = Arc::new(AtomicBool::new(true));

        let buf_clone = Arc::clone(&buffer);
        let repaint_clone = Arc::clone(&repaint_queued);
        let alive_clone = Arc::clone(&alive);

        let reader_thread = match thread::Builder::new()
            .name(format!("dax-pty-reader-{}", profile.kind.short_label()))
            .spawn(move || {
                let mut chunk = [0u8; 8192];
                loop {
                    match reader.read(&mut chunk) {
                        Ok(0) => {
                            alive_clone.store(false, Ordering::SeqCst);
                            repaint_clone.store(true, Ordering::Release);
                            on_data();
                            break;
                        }
                        Ok(n) => {
                            {
                                let mut guard = buf_clone.lock().unwrap_or_else(|e| e.into_inner());
                                push_pty_bytes(&mut guard, &chunk[..n]);
                            }
                            if !repaint_clone.swap(true, Ordering::AcqRel) {
                                on_data();
                            }
                        }
                        Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                        Err(_) => {
                            alive_clone.store(false, Ordering::SeqCst);
                            repaint_clone.store(true, Ordering::Release);
                            on_data();
                            break;
                        }
                    }
                }
            }) {
            Ok(handle) => handle,
            Err(e) => {
                drop(write_tx);
                reap_child_blocking(&mut child);
                return Err(format!("Failed to spawn PTY reader thread: {e}"));
            }
        };

        Ok(Self {
            master: Some(pair.master),
            write_tx: Some(write_tx),
            child: Some(child),
            #[cfg(windows)]
            job,
            buffer,
            repaint_queued,
            alive,
            reader_thread: Some(reader_thread),
            writer_thread: Some(writer_thread),
        })
    }

    /// Queue raw bytes (e.g. keyboard input or pasted text) for non-blocking write to the PTY.
    pub fn write_bytes(&mut self, data: &[u8]) -> Result<(), String> {
        if data.is_empty() {
            return Ok(());
        }
        let tx = self
            .write_tx
            .as_ref()
            .ok_or_else(|| "PTY session is closed".to_string())?;
        match tx.try_send(data.to_vec()) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err("PTY write queue is full".to_string()),
            Err(TrySendError::Disconnected(_)) => Err("PTY writer thread is closed".to_string()),
        }
    }

    /// Non-blocking drain of all currently buffered PTY output bytes.
    pub fn try_read_all(&self) -> Vec<u8> {
        let mut guard = self.buffer.lock().unwrap_or_else(|e| e.into_inner());
        self.repaint_queued.store(false, Ordering::Release);
        drain_pty_all(&mut guard)
    }

    /// Non-blocking bounded drain of up to `max_bytes` from the PTY output buffer.
    /// Returns `(bytes, has_more)` so callers can keep frame times smooth under heavy bursts.
    pub fn try_read_up_to(&self, max_bytes: usize) -> (Vec<u8>, bool) {
        let mut guard = self.buffer.lock().unwrap_or_else(|e| e.into_inner());
        let (out, has_more) = drain_pty_up_to(&mut guard, max_bytes);
        self.repaint_queued.store(has_more, Ordering::Release);
        (out, has_more)
    }

    /// Resize the PTY viewport (columns x rows).
    pub fn resize(&mut self, cols: u16, rows: u16) -> Result<(), String> {
        let master = self
            .master
            .as_mut()
            .ok_or_else(|| "PTY session is closed".to_string())?;
        master
            .resize(PtySize {
                rows: rows.max(1),
                cols: cols.max(1),
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("Failed to resize PTY: {e}"))
    }

    /// Returns `true` while the PTY output stream is still open and the session has not been killed.
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    /// OS process ID of the spawned root shell inside this PTY (if still alive).
    pub fn shell_pid(&self) -> Option<u32> {
        self.child.as_ref().and_then(|c| c.process_id())
    }

    /// Cleanly terminate the shell, its foreground/descendant process tree, and release native PTY handles.
    ///
    /// Non-blocking on the calling thread; returns an optional background reaper handle so app shutdown
    /// can join all tab reapers concurrently before exiting. Idempotent.
    pub fn kill_async(&mut self) -> Option<JoinHandle<()>> {
        self.alive.store(false, Ordering::SeqCst);

        #[cfg(unix)]
        let reaper_handle = {
            let shell_pid = self.child.as_ref().and_then(|c| c.process_id());
            let fg_pgid = self.master.as_ref().and_then(|m| m.process_group_leader());
            let mut targets = if self.child.is_some() || fg_pgid.is_some() {
                process_tree::snapshot_unix_targets(shell_pid, fg_pgid)
            } else {
                Default::default()
            };

            let unreaped_child = if let Some(mut child) = self.child.take() {
                match child.try_wait() {
                    Ok(Some(_)) => None,
                    _ => Some(child),
                }
            } else {
                None
            };

            if unreaped_child.is_none() {
                targets.prune_exited();
            }

            if !targets.is_empty() {
                targets.send_hangup();
            }

            // Close master & writer handles; once slave processes exit, reader_thread observes EOF/EIO.
            drop(self.write_tx.take());
            drop(self.master.take());

            let _ = self.writer_thread.take();
            let _ = self.reader_thread.take();

            if unreaped_child.is_none() && targets.is_empty() {
                None
            } else {
                let pending = Arc::new(Mutex::new(Some((targets, unreaped_child))));
                let pending_bg = Arc::clone(&pending);
                match thread::Builder::new()
                    .name("dax-pty-reaper".to_owned())
                    .spawn(move || {
                        if let Some((targets, child)) =
                            pending_bg.lock().unwrap_or_else(|e| e.into_inner()).take()
                        {
                            process_tree::escalate_and_reap(targets, child);
                        }
                    }) {
                    Ok(handle) => Some(handle),
                    Err(_) => {
                        if let Some((targets, child)) =
                            pending.lock().unwrap_or_else(|e| e.into_inner()).take()
                        {
                            process_tree::escalate_and_reap(targets, child);
                        }
                        None
                    }
                }
            }
        };

        #[cfg(windows)]
        let reaper_handle = {
            // Terminate the entire Job Object tree first (kills shell + nested node/yarn/vite children).
            if let Some(mut job) = self.job.take() {
                job.terminate_and_close();
            }

            let unreaped_child = if let Some(mut child) = self.child.take() {
                let _ = child.kill();
                match child.try_wait() {
                    Ok(Some(_)) => None,
                    _ => Some(child),
                }
            } else {
                None
            };

            // Drop writer channel and master while the reader thread is still draining so Windows ConPTY's
            // ClosePseudoConsole cannot deadlock on an undrained output pipe.
            drop(self.write_tx.take());
            drop(self.master.take());

            let _ = self.writer_thread.take();
            let _ = self.reader_thread.take();

            if let Some(child) = unreaped_child {
                let pending = Arc::new(Mutex::new(Some(child)));
                let pending_bg = Arc::clone(&pending);
                match thread::Builder::new()
                    .name("dax-pty-reaper".to_owned())
                    .spawn(move || {
                        if let Some(mut c) =
                            pending_bg.lock().unwrap_or_else(|e| e.into_inner()).take()
                        {
                            let _ = c.wait();
                        }
                    }) {
                    Ok(handle) => Some(handle),
                    Err(_) => {
                        if let Some(mut c) =
                            pending.lock().unwrap_or_else(|e| e.into_inner()).take()
                        {
                            let _ = c.wait();
                        }
                        None
                    }
                }
            } else {
                None
            }
        };

        reaper_handle
    }

    /// Cleanly terminate the child process tree and release native PTY handles without blocking the UI thread.
    /// Idempotent.
    pub fn kill(&mut self) {
        let _ = self.kill_async();
    }

    /// Terminate the child process tree and wait (bounded) until teardown/reaping completes.
    /// Used on app exit and tests to guarantee no orphaned child servers survive process exit.
    pub fn kill_and_wait(&mut self) {
        if let Some(handle) = self.kill_async() {
            let _ = handle.join();
        }
    }
}

fn reap_child_blocking(child: &mut Box<dyn Child + Send + Sync>) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Non-blocking background worker that inspects descendant processes for open terminal tabs.
///
/// Decoupled from `egui`: communicates via bounded `mpsc` channels and invokes `on_ready`
/// whenever a fresh batch of `(tab_id, TabProcessInfo)` snapshots is available.
pub struct ProcessInspector {
    req_tx: SyncSender<Vec<(u64, u32)>>,
    res_rx: Receiver<Vec<(u64, TabProcessInfo)>>,
}

impl ProcessInspector {
    pub fn start(on_ready: impl Fn() + Send + 'static) -> Option<Self> {
        let (req_tx, req_rx) = mpsc::sync_channel::<Vec<(u64, u32)>>(4);
        let (res_tx, res_rx) = mpsc::channel::<Vec<(u64, TabProcessInfo)>>();
        thread::Builder::new()
            .name("dax-proc-inspector".to_owned())
            .spawn(move || {
                while let Ok(targets) = req_rx.recv() {
                    let results: Vec<(u64, TabProcessInfo)> = targets
                        .into_iter()
                        .map(|(tab_id, pid)| {
                            (tab_id, process_tree::inspect_descendant_processes(pid))
                        })
                        .collect();
                    if res_tx.send(results).is_err() {
                        break;
                    }
                    on_ready();
                }
            })
            .ok()?;
        Some(Self { req_tx, res_rx })
    }

    /// Queue a non-blocking inspection batch; drops cleanly if a scan is already pending.
    pub fn request_scan(&self, targets: Vec<(u64, u32)>) -> bool {
        if targets.is_empty() {
            return false;
        }
        self.req_tx.try_send(targets).is_ok()
    }

    /// Non-blocking drain of the latest completed process-tree snapshots.
    pub fn drain_results(&self) -> Vec<(u64, TabProcessInfo)> {
        let mut latest = Vec::new();
        while let Ok(batch) = self.res_rx.try_recv() {
            latest = batch;
        }
        latest
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::discover_profiles;
    use crate::types::ShellKind;
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};

    #[cfg(windows)]
    #[test]
    fn pty_session_spawns_reads_writes_resizes_and_kills() {
        let profiles = discover_profiles();
        let cmd_profile = profiles
            .into_iter()
            .find(|p| p.kind == ShellKind::Cmd && p.available)
            .expect("CMD should be available on Windows");

        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = Arc::clone(&hits);

        let mut session = PtySession::spawn(&cmd_profile, 100, 30, None, move || {
            hits_clone.fetch_add(1, Ordering::SeqCst);
        })
        .expect("PtySession::spawn failed");

        assert!(session.is_alive());
        session.resize(120, 40).expect("resize failed");
        session
            .write_bytes(b"echo DAX_PTY_OK\r\n")
            .expect("write_bytes failed");

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut collected = String::new();
        while Instant::now() < deadline {
            let chunk = session.try_read_all();
            if !chunk.is_empty() {
                collected.push_str(&String::from_utf8_lossy(&chunk));
                if collected.contains("9001;user=") && collected.contains("DAX_PTY_OK") {
                    break;
                }
            }
            thread::sleep(Duration::from_millis(25));
        }

        assert!(
            hits.load(Ordering::SeqCst) > 0,
            "on_data callback should have fired"
        );
        assert!(
            collected.contains("9001;user="),
            "Expected OSC 9001 prompt in output, got: {collected:?}"
        );
        assert!(
            collected.contains("DAX_PTY_OK"),
            "Expected echoed marker in output, got: {collected:?}"
        );

        session.kill();
        assert!(!session.is_alive());
    }

    #[test]
    fn pty_session_git_bash_emits_osc_9001() {
        let profiles = discover_profiles();
        let Some(bash_profile) = profiles
            .into_iter()
            .find(|p| p.kind == ShellKind::GitBash && p.available)
        else {
            return;
        };

        let mut session = PtySession::spawn(&bash_profile, 100, 30, None, || {})
            .expect("GitBash PtySession::spawn failed");

        session
            .write_bytes(b"false\r\necho DAX_BASH_OK\r\n")
            .expect("write_bytes failed");

        let deadline = Instant::now() + Duration::from_secs(6);
        let mut collected = String::new();
        while Instant::now() < deadline {
            let chunk = session.try_read_all();
            if !chunk.is_empty() {
                collected.push_str(&String::from_utf8_lossy(&chunk));
                if collected.contains("9001;user=")
                    && collected.contains(";exit=1")
                    && collected.contains("DAX_BASH_OK")
                {
                    break;
                }
            }
            thread::sleep(Duration::from_millis(25));
        }

        assert!(
            collected.contains("9001;user="),
            "Expected Git Bash OSC 9001 prompt, got: {collected:?}"
        );
        assert!(
            collected.contains(";exit=1"),
            "Expected exit=1 after `false` in Git Bash, got: {collected:?}"
        );
        assert!(
            collected.contains("DAX_BASH_OK"),
            "Expected DAX_BASH_OK marker, got: {collected:?}"
        );

        session.kill();
        assert!(!session.is_alive());
    }

    #[test]
    fn pty_session_git_bash_persists_history_across_kill() {
        let profiles = discover_profiles();
        let Some(bash_profile) = profiles
            .into_iter()
            .find(|p| p.kind == ShellKind::GitBash && p.available)
        else {
            return;
        };

        let hist_path =
            std::env::temp_dir().join(format!("dax_bash_hist_test_{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&hist_path);
        let hist_unix = hist_path.to_string_lossy().replace('\\', "/");

        let mut session = PtySession::spawn(&bash_profile, 100, 30, None, || {})
            .expect("GitBash PtySession::spawn failed");

        let cmd = format!(
            "export HISTFILE='{hist_unix}'\r\necho DAX_HIST_PERSIST_MARKER\r\necho DAX_HIST_DONE\r\n"
        );
        session
            .write_bytes(cmd.as_bytes())
            .expect("write_bytes failed");

        let deadline = Instant::now() + Duration::from_secs(6);
        let mut collected = String::new();
        while Instant::now() < deadline {
            let chunk = session.try_read_all();
            if !chunk.is_empty() {
                collected.push_str(&String::from_utf8_lossy(&chunk));
                if collected.contains("DAX_HIST_DONE") {
                    if let Ok(contents) = std::fs::read_to_string(&hist_path) {
                        if contents.contains("echo DAX_HIST_PERSIST_MARKER") {
                            break;
                        }
                    }
                }
            }
            thread::sleep(Duration::from_millis(25));
        }

        // Simulate closing the tab/window via X (hard kill, no `exit`)
        session.kill();
        assert!(!session.is_alive());

        let persisted = std::fs::read_to_string(&hist_path).unwrap_or_default();
        let _ = std::fs::remove_file(&hist_path);
        assert!(
            persisted.contains("echo DAX_HIST_PERSIST_MARKER"),
            "Expected Git Bash command to persist to HISTFILE before kill, got: {persisted:?}"
        );
    }

    #[test]
    fn pty_session_powershell_emits_osc_9001() {
        let profiles = discover_profiles();
        let Some(pwsh_profile) = profiles
            .into_iter()
            .find(|p| p.kind == ShellKind::PowerShell && p.available)
        else {
            return;
        };

        let mut session = PtySession::spawn(&pwsh_profile, 100, 30, None, || {})
            .expect("PowerShell PtySession::spawn failed");

        session
            .write_bytes(b"Write-Output DAX_PWSH_OK\r\n")
            .expect("write_bytes failed");

        let deadline = Instant::now() + Duration::from_secs(8);
        let mut collected = String::new();
        while Instant::now() < deadline {
            let chunk = session.try_read_all();
            if !chunk.is_empty() {
                collected.push_str(&String::from_utf8_lossy(&chunk));
                if collected.contains("9001;user=") && collected.contains("DAX_PWSH_OK") {
                    break;
                }
            }
            thread::sleep(Duration::from_millis(25));
        }

        assert!(
            collected.contains("9001;user="),
            "Expected PowerShell OSC 9001 prompt, got: {collected:?}"
        );
        assert!(
            collected.contains("DAX_PWSH_OK"),
            "Expected DAX_PWSH_OK marker, got: {collected:?}"
        );

        session.kill();
        assert!(!session.is_alive());
    }

    #[cfg(unix)]
    #[test]
    fn pty_session_unix_shell_emits_osc_9001() {
        let profiles = discover_profiles();
        let shell_profile = profiles
            .into_iter()
            .find(|p| (p.kind == ShellKind::Zsh || p.kind == ShellKind::Bash) && p.available)
            .expect("Zsh or Bash should be available on Linux/macOS");

        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = Arc::clone(&hits);

        let mut session = PtySession::spawn(&shell_profile, 100, 30, None, move || {
            hits_clone.fetch_add(1, Ordering::SeqCst);
        })
        .expect("Unix PtySession::spawn failed");

        assert!(session.is_alive());
        session.resize(120, 40).expect("resize failed");
        session
            .write_bytes(b"false\necho DAX_UNIX_OK\n")
            .expect("write_bytes failed");

        let deadline = Instant::now() + Duration::from_secs(6);
        let mut collected = String::new();
        while Instant::now() < deadline {
            let chunk = session.try_read_all();
            if !chunk.is_empty() {
                collected.push_str(&String::from_utf8_lossy(&chunk));
                if collected.contains("9001;user=")
                    && collected.contains(";exit=1")
                    && collected.contains("DAX_UNIX_OK")
                {
                    break;
                }
            }
            thread::sleep(Duration::from_millis(25));
        }

        assert!(
            hits.load(Ordering::SeqCst) > 0,
            "on_data callback should have fired"
        );
        assert!(
            collected.contains("9001;user="),
            "Expected Unix OSC 9001 prompt in output, got: {collected:?}"
        );
        assert!(
            collected.contains(";exit=1"),
            "Expected exit=1 after `false`, got: {collected:?}"
        );
        assert!(
            collected.contains("DAX_UNIX_OK"),
            "Expected DAX_UNIX_OK marker in output, got: {collected:?}"
        );

        session.kill();
        assert!(!session.is_alive());
    }

    #[cfg(windows)]
    #[test]
    fn pty_session_kill_terminates_grandchild_process_tree() {
        let profiles = discover_profiles();
        let cmd_profile = profiles
            .into_iter()
            .find(|p| p.kind == ShellKind::Cmd && p.available)
            .expect("CMD should be available on Windows");

        let pid_path =
            std::env::temp_dir().join(format!("dax_win_tree_test_{}.pid", std::process::id()));
        let _ = std::fs::remove_file(&pid_path);

        let mut session = PtySession::spawn(&cmd_profile, 100, 30, None, || {})
            .expect("CMD PtySession::spawn failed");

        let pid_str = pid_path.to_string_lossy().replace('\'', "''");
        let launch = format!(
            "powershell -NoProfile -NonInteractive -Command \"$PID | Set-Content -Path '{pid_str}'; Start-Sleep -Seconds 60\"\r\n"
        );
        session
            .write_bytes(launch.as_bytes())
            .expect("write_bytes failed");

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut grandchild_pid: Option<u32> = None;
        while Instant::now() < deadline {
            let _ = session.try_read_all();
            if let Ok(contents) = std::fs::read_to_string(&pid_path) {
                if let Ok(pid) = contents.trim().parse::<u32>() {
                    if pid > 0 {
                        grandchild_pid = Some(pid);
                        break;
                    }
                }
            }
            thread::sleep(Duration::from_millis(50));
        }

        let pid =
            grandchild_pid.expect("Grandchild powershell process should have written its PID");
        assert!(
            process_tree::is_pid_alive(pid),
            "Grandchild process {pid} should be alive before kill"
        );

        session.kill_and_wait();
        assert!(!session.is_alive());

        let exit_deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < exit_deadline && process_tree::is_pid_alive(pid) {
            thread::sleep(Duration::from_millis(25));
        }

        let _ = std::fs::remove_file(&pid_path);
        assert!(
            !process_tree::is_pid_alive(pid),
            "Grandchild process {pid} should be terminated when PtySession is killed"
        );
    }

    #[cfg(unix)]
    #[test]
    fn pty_session_kill_terminates_foreground_and_grandchild_processes() {
        let profiles = discover_profiles();
        let shell_profile = profiles
            .into_iter()
            .find(|p| (p.kind == ShellKind::Zsh || p.kind == ShellKind::Bash) && p.available)
            .expect("Zsh or Bash should be available on Linux/macOS");

        let pid_path =
            std::env::temp_dir().join(format!("dax_unix_tree_test_{}.pid", std::process::id()));
        let _ = std::fs::remove_file(&pid_path);

        let mut session = PtySession::spawn(&shell_profile, 100, 30, None, || {})
            .expect("Unix PtySession::spawn failed");

        let pid_escaped = pid_path.to_string_lossy().replace('\'', "'\\''");
        // Ignore SIGHUP to simulate a stubborn dev server (`yarn dev` / `node`) that requires
        // process-group signaling + SIGTERM/SIGKILL escalation.
        let launch =
            format!("sh -c 'trap \"\" HUP; echo $$ > '\\''{pid_escaped}'\\''; exec sleep 60'\n");
        session
            .write_bytes(launch.as_bytes())
            .expect("write_bytes failed");

        let deadline = Instant::now() + Duration::from_secs(6);
        let mut grandchild_pid: Option<i32> = None;
        while Instant::now() < deadline {
            let _ = session.try_read_all();
            if let Ok(contents) = std::fs::read_to_string(&pid_path) {
                if let Ok(pid) = contents.trim().parse::<i32>() {
                    if pid > 1 {
                        grandchild_pid = Some(pid);
                        break;
                    }
                }
            }
            thread::sleep(Duration::from_millis(25));
        }

        let pid = grandchild_pid.expect("Grandchild sleep process should have written its PID");
        assert!(
            process_tree::is_pid_alive(pid),
            "Grandchild process {pid} should be alive before kill"
        );

        session.kill_and_wait();
        assert!(!session.is_alive());

        let exit_deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < exit_deadline && process_tree::is_pid_alive(pid) {
            thread::sleep(Duration::from_millis(25));
        }

        let _ = std::fs::remove_file(&pid_path);
        assert!(
            !process_tree::is_pid_alive(pid),
            "Grandchild process {pid} should be terminated when PtySession is killed"
        );
    }

    fn test_session_with_buffer() -> PtySession {
        PtySession {
            master: None,
            write_tx: None,
            child: None,
            #[cfg(windows)]
            job: None,
            buffer: Arc::new(Mutex::new(VecDeque::new())),
            repaint_queued: Arc::new(AtomicBool::new(false)),
            alive: Arc::new(AtomicBool::new(false)),
            reader_thread: None,
            writer_thread: None,
        }
    }

    #[test]
    fn pty_try_read_all_releases_burst_capacity_without_thrashing_steady_traffic() {
        let session = test_session_with_buffer();

        // Steady traffic (256 KiB <= PTY_BUFFER_SHRINK_THRESHOLD): capacity is retained, not shrunk.
        let steady = vec![b'a'; PTY_BUFFER_RETAIN_CAP];
        {
            let mut guard = session.buffer.lock().unwrap();
            push_pty_bytes(&mut guard, &steady);
        }
        session.repaint_queued.store(true, Ordering::Release);
        let steady_cap_before = session.buffer.lock().unwrap().capacity();
        assert!(steady_cap_before <= PTY_BUFFER_SHRINK_THRESHOLD);
        let drained = session.try_read_all();
        assert_eq!(drained.len(), steady.len());
        assert!(!session.repaint_queued.load(Ordering::Acquire));
        assert_eq!(session.buffer.lock().unwrap().capacity(), steady_cap_before);

        // Exceptional burst (2 MiB > PTY_BUFFER_SHRINK_THRESHOLD): shrinks when drained.
        let burst = vec![b'b'; 2 * 1024 * 1024];
        {
            let mut guard = session.buffer.lock().unwrap();
            push_pty_bytes(&mut guard, &burst);
        }
        session.repaint_queued.store(true, Ordering::Release);
        let burst_cap = session.buffer.lock().unwrap().capacity();
        assert!(burst_cap > PTY_BUFFER_SHRINK_THRESHOLD);

        let drained = session.try_read_all();
        assert_eq!(drained, burst);
        assert!(!session.repaint_queued.load(Ordering::Acquire));
        let cap_after = session.buffer.lock().unwrap().capacity();
        assert!(
            cap_after < burst_cap && cap_after <= PTY_BUFFER_SHRINK_THRESHOLD,
            "expected burst capacity ({burst_cap}) to shrink below threshold, got {cap_after}"
        );
        assert!(cap_after >= PTY_BUFFER_RETAIN_CAP);
    }

    #[test]
    fn pty_try_read_up_to_preserves_bounds_ordering_repaint_and_shrinks_on_drain() {
        let session = test_session_with_buffer();

        // Push > MAX_PTY_BUFFER_BYTES to verify oldest bytes are dropped while preserving order.
        let first_half = vec![b'1'; MAX_PTY_BUFFER_BYTES];
        let second_half: Vec<u8> = (0..(1024 * 1024 + 512 * 1024))
            .map(|i| b'A' + (i % 26) as u8)
            .collect();
        {
            let mut guard = session.buffer.lock().unwrap();
            push_pty_bytes(&mut guard, &first_half);
            push_pty_bytes(&mut guard, &second_half);
            assert_eq!(guard.len(), MAX_PTY_BUFFER_BYTES);
        }
        session.repaint_queued.store(true, Ordering::Release);

        let burst_cap = session.buffer.lock().unwrap().capacity();
        assert!(burst_cap > PTY_BUFFER_SHRINK_THRESHOLD);

        // Drain in bounded 1 MiB chunks: mid-burst keeps has_more=true, repaint_queued=true, no shrink.
        let mut collected = Vec::with_capacity(MAX_PTY_BUFFER_BYTES);
        let chunk_limit = 1024 * 1024;
        loop {
            let (chunk, has_more) = session.try_read_up_to(chunk_limit);
            assert_eq!(session.repaint_queued.load(Ordering::Acquire), has_more);
            collected.extend_from_slice(&chunk);
            if has_more {
                assert_eq!(
                    session.buffer.lock().unwrap().capacity(),
                    burst_cap,
                    "must not shrink mid-burst"
                );
            } else {
                break;
            }
        }

        assert_eq!(collected.len(), MAX_PTY_BUFFER_BYTES);
        assert_eq!(
            &collected[MAX_PTY_BUFFER_BYTES - second_half.len()..],
            second_half.as_slice()
        );
        let cap_after = session.buffer.lock().unwrap().capacity();
        assert!(
            cap_after < burst_cap && cap_after <= PTY_BUFFER_SHRINK_THRESHOLD,
            "expected capacity ({burst_cap}) to shrink after final drain, got {cap_after}"
        );
        assert!(cap_after >= PTY_BUFFER_RETAIN_CAP);
    }
}
