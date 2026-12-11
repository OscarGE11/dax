//! Safe, zero-network single-instance local IPC using the private per-user daX directory.
//!
//! When a user double-clicks another `.md` file in Explorer/Finder or runs `dax other.md`
//! while a daX window is already running, the secondary process drops an atomic `.req` file
//! into `<dax_config_dir>/ipc/` and waits briefly for the primary instance to consume it
//! and open the file as a new tab in the existing window.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::shell::{dax_config_dir_checked, ensure_private_dir};

const ALIVE_FILE: &str = "instance.alive";
const ALIVE_STALE_MS: u128 = 3_500;
const HEARTBEAT_INTERVAL: Duration = Duration::from_millis(900);
const POLL_INTERVAL: Duration = Duration::from_millis(75);
const FORWARD_ACK_TIMEOUT: Duration = Duration::from_millis(650);
const MAX_REQ_BYTES: u64 = 64 * 1024;

/// Parsed command-line launch arguments for daX.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct LaunchArgs {
    pub files: Vec<PathBuf>,
    pub new_window: bool,
}

/// Parse CLI arguments passed to `dax` (supports `dax README.md`, `dax /path/to/folder`,
/// `dax --cwd /path/to/folder`, `dax view README.md`, `dax --new-window a.md b.md`).
pub fn parse_launch_args<I, S>(args: I) -> LaunchArgs
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let raw: Vec<PathBuf> = args
        .into_iter()
        .skip(1) // skip executable path
        .map(|s| PathBuf::from(s.as_ref()))
        .collect();

    let mut out = LaunchArgs::default();
    let mut i = 0;
    let mut after_double_dash = false;

    while i < raw.len() {
        let arg = &raw[i];
        let text = arg.to_string_lossy();

        if !after_double_dash && text == "--" {
            after_double_dash = true;
            i += 1;
            continue;
        }

        if !after_double_dash {
            if text == "--new-window" || text == "-n" {
                out.new_window = true;
                i += 1;
                continue;
            }
            if matches!(text.as_ref(), "--cwd" | "--dir" | "-d")
                && i + 1 < raw.len()
                && !arg.exists()
            {
                let next = sanitize_launch_path(&raw[i + 1]);
                if !next.to_string_lossy().trim().is_empty() {
                    out.files.push(next);
                }
                i += 2;
                continue;
            }
            if let Some(dir_val) = text
                .strip_prefix("--cwd=")
                .or_else(|| text.strip_prefix("--dir="))
            {
                if !arg.exists() {
                    let cleaned = sanitize_launch_path(Path::new(dir_val));
                    if !cleaned.to_string_lossy().trim().is_empty() {
                        out.files.push(cleaned);
                    }
                    i += 1;
                    continue;
                }
            }
            if (text == "view" || text == "open" || text == "--open")
                && out.files.is_empty()
                && i + 1 < raw.len()
                && !arg.exists()
            {
                i += 1;
                continue;
            }
            if text.starts_with('-') && !arg.exists() {
                i += 1;
                continue;
            }
        }

        if !text.trim().is_empty() {
            out.files.push(sanitize_launch_path(arg));
        }
        i += 1;
    }

    out
}

