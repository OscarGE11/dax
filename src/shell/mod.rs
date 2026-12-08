//! Shell profile discovery, fast OSC 9001 prompt hooks, and pure-Rust Git HEAD reader.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf, Prefix};

use portable_pty::CommandBuilder;

use crate::types::{ShellKind, ShellProfile};

const MAX_GIT_FILE_BYTES: u64 = 4096;

/// Compact bash rc script written to `%LOCALAPPDATA%/daX/dax_bashrc.sh`.
/// Zero external process spawns (no OhMyPosh, no subshells).
const BASHRC_SCRIPT: &str = "\
# daX lightweight prompt hook (no OhMyPosh)
export TERM=xterm-256color
export COLORTERM=truecolor
alias ls='ls --color=auto'

__dax_in_cmd=0
__dax_cmd_start=0
__dax_in_prompt=1
__dax_now=0

__dax_now_ms() {
  local t=\"$EPOCHREALTIME\"
  if [[ -n \"$t\" ]]; then
    local sec=\"${t%%[.,]*}\"
    local frac=\"${t#*[.,]}\"
    frac=\"${frac}000\"
    __dax_now=$(( 10#$sec * 1000 + 10#${frac:0:3} ))
  else
    __dax_now=$(( SECONDS * 1000 ))
  fi
}

__dax_preexec() {
  if [[ \"$__dax_in_prompt\" -eq 1 || \"$BASH_COMMAND\" == \"$PROMPT_COMMAND\" ]]; then
    return
  fi
  if [[ \"$__dax_in_cmd\" -eq 0 ]]; then
    __dax_in_cmd=1
    __dax_now_ms
    __dax_cmd_start=$__dax_now
  fi
}

__dax_prompt_cmd() {
  local exit_code=$?
  __dax_in_prompt=1
  local dur=0
  if [[ \"$__dax_in_cmd\" -eq 1 ]]; then
    __dax_now_ms
    dur=$(( __dax_now - __dax_cmd_start ))
    if (( dur < 0 )); then dur=0; fi
    __dax_in_cmd=0
  fi
  local u=\"${USER:-${USERNAME:-user}}\"
  printf '\\033]9001;user=%s;ms=%s;exit=%s;cwd=%s\\007' \"$u\" \"$dur\" \"$exit_code\" \"$PWD\"
  __dax_in_prompt=0
}

PS1=\"\"
PROMPT_COMMAND='__dax_prompt_cmd'
trap '__dax_preexec' DEBUG
";

/// Fast PowerShell prompt hook compatible with both PowerShell 7 (`pwsh`) and Windows PowerShell 5.1.
/// Uses single quotes only to avoid Windows command-line double-quote escaping issues.
const PWSH_PROMPT_SCRIPT: &str = "\
$global:__dax_hid=0; \
function prompt { \
$ok=$?; $lc=$LASTEXITCODE; \
$ec=if($ok){0}elseif($lc){$lc}else{1}; \
$h=Get-History -Count 1 -ErrorAction SilentlyContinue; \
$ms=0; \
if($h -and $h.Id -ne $global:__dax_hid){ \
$global:__dax_hid=$h.Id; \
$ms=[int64][Math]::Max(0,($h.EndExecutionTime-$h.StartExecutionTime).TotalMilliseconds) \
}; \
$u=$env:USERNAME; if(-not $u){$u='user'}; \
$p=(Get-Location).Path; \
[Console]::Write(([string][char]27)+']9001;user='+$u+';ms='+$ms+';exit='+$ec+';cwd='+$p+([char]7)); \
return ' ' \
}";

/// Discover available Windows shell profiles in priority order: `GitBash`, `PowerShell`, `Cmd`.
pub fn discover_profiles() -> Vec<ShellProfile> {
    vec![
        discover_git_bash(),
        discover_powershell(),
        discover_cmd(),
    ]
}

/// Return the highest-priority available shell profile (`GitBash` -> `PowerShell` -> `Cmd`).
pub fn default_profile() -> ShellProfile {
    let profiles = discover_profiles();
    for kind in [ShellKind::GitBash, ShellKind::PowerShell, ShellKind::Cmd] {
        if let Some(p) = profiles.iter().find(|p| p.kind == kind && p.available) {
            return p.clone();
        }
    }
    profiles
        .into_iter()
        .find(|p| p.kind == ShellKind::Cmd)
        .unwrap_or_else(|| ShellProfile {
            kind: ShellKind::Cmd,
            name: ShellKind::Cmd.display_name().to_string(),
            executable: "cmd.exe".to_string(),
            args: Vec::new(),
            available: false,
        })
}

/// Pure-Rust, zero-subprocess `.git/HEAD` reader (<1ms).
///
/// Walks up ancestors looking for `.git` (supports both normal `.git` directories and
/// worktree/submodule `.git` files containing `gitdir: ...`).
/// Returns the branch name for `ref: refs/heads/<branch>` or a 7-char short SHA for detached HEAD.
pub fn detect_git_branch(path: &Path) -> Option<String> {
    let normalized = normalize_fs_path(path);
    if !is_safe_local_disk_path(&normalized) {
        return None;
    }
    let start = match fs::metadata(&normalized) {
        Ok(meta) if meta.is_file() => normalized.parent()?.to_path_buf(),
        _ => normalized,
    };

    for ancestor in start.ancestors().take(64) {
        let dot_git = ancestor.join(".git");
        let meta = match fs::metadata(&dot_git) {
            Ok(m) => m,
            Err(_) => continue,
        };

        let head_path = if meta.is_dir() {
            dot_git.join("HEAD")
        } else if meta.is_file() {
            let content = read_small_file_to_string(&dot_git)?;
            let gitdir_raw = content.lines().find_map(|line| {
                let trimmed = line.trim();
                let rest = trimmed.strip_prefix("gitdir:")?;
                Some(rest.trim())
            })?;
            let gitdir_path = Path::new(gitdir_raw);
            let resolved = if gitdir_path.is_absolute() {
                gitdir_path.to_path_buf()
            } else {
                ancestor.join(gitdir_path)
            };
            resolved.join("HEAD")
        } else {
            return None;
        };

        if !is_safe_local_disk_path(&head_path) {
            return None;
        }
        return parse_head_file(&head_path);
    }

    None
}

/// Normalize Windows (`C:\Users\alice\...`) and MSYS (`/c/Users/alice/...`) paths,
/// replace the user's home directory with `~`, and shorten deep paths (>3 components).
pub fn shorten_path(raw: &str) -> String {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .ok();
    shorten_path_with_home(raw, home.as_deref())
}

/// Build a fast, zero-OhMyPosh `portable_pty::CommandBuilder` for the given shell profile.
pub fn build_launch_command(
    profile: &ShellProfile,
    cwd: Option<&Path>,
) -> Result<CommandBuilder, String> {
    if profile.executable.trim().is_empty() {
        return Err(format!(
            "Shell profile '{}' has an empty executable path",
            profile.name
        ));
    }

    let mut cmd = CommandBuilder::new(&profile.executable);
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");

    if let Some(dir) = cwd {
        cmd.cwd(dir);
    }

    match profile.kind {
        ShellKind::GitBash => {
            let rc_path = ensure_dax_bashrc()?;
            let rc_arg = rc_path.to_string_lossy().replace('\\', "/");
            cmd.arg("--rcfile");
            cmd.arg(rc_arg);
            cmd.arg("-i");
        }
        ShellKind::PowerShell => {
            cmd.arg("-NoLogo");
            cmd.arg("-NoProfile");
            cmd.arg("-NoExit");
            cmd.arg("-Command");
            cmd.arg(PWSH_PROMPT_SCRIPT);
        }
        ShellKind::Cmd => {
            let user = std::env::var("USERNAME")
                .unwrap_or_else(|_| "user".to_string())
                .replace([';', '$', '\r', '\n'], "");
            let prompt_val = format!("$E]9001;user={user};ms=0;exit=0;cwd=$P$E\\");
            cmd.env("PROMPT", prompt_val);
        }
    }

    Ok(cmd)
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

fn discover_git_bash() -> ShellProfile {
    let mut candidates: Vec<PathBuf> = vec![
        PathBuf::from(r"C:\Program Files\Git\bin\bash.exe"),
        PathBuf::from(r"C:\Program Files (x86)\Git\bin\bash.exe"),
    ];
    if let Some(pf) = std::env::var_os("ProgramW6432") {
        candidates.push(PathBuf::from(pf).join(r"Git\bin\bash.exe"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local).join(r"Programs\Git\bin\bash.exe"));
    }

    let found = candidates
        .into_iter()
        .find(|p| p.is_file())
        .or_else(|| find_in_path("bash.exe", |p| !is_wsl_bash(p)));

    match found {
        Some(path) => ShellProfile {
            kind: ShellKind::GitBash,
            name: ShellKind::GitBash.display_name().to_string(),
            executable: path.to_string_lossy().into_owned(),
            args: vec!["-i".to_string()],
            available: true,
        },
        None => ShellProfile {
            kind: ShellKind::GitBash,
            name: ShellKind::GitBash.display_name().to_string(),
            executable: "bash.exe".to_string(),
            args: vec!["-i".to_string()],
            available: false,
        },
    }
}

fn discover_powershell() -> ShellProfile {
    // Prefer standard trusted installation paths before searching PATH to avoid PATH hijacking.
    let mut pwsh_candidates: Vec<PathBuf> = vec![PathBuf::from(
        r"C:\Program Files\PowerShell\7\pwsh.exe",
    )];
    if let Some(pf) = std::env::var_os("ProgramW6432") {
        pwsh_candidates.push(PathBuf::from(pf).join(r"PowerShell\7\pwsh.exe"));
    }

    let sys_root = std::env::var_os("SystemRoot").unwrap_or_else(|| OsString::from(r"C:\Windows"));
    let win_powershell =
        PathBuf::from(&sys_root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");

    let found = pwsh_candidates
        .into_iter()
        .find(|p| p.is_file())
        .or_else(|| find_in_path("pwsh.exe", |_| true))
        .or_else(|| win_powershell.is_file().then_some(win_powershell))
        .or_else(|| find_in_path("powershell.exe", |_| true));

    match found {
        Some(path) => ShellProfile {
            kind: ShellKind::PowerShell,
            name: ShellKind::PowerShell.display_name().to_string(),
            executable: path.to_string_lossy().into_owned(),
            args: vec!["-NoLogo".to_string(), "-NoProfile".to_string()],
            available: true,
        },
        None => ShellProfile {
            kind: ShellKind::PowerShell,
            name: ShellKind::PowerShell.display_name().to_string(),
            executable: "powershell.exe".to_string(),
            args: vec!["-NoLogo".to_string(), "-NoProfile".to_string()],
            available: false,
        },
    }
}

fn discover_cmd() -> ShellProfile {
    let sys_root = std::env::var_os("SystemRoot").unwrap_or_else(|| OsString::from(r"C:\Windows"));
    let sys_cmd = PathBuf::from(sys_root).join(r"System32\cmd.exe");

    let found = sys_cmd
        .is_file()
        .then_some(sys_cmd)
        .or_else(|| {
            std::env::var_os("COMSPEC")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute() && p.is_file())
        })
        .or_else(|| find_in_path("cmd.exe", |_| true));

    match found {
        Some(path) => ShellProfile {
            kind: ShellKind::Cmd,
            name: ShellKind::Cmd.display_name().to_string(),
            executable: path.to_string_lossy().into_owned(),
            args: Vec::new(),
            available: true,
        },
        None => ShellProfile {
            kind: ShellKind::Cmd,
            name: ShellKind::Cmd.display_name().to_string(),
            executable: "cmd.exe".to_string(),
            args: Vec::new(),
            available: false,
        },
    }
}

fn is_wsl_bash(path: &Path) -> bool {
    let lower = path.to_string_lossy().to_ascii_lowercase().replace('/', "\\");
    lower.ends_with(r"\system32\bash.exe")
        || lower.ends_with(r"\syswow64\bash.exe")
        || lower.ends_with(r"\windowsapps\bash.exe")
}

fn find_in_path(exe_name: &str, predicate: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        if dir.as_os_str().is_empty() || !dir.is_absolute() {
            continue;
        }
        let candidate = dir.join(exe_name);
        if candidate.is_file() && predicate(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_safe_local_disk_path(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    if raw.starts_with(r"\\") || raw.starts_with("//") {
        return false;
    }
    match path.components().next() {
        Some(Component::Prefix(prefix)) => matches!(prefix.kind(), Prefix::Disk(_)),
        Some(Component::RootDir) => !cfg!(windows),
        _ => false,
    }
}

fn read_small_file_to_string(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut buf = String::new();
    file.take(MAX_GIT_FILE_BYTES).read_to_string(&mut buf).ok()?;
    Some(buf)
}

fn ensure_dax_bashrc() -> Result<PathBuf, String> {
    let base_dir = std::env::var_os("LOCALAPPDATA")
        .map(|d| PathBuf::from(d).join("daX"))
        .unwrap_or_else(std::env::temp_dir);
    fs::create_dir_all(&base_dir)
        .map_err(|e| format!("Failed to create '{}': {e}", base_dir.display()))?;

    let rc_path = base_dir.join("dax_bashrc.sh");
    let already_current = fs::read_to_string(&rc_path)
        .map(|existing| existing == BASHRC_SCRIPT)
        .unwrap_or(false);

    if !already_current {
        let tmp_name = format!("dax_bashrc.{}.tmp", std::process::id());
        let tmp_path = base_dir.join(tmp_name);
        fs::write(&tmp_path, BASHRC_SCRIPT)
            .map_err(|e| format!("Failed to write '{}': {e}", tmp_path.display()))?;
        if fs::rename(&tmp_path, &rc_path).is_err() {
            // On Windows, rename fails if target already exists; fall back to atomic-ish replace.
            let _ = fs::remove_file(&rc_path);
            fs::rename(&tmp_path, &rc_path).or_else(|_| {
                let _ = fs::remove_file(&tmp_path);
                fs::write(&rc_path, BASHRC_SCRIPT)
            })
            .map_err(|e| format!("Failed to update '{}': {e}", rc_path.display()))?;
        }
    }
    Ok(rc_path)
}

fn parse_head_file(head_path: &Path) -> Option<String> {
    let content = read_small_file_to_string(head_path)?;
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(rest) = trimmed.strip_prefix("ref:") {
        let reference = rest.trim();
        if let Some(branch) = reference.strip_prefix("refs/heads/") {
            return (!branch.is_empty()).then(|| branch.to_string());
        }
        if let Some(tag) = reference.strip_prefix("refs/tags/") {
            return (!tag.is_empty()).then(|| tag.to_string());
        }
        return (!reference.is_empty()).then(|| reference.to_string());
    }

    if trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(trimmed.chars().take(7).collect());
    }

    None
}

/// Converts MSYS paths like `/c/Users/...` into Windows paths `C:\Users\...` when the
/// input path does not exist verbatim on disk.
fn normalize_fs_path(path: &Path) -> PathBuf {
    if path.exists() {
        return path.to_path_buf();
    }
    if let Some(s) = path.to_str() {
        if let Some(win) = msys_to_windows_slash(s) {
            return PathBuf::from(win.replace('/', "\\"));
        }
    }
    path.to_path_buf()
}

/// Convert `/c` or `/c/...` (MSYS drive notation) to `C:/` or `C:/...`.
fn msys_to_windows_slash(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    if bytes.len() >= 2 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() {
        if bytes.len() == 2 {
            let drive = (bytes[1] as char).to_ascii_uppercase();
            return Some(format!("{drive}:/"));
        }
        if bytes[2] == b'/' {
            let drive = (bytes[1] as char).to_ascii_uppercase();
            return Some(format!("{drive}:{}", &input[2..]));
        }
    }
    None
}

fn normalize_slash_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let mut s = trimmed.replace('\\', "/");
    if let Some(converted) = msys_to_windows_slash(&s) {
        s = converted;
    }

    // Collapse duplicate slashes (preserving leading `//` only if UNC, otherwise single `/`).
    let mut collapsed = String::with_capacity(s.len());
    let mut prev_slash = false;
    for ch in s.chars() {
        if ch == '/' {
            if !prev_slash {
                collapsed.push('/');
            }
            prev_slash = true;
        } else {
            collapsed.push(ch);
            prev_slash = false;
        }
    }
    s = collapsed;

    // Uppercase Windows drive letter (`c:/...` -> `C:/...`).
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = (bytes[0] as char).to_ascii_uppercase();
        s = format!("{drive}{}", &s[1..]);
    }

    // Trim trailing slash unless root (`/` or `C:/`).
    while s.len() > 1 && s.ends_with('/') {
        if s.len() == 3 && s.as_bytes()[1] == b':' {
            break;
        }
        s.pop();
    }

    s
}

pub(crate) fn shorten_path_with_home(raw: &str, home: Option<&str>) -> String {
    let mut norm = normalize_slash_path(raw);
    if norm.is_empty() {
        return norm;
    }

    if let Some(home_raw) = home {
        let home_norm = normalize_slash_path(home_raw);
        if !home_norm.is_empty() && home_norm != "/" {
            if norm.eq_ignore_ascii_case(&home_norm) {
                norm = "~".to_string();
            } else if norm.len() > home_norm.len()
                && norm
                    .get(..home_norm.len())
                    .map(|p| p.eq_ignore_ascii_case(&home_norm))
                    .unwrap_or(false)
                && norm.as_bytes()[home_norm.len()] == b'/'
            {
                norm = format!("~{}", &norm[home_norm.len()..]);
            }
        }
    }

    // Split into (prefix, trailing segments) for depth shortening.
    let (prefix, rest): (&str, Vec<&str>) = if norm == "~" {
        return "~".to_string();
    } else if let Some(after) = norm.strip_prefix("~/") {
        ("~", after.split('/').filter(|s| !s.is_empty()).collect())
    } else if norm.len() >= 2
        && norm.as_bytes()[0].is_ascii_alphabetic()
        && norm.as_bytes()[1] == b':'
    {
        let drive = &norm[..2];
        let after = norm[2..].trim_start_matches('/');
        if after.is_empty() {
            return format!("{drive}/");
        }
        (drive, after.split('/').filter(|s| !s.is_empty()).collect())
    } else if let Some(after) = norm.strip_prefix('/') {
        if after.is_empty() {
            return "/".to_string();
        }
        ("", after.split('/').filter(|s| !s.is_empty()).collect())
    } else {
        let parts: Vec<&str> = norm.split('/').filter(|s| !s.is_empty()).collect();
        if parts.len() > 3 {
            let n = parts.len();
            return format!("{}/.../{}/{}", parts[0], parts[n - 2], parts[n - 1]);
        }
        return norm;
    };

    // Total components = 1 (prefix) + rest.len(). Shorten when > 3 components (rest.len() > 2).
    if rest.len() > 2 {
        let n = rest.len();
        format!("{prefix}/.../{}/{}", rest[n - 2], rest[n - 1])
    } else if prefix.is_empty() {
        format!("/{}", rest.join("/"))
    } else {
        format!("{prefix}/{}", rest.join("/"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "dax_test_{label}_{}_{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn discover_profiles_order_and_availability() {
        let profiles = discover_profiles();
        assert_eq!(profiles.len(), 3);
        assert_eq!(profiles[0].kind, ShellKind::GitBash);
        assert_eq!(profiles[1].kind, ShellKind::PowerShell);
        assert_eq!(profiles[2].kind, ShellKind::Cmd);

        for p in &profiles {
            assert_eq!(p.name, p.kind.display_name());
            if p.available {
                assert!(
                    Path::new(&p.executable).is_file(),
                    "Available profile '{}' should point to an existing file: {}",
                    p.name,
                    p.executable
                );
            }
        }

        // On Windows, CMD and PowerShell are always available.
        #[cfg(windows)]
        {
            assert!(profiles[1].available, "PowerShell should be available on Windows");
            assert!(profiles[2].available, "CMD should be available on Windows");
        }

        // If Git Bash is detected, it must not resolve to WSL's System32\bash.exe.
        if profiles[0].available {
            assert!(!is_wsl_bash(Path::new(&profiles[0].executable)));
        }

        let def = default_profile();
        if profiles[0].available {
            assert_eq!(def.kind, ShellKind::GitBash);
        } else if profiles[1].available {
            assert_eq!(def.kind, ShellKind::PowerShell);
        } else {
            assert_eq!(def.kind, ShellKind::Cmd);
        }
    }

    #[test]
    fn shorten_path_windows_and_msys() {
        let home = Some(r"C:\Users\alice");

        // Exact home directory (Windows & MSYS, case-insensitive)
        assert_eq!(shorten_path_with_home(r"C:\Users\alice", home), "~");
        assert_eq!(shorten_path_with_home(r"C:\Users\alice\", home), "~");
        assert_eq!(shorten_path_with_home("/c/Users/alice", home), "~");
        assert_eq!(shorten_path_with_home("/c/users/ALICE/", home), "~");

        // Shallow paths under home (<=3 components total)
        assert_eq!(
            shorten_path_with_home(r"C:\Users\alice\projects", home),
            "~/projects"
        );
        assert_eq!(
            shorten_path_with_home("/c/Users/alice/work/projects", home),
            "~/work/projects"
        );

        // Deep paths under home (>3 components)
        assert_eq!(
            shorten_path_with_home(r"C:\Users\alice\work\projects\Terminal", home),
            "~/.../projects/Terminal"
        );
        assert_eq!(
            shorten_path_with_home("/c/Users/alice/work/projects/Terminal", home),
            "~/.../projects/Terminal"
        );
        assert_eq!(
            shorten_path_with_home(r"C:\Users\alice\a\b\c\d\e", home),
            "~/.../d/e"
        );

        // Prefix boundary: must not falsely match `C:\Users\alice2`
        assert_eq!(
            shorten_path_with_home(r"C:\Users\alice2", home),
            "C:/Users/alice2"
        );

        // Non-home drive paths and roots
        assert_eq!(shorten_path_with_home(r"C:\", home), "C:/");
        assert_eq!(shorten_path_with_home("/c", home), "C:/");
        assert_eq!(shorten_path_with_home("/d/", home), "D:/");
        assert_eq!(shorten_path_with_home(r"D:\work\repo", home), "D:/work/repo");
        assert_eq!(
            shorten_path_with_home(r"D:\work\a\b\c\Terminal", home),
            "D:/.../c/Terminal"
        );
        assert_eq!(
            shorten_path_with_home("/usr/local/share/doc/dax", home),
            "/.../doc/dax"
        );
    }

    #[test]
    fn detect_git_branch_normal_detached_and_worktree() {
        // 1. Normal .git/HEAD branch (including nested subdirectory and slash in branch name)
        let repo = unique_temp_dir("git_branch");
        let dot_git = repo.join(".git");
        let nested = repo.join("src").join("shell");
        fs::create_dir_all(&dot_git).unwrap();
        fs::create_dir_all(&nested).unwrap();
        fs::write(dot_git.join("HEAD"), "ref: refs/heads/feat/native-rust-terminal\n").unwrap();

        assert_eq!(
            detect_git_branch(&repo).as_deref(),
            Some("feat/native-rust-terminal")
        );
        assert_eq!(
            detect_git_branch(&nested).as_deref(),
            Some("feat/native-rust-terminal")
        );

        // 2. Detached HEAD returns 7-char short SHA
        fs::write(
            dot_git.join("HEAD"),
            "0123456789abcdef0123456789abcdef01234567\n",
        )
        .unwrap();
        assert_eq!(detect_git_branch(&nested).as_deref(), Some("0123456"));

        // 3. Worktree / submodule .git file pointing to external gitdir
        let wt_root = unique_temp_dir("git_worktree");
        let real_gitdir = wt_root.join("real_gitdir");
        let wt_dir = wt_root.join("wt");
        let wt_sub = wt_dir.join("deep");
        fs::create_dir_all(&real_gitdir).unwrap();
        fs::create_dir_all(&wt_sub).unwrap();
        fs::write(real_gitdir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(
            wt_dir.join(".git"),
            format!("gitdir: {}\n", real_gitdir.display()),
        )
        .unwrap();

        assert_eq!(detect_git_branch(&wt_sub).as_deref(), Some("main"));

        // 4. Relative gitdir in .git file
        fs::write(wt_dir.join(".git"), "gitdir: ../real_gitdir\n").unwrap();
        assert_eq!(detect_git_branch(&wt_sub).as_deref(), Some("main"));

        // 5. MSYS-style path (/c/...) resolves cleanly on Windows
        #[cfg(windows)]
        {
            let repo_str = repo.to_string_lossy();
            if repo_str.len() >= 3 && repo_str.as_bytes()[1] == b':' {
                let drive = (repo_str.as_bytes()[0] as char).to_ascii_lowercase();
                let rest = repo_str[2..].replace('\\', "/");
                let msys_path = format!("/{drive}{rest}");
                assert_eq!(
                    detect_git_branch(Path::new(&msys_path)).as_deref(),
                    Some("0123456")
                );
            }
        }

        // 6. Non-repo directory returns None (temp_dir outside any git repo)
        let non_repo = unique_temp_dir("no_git");
        assert_eq!(detect_git_branch(&non_repo), None);

        // 7. UNC / device paths are rejected without touching the network
        assert_eq!(detect_git_branch(Path::new(r"\\attacker\share\repo")), None);
        assert_eq!(detect_git_branch(Path::new(r"\\?\C:\Windows")), None);

        let _ = fs::remove_dir_all(&repo);
        let _ = fs::remove_dir_all(&wt_root);
        let _ = fs::remove_dir_all(&non_repo);
    }

    #[test]
    fn build_launch_command_for_all_shells() {
        let cwd = std::env::temp_dir();

        // GitBash
        let bash_profile = ShellProfile {
            kind: ShellKind::GitBash,
            name: "Git Bash".to_string(),
            executable: r"C:\Program Files\Git\bin\bash.exe".to_string(),
            args: vec!["-i".to_string()],
            available: true,
        };
        let bash_cmd = build_launch_command(&bash_profile, Some(&cwd)).unwrap();
        let bash_argv: Vec<String> = bash_cmd
            .get_argv()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(bash_argv[0], r"C:\Program Files\Git\bin\bash.exe");
        assert_eq!(bash_argv[1], "--rcfile");
        assert!(bash_argv[2].ends_with("dax_bashrc.sh"));
        assert_eq!(bash_argv[3], "-i");
        assert_eq!(
            bash_cmd.get_env("TERM").and_then(|v| v.to_str()),
            Some("xterm-256color")
        );
        assert_eq!(
            bash_cmd.get_env("COLORTERM").and_then(|v| v.to_str()),
            Some("truecolor")
        );
        let rc_contents = fs::read_to_string(&bash_argv[2]).unwrap();
        assert!(rc_contents.contains("9001;user="));
        assert!(rc_contents.contains("EPOCHREALTIME"));
        assert!(rc_contents.contains("PS1=\"\""));
        assert!(rc_contents.contains("alias ls='ls --color=auto'"));

        // PowerShell
        let pwsh_profile = ShellProfile {
            kind: ShellKind::PowerShell,
            name: "PowerShell".to_string(),
            executable: "powershell.exe".to_string(),
            args: vec![],
            available: true,
        };
        let pwsh_cmd = build_launch_command(&pwsh_profile, Some(&cwd)).unwrap();
        let pwsh_argv: Vec<String> = pwsh_cmd
            .get_argv()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(pwsh_argv[0], "powershell.exe");
        assert!(pwsh_argv.contains(&"-NoLogo".to_string()));
        assert!(pwsh_argv.contains(&"-NoProfile".to_string()));
        assert!(pwsh_argv.contains(&"-NoExit".to_string()));
        assert!(pwsh_argv.contains(&"-Command".to_string()));
        assert!(pwsh_argv.last().unwrap().contains("9001;user="));

        // CMD
        let cmd_profile = ShellProfile {
            kind: ShellKind::Cmd,
            name: "Command Prompt".to_string(),
            executable: "cmd.exe".to_string(),
            args: vec![],
            available: true,
        };
        let cmd_builder = build_launch_command(&cmd_profile, Some(&cwd)).unwrap();
        let cmd_argv: Vec<String> = cmd_builder
            .get_argv()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(cmd_argv, vec!["cmd.exe"]);
        let cmd_prompt = cmd_builder
            .get_env("PROMPT")
            .expect("CMD should set PROMPT env var")
            .to_string_lossy();
        assert!(cmd_prompt.contains("9001;user="));
        assert!(cmd_prompt.contains(";ms=0;exit=0;cwd=$P$E\\"));
    }
}