/// Normalize Explorer-mangled Windows directory arguments such as `C:"` (produced when
/// Windows Explorer expands `"%V"` on a drive root `C:\` into `"C:\"`).
fn sanitize_launch_path(raw: &Path) -> PathBuf {
    let text = raw.to_string_lossy();
    let bytes = text.as_bytes();
    if bytes.len() == 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'"' {
        return PathBuf::from(format!("{}:\\", bytes[0] as char));
    }
    if cfg!(windows) && text.ends_with('"') && !raw.exists() {
        let trimmed = text.trim_end_matches('"');
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    raw.to_path_buf()
}

/// Active single-instance IPC listener owned by a running `DaxApp`.
pub struct IpcListener {
    rx: Receiver<Vec<PathBuf>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    ipc_dir: PathBuf,
    pid: u32,
}

impl IpcListener {
    /// Start listening for forwarded open-file requests in `<dax_config_dir>/ipc`.
    pub fn start(on_message: impl Fn() + Send + 'static) -> Option<Self> {
        let ipc_dir = dax_config_dir_checked().ok()?.join("ipc");
        Self::start_in_dir(ipc_dir, on_message)
    }

    /// Start listening in an explicit IPC directory (used for testing).
    pub fn start_in_dir(ipc_dir: PathBuf, on_message: impl Fn() + Send + 'static) -> Option<Self> {
        Self::start_in_dir_with_pid(ipc_dir, std::process::id(), on_message)
    }

    fn start_in_dir_with_pid(
        ipc_dir: PathBuf,
        pid: u32,
        on_message: impl Fn() + Send + 'static,
    ) -> Option<Self> {
        ensure_private_dir(&ipc_dir).ok()?;
        let alive_path = ipc_dir.join(ALIVE_FILE);
        if !another_live_owner(&alive_path, pid) {
            let _ = write_heartbeat(&ipc_dir, pid);
        }

        let (tx, rx) = mpsc::channel::<Vec<PathBuf>>();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let dir_bg = ipc_dir.clone();

        let handle = thread::Builder::new()
            .name("dax-ipc".to_owned())
            .spawn(move || {
                let alive_bg = dir_bg.join(ALIVE_FILE);
                let mut last_beat = Instant::now();
                while !stop_bg.load(Ordering::Relaxed) {
                    // Only the elected primary listener (no other live PID owning `instance.alive`)
                    // writes heartbeats and consumes `.req` files, preventing `--new-window` races.
                    if another_live_owner(&alive_bg, pid) {
                        thread::sleep(POLL_INTERVAL);
                        continue;
                    }

                    if last_beat.elapsed() >= HEARTBEAT_INTERVAL
                        || read_heartbeat(&alive_bg).is_none_or(|(owner, _)| owner != pid)
                    {
                        let _ = write_heartbeat(&dir_bg, pid);
                        last_beat = Instant::now();
                    }

                    let (batch, req_files) = read_requests(&dir_bg);
                    let mut disconnected = false;
                    if !batch.is_empty() {
                        if tx.send(batch).is_err() {
                            disconnected = true;
                        } else {
                            on_message();
                        }
                    }
                    // Removing `.req` acts as the acknowledgment to the secondary process,
                    // so only delete after queuing `batch` and notifying the listener.
                    if !disconnected {
                        for req_path in req_files {
                            let _ = fs::remove_file(&req_path);
                        }
                    }
                    if disconnected {
                        break;
                    }

                    thread::sleep(POLL_INTERVAL);
                }
            })
            .ok()?;

        Some(Self {
            rx,
            stop,
            handle: Some(handle),
            ipc_dir,
            pid,
        })
    }

    /// Non-blocking drain of all newly forwarded file paths.
    pub fn try_recv_paths(&self) -> Vec<PathBuf> {
        let mut all = Vec::new();
        while let Ok(mut batch) = self.rx.try_recv() {
            all.append(&mut batch);
        }
        all
    }
}

impl Drop for IpcListener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        // Only remove the alive marker if it still belongs to our PID
        let alive_path = self.ipc_dir.join(ALIVE_FILE);
        if let Some((owner_pid, _)) = read_heartbeat(&alive_path) {
            if owner_pid == self.pid {
                let _ = fs::remove_file(&alive_path);
            }
        }
    }
}

/// Attempt to forward `paths` to an already-running daX instance.
///
/// Returns `true` if a live instance acknowledged and consumed the request (caller can exit),
/// or `false` if no active instance responded (caller should launch a new window).
pub fn try_forward_to_running_instance(paths: &[PathBuf]) -> bool {
    if paths.is_empty() {
        return false;
    }
    let Ok(base) = dax_config_dir_checked() else {
        return false;
    };
    let ipc_dir = base.join("ipc");
    try_forward_in_dir(&ipc_dir, paths)
}

/// Forward paths using an explicit IPC directory (testable without touching user profile).
pub fn try_forward_in_dir(ipc_dir: &Path, paths: &[PathBuf]) -> bool {
    if paths.is_empty() {
        return false;
    }
    let alive_path = ipc_dir.join(ALIVE_FILE);
    let Some((owner_pid, ts_ms)) = read_heartbeat(&alive_path) else {
        return false;
    };
    let now_ms = epoch_millis();
    if owner_pid == std::process::id() || now_ms.saturating_sub(ts_ms) > ALIVE_STALE_MS {
        return false;
    }

    if ensure_private_dir(ipc_dir).is_err() {
        return false;
    }

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let stem = format!("open-{}-{nanos}", std::process::id());
    let tmp_path = ipc_dir.join(format!(".{stem}.tmp"));
    let req_path = ipc_dir.join(format!("{stem}.req"));

    let mut payload = String::new();
    for p in paths {
        let s = p.to_string_lossy();
        if !s.contains('\n') && !s.contains('\r') {
            payload.push_str(&s);
            payload.push('\n');
        }
    }
    if payload.is_empty() || payload.len() as u64 > MAX_REQ_BYTES {
        return false;
    }

    if fs::write(&tmp_path, payload.as_bytes()).is_err() {
        let _ = fs::remove_file(&tmp_path);
        return false;
    }
    if fs::rename(&tmp_path, &req_path).is_err() {
        let _ = fs::remove_file(&tmp_path);
        return false;
    }

    let deadline = Instant::now() + FORWARD_ACK_TIMEOUT;
    while Instant::now() < deadline {
        if !req_path.exists() {
            return true;
        }
        thread::sleep(Duration::from_millis(25));
    }

    // Primary did not consume in time — clean up our request and launch normally
    let _ = fs::remove_file(&req_path);
    false
}

fn epoch_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn another_live_owner(alive_path: &Path, my_pid: u32) -> bool {
    let Some((owner_pid, ts_ms)) = read_heartbeat(alive_path) else {
        return false;
    };
    owner_pid != my_pid && epoch_millis().saturating_sub(ts_ms) <= ALIVE_STALE_MS
}

fn write_heartbeat(ipc_dir: &Path, pid: u32) -> Result<(), String> {
    let tmp = ipc_dir.join(format!(".instance.{pid}.tmp"));
    let target = ipc_dir.join(ALIVE_FILE);
    let content = format!("pid={pid}\nts={}\n", epoch_millis());
    fs::write(&tmp, content.as_bytes()).map_err(|e| e.to_string())?;
    if let Err(e) = fs::rename(&tmp, &target) {
        let _ = fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(())
}

fn read_heartbeat(path: &Path) -> Option<(u32, u128)> {
    let content = fs::read_to_string(path).ok()?;
    let mut pid: Option<u32> = None;
    let mut ts: Option<u128> = None;
    for line in content.lines() {
        if let Some(v) = line.strip_prefix("pid=") {
            pid = v.trim().parse().ok();
        } else if let Some(v) = line.strip_prefix("ts=") {
            ts = v.trim().parse().ok();
        }
    }
    Some((pid?, ts?))
}

fn read_requests(ipc_dir: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(ipc_dir) else {
        return (Vec::new(), Vec::new());
    };
    let mut req_files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("open-") && n.ends_with(".req"))
        })
        .collect();
    req_files.sort();

    let mut out = Vec::new();
    for req_path in &req_files {
        let ok_size = fs::symlink_metadata(req_path)
            .map(|m| !m.file_type().is_symlink() && m.is_file() && m.len() <= MAX_REQ_BYTES)
            .unwrap_or(false);
        if ok_size {
            if let Ok(content) = fs::read_to_string(req_path) {
                for line in content.lines() {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        out.push(PathBuf::from(trimmed));
                    }
                }
            }
        }
    }
    (out, req_files)
}

#[cfg(test)]
fn drain_requests(ipc_dir: &Path) -> Vec<PathBuf> {
    let (out, req_files) = read_requests(ipc_dir);
    for req_path in req_files {
        let _ = fs::remove_file(&req_path);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_ipc_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "dax_ipc_test_{label}_{}_{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn listener_receives_forwarded_paths_and_acknowledges() {
        let dir = unique_ipc_dir("roundtrip");
        let woke = Arc::new(AtomicBool::new(false));
        let woke_bg = Arc::clone(&woke);
        // Simulate another PID owning the listener so `try_forward_in_dir` does not treat it as self
        let listener = IpcListener::start_in_dir_with_pid(
            dir.clone(),
            std::process::id().wrapping_add(1),
            move || {
                woke_bg.store(true, Ordering::SeqCst);
            },
        )
        .expect("listener should start");

        let target = PathBuf::from(r"C:\docs\README.md");
        assert!(try_forward_in_dir(&dir, std::slice::from_ref(&target)));

        let received = listener.try_recv_paths();
        assert_eq!(received, vec![target]);
        assert!(woke.load(Ordering::SeqCst));

        drop(listener);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sender_rejects_oversized_payload_without_false_ack() {
        let dir = unique_ipc_dir("oversized_send");
        let listener = IpcListener::start_in_dir_with_pid(
            dir.clone(),
            std::process::id().wrapping_add(1),
            || {},
        )
        .expect("listener should start");

        let huge_path = PathBuf::from("a".repeat((MAX_REQ_BYTES as usize) + 128));
        assert!(!try_forward_in_dir(&dir, &[huge_path]));

        drop(listener);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_heartbeat_returns_false_without_hanging() {
        let dir = unique_ipc_dir("stale");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(ALIVE_FILE), "pid=999999\nts=1\n").unwrap();

        let target = PathBuf::from(r"C:\docs\notes.md");
        assert!(!try_forward_in_dir(&dir, &[target]));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_launch_args_handles_direct_files_subcommand_and_flags() {
        assert_eq!(parse_launch_args(["dax"]), LaunchArgs::default());
        assert_eq!(
            parse_launch_args(["dax", "README.md"]),
            LaunchArgs {
                files: vec![PathBuf::from("README.md")],
                new_window: false,
            }
        );
        assert_eq!(
            parse_launch_args(["dax", "view", "a.md", "b.md"]),
            LaunchArgs {
                files: vec![PathBuf::from("a.md"), PathBuf::from("b.md")],
                new_window: false,
            }
        );
        assert_eq!(
            parse_launch_args(["dax", "--new-window", "doc.md"]),
            LaunchArgs {
                files: vec![PathBuf::from("doc.md")],
                new_window: true,
            }
        );
        assert_eq!(
            parse_launch_args(["dax", "--cwd", "/tmp/project"]),
            LaunchArgs {
                files: vec![PathBuf::from("/tmp/project")],
                new_window: false,
            }
        );
        assert_eq!(
            parse_launch_args(["dax", "-d", "/tmp/project"]),
            LaunchArgs {
                files: vec![PathBuf::from("/tmp/project")],
                new_window: false,
            }
        );
        assert_eq!(
            parse_launch_args(["dax", "--cwd=/tmp/project"]),
            LaunchArgs {
                files: vec![PathBuf::from("/tmp/project")],
                new_window: false,
            }
        );
        assert_eq!(
            parse_launch_args(["dax", r#"C:""#]),
            LaunchArgs {
                files: vec![PathBuf::from(r"C:\")],
                new_window: false,
            }
        );
    }

    #[test]
    fn drain_requests_ignores_and_cleans_up_oversized_req_files() {
        let dir = unique_ipc_dir("oversized");
        fs::create_dir_all(&dir).unwrap();

        let oversized_path = dir.join("open-999-1.req");
        let oversized_payload = "a".repeat((MAX_REQ_BYTES as usize) + 1);
        fs::write(&oversized_path, oversized_payload.as_bytes()).unwrap();

        let valid_path = dir.join("open-999-2.req");
        fs::write(&valid_path, "C:\\docs\\valid.md\n").unwrap();

        let drained = drain_requests(&dir);
        assert_eq!(drained, vec![PathBuf::from(r"C:\docs\valid.md")]);
        assert!(!oversized_path.exists());
        assert!(!valid_path.exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
