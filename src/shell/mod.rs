//! Shell profile discovery, fast OSC 9001 prompt hooks, and pure-Rust Git HEAD reader.

#[cfg(any(all(unix, not(target_os = "macos")), test))]
use std::ffi::OsStr;
#[cfg(windows)]
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::atomic::{AtomicU64, Ordering};

use portable_pty::CommandBuilder;

use crate::types::{ShellKind, ShellProfile};

const MAX_GIT_FILE_BYTES: u64 = 4096;

/// Compact bash rc script written to the per-user daX data directory.
/// Zero external process spawns (no OhMyPosh, no subshells).
const BASHRC_SCRIPT: &str = "\
# daX lightweight prompt hook (no OhMyPosh)
case \"$OSTYPE\" in
  msys*|cygwin*) ;;
  *)
    if [[ -z \"${__DAX_BASHRC_SOURCED:-}\" ]]; then
      __DAX_BASHRC_SOURCED=1
      if [[ -r /etc/bash.bashrc ]]; then
        source /etc/bash.bashrc
      fi
      if [[ -n \"${HOME:-}\" && \"$HOME\" == /* && -r \"$HOME/.bashrc\" && \"$HOME/.bashrc\" != \"${BASH_SOURCE[0]:-}\" ]]; then
        source \"$HOME/.bashrc\"
      fi
    fi
    ;;
esac
export TERM=xterm-256color
export COLORTERM=truecolor
shopt -s histappend
HISTCONTROL=\"${HISTCONTROL:-ignoredups}\"
HISTSIZE=\"${HISTSIZE:-5000}\"
HISTFILESIZE=\"${HISTFILESIZE:-10000}\"
case \"$OSTYPE\" in
  darwin*)
    export CLICOLOR=1
    if [[ -d /opt/homebrew/bin && \":$PATH:\" != *\":/opt/homebrew/bin:\"* ]]; then
      export PATH=\"/opt/homebrew/bin:/opt/homebrew/sbin:$PATH\"
    fi
    ;;
  *)
    alias ls >/dev/null 2>&1 || alias ls='ls --color=auto'
    ;;
esac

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
    history -a 2>/dev/null || true
  fi
  local u=\"${USER:-${USERNAME:-user}}\"
  printf '\\033]9001;user=%s;ms=%s;exit=%s;cwd=%s\\007' \"$u\" \"$dur\" \"$exit_code\" \"$PWD\"
  __dax_in_prompt=0
}

PS1=\"\"
unset PROMPT_COMMAND
PROMPT_COMMAND='__dax_prompt_cmd'
trap '__dax_preexec' DEBUG
";

/// Lightweight Zsh `.zshenv` forwarder inside daX's managed ZDOTDIR.
const ZSHENV_SCRIPT: &str = "\
# daX ZDOTDIR .zshenv forwarder
__dax_orig=\"${DAX_ORIG_ZDOTDIR:-$HOME}\"
if [[ -n \"$__dax_orig\" && \"$__dax_orig\" == /* && \"$__dax_orig\" != \"$ZDOTDIR\" && -r \"$__dax_orig/.zshenv\" ]]; then
  source \"$__dax_orig/.zshenv\"
fi
unset __dax_orig
";

/// Lightweight Zsh `.zprofile` forwarder (loads Homebrew / user login PATH on macOS).
const ZPROFILE_SCRIPT: &str = "\
# daX ZDOTDIR .zprofile forwarder
__dax_orig=\"${DAX_ORIG_ZDOTDIR:-$HOME}\"
if [[ -n \"$__dax_orig\" && \"$__dax_orig\" == /* && \"$__dax_orig\" != \"$ZDOTDIR\" && -r \"$__dax_orig/.zprofile\" ]]; then
  source \"$__dax_orig/.zprofile\"
fi
unset __dax_orig
";

/// Compact Zsh `.zshrc` hook that preserves user environment/aliases and installs
/// daX's native OSC 9001 prompt pill hook.
const ZSHRC_SCRIPT: &str = "\
# daX lightweight Zsh prompt hook
__dax_self=\"$ZDOTDIR\"
if [[ -n \"${DAX_ORIG_ZDOTDIR:-}\" && \"$DAX_ORIG_ZDOTDIR\" != \"$__dax_self\" ]]; then
  export ZDOTDIR=\"$DAX_ORIG_ZDOTDIR\"
else
  unset ZDOTDIR
fi
unset DAX_ORIG_ZDOTDIR
__dax_user_rc=\"${ZDOTDIR:-$HOME}/.zshrc\"
if [[ \"$__dax_user_rc\" != \"$__dax_self/.zshrc\" && -r \"$__dax_user_rc\" ]]; then
  source \"$__dax_user_rc\"
fi
unset __dax_self __dax_user_rc

export TERM=xterm-256color
export COLORTERM=truecolor
export CLICOLOR=1
case \"$OSTYPE\" in
  linux*)
    alias ls >/dev/null 2>&1 || alias ls='ls --color=auto'
    ;;
esac
HISTFILE=\"${HISTFILE:-$HOME/.zsh_history}\"
HISTSIZE=\"${HISTSIZE:-10000}\"
SAVEHIST=\"${SAVEHIST:-10000}\"
setopt APPEND_HISTORY INC_APPEND_HISTORY
setopt prompt_percent
zmodload zsh/datetime 2>/dev/null || true
autoload -Uz add-zsh-hook

typeset -g __dax_in_cmd=0
typeset -g __dax_cmd_start=0
typeset -g __dax_now=0

__dax_now_ms() {
  if [[ -n \"${EPOCHREALTIME:-}\" ]]; then
    local t=\"$EPOCHREALTIME\"
    local sec=\"${t%%[.,]*}\"
    local frac=\"${t#*[.,]}000\"
    __dax_now=$(( 10#${sec:-0} * 1000 + 10#${frac[1,3]:-0} ))
  else
    __dax_now=$(( SECONDS * 1000 ))
  fi
}

__dax_preexec() {
  __dax_in_cmd=1
  __dax_now_ms
  __dax_cmd_start=$__dax_now
}

__dax_precmd() {
  local exit_code=$?
  local dur=0
  if (( __dax_in_cmd == 1 )); then
    __dax_now_ms
    dur=$(( __dax_now - __dax_cmd_start ))
    if (( dur < 0 )); then dur=0; fi
    __dax_in_cmd=0
  fi
  local u=\"${USER:-user}\"
  local u_esc=\"${u//\\%/%%}\"
  local p_esc=\"${PWD//\\%/%%}\"
  if [[ -o prompt_subst ]]; then
    u_esc=\"${u_esc//\\\\/\\\\\\\\}\"
    u_esc=\"${u_esc//\\$/\\\\\\$}\"
    u_esc=\"${u_esc//\\`/\\\\\\`}\"
    p_esc=\"${p_esc//\\\\/\\\\\\\\}\"
    p_esc=\"${p_esc//\\$/\\\\\\$}\"
    p_esc=\"${p_esc//\\`/\\\\\\`}\"
  fi
  PROMPT=$'%{\\e]9001;user='\"${u_esc}\"';ms='\"${dur}\"';exit='\"${exit_code}\"';cwd='\"${p_esc}\"$'\\a%}'
  RPROMPT=\"\"
}

PROMPT=\"\"
RPROMPT=\"\"
add-zsh-hook preexec __dax_preexec
add-zsh-hook precmd __dax_precmd
";

/// Lightweight Fish prompt hook emitting OSC 9001.
const FISH_PROMPT_SCRIPT: &str = "\
function fish_prompt; \
set -l ec $status; \
set -l dur 0; \
if set -q CMD_DURATION; set dur $CMD_DURATION; end; \
set -l u \"$USER\"; \
if test -z \"$u\"; set u user; end; \
printf '\\033]9001;user=%s;ms=%s;exit=%s;cwd=%s\\007' \"$u\" \"$dur\" \"$ec\" \"$PWD\"; \
end";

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

/// Discover available shell profiles in priority order for the current OS.
/// - Windows: `GitBash`, `PowerShell`, `Cmd`
/// - macOS: `Zsh`, `Bash`, `Fish`
/// - Linux / other Unix: `Bash`, `Zsh`, `Fish`
pub fn discover_profiles() -> Vec<ShellProfile> {
    #[cfg(windows)]
    {
        vec![discover_git_bash(), discover_powershell(), discover_cmd()]
    }
    #[cfg(target_os = "macos")]
    {
        vec![discover_zsh(), discover_unix_bash(), discover_fish()]
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        vec![discover_unix_bash(), discover_zsh(), discover_fish()]
    }
}

/// Return the highest-priority available shell profile for the current OS.
pub fn default_profile() -> ShellProfile {
    let profiles = discover_profiles();
    default_profile_from(&profiles)
}

/// Resolve the active default shell profile, honoring `preferred` when that profile is available
/// and gracefully falling back to the OS default otherwise.
pub fn resolve_default_profile(
    profiles: &[ShellProfile],
    preferred: Option<ShellKind>,
) -> ShellProfile {
    if let Some(kind) = preferred {
        if let Some(p) = profiles.iter().find(|p| p.kind == kind && p.available) {
            return p.clone();
        }
    }
    default_profile_from(profiles)
}

/// Return the highest-priority available OS default shell profile from a discovered list.
pub fn default_profile_from(profiles: &[ShellProfile]) -> ShellProfile {
    #[cfg(windows)]
    {
        for kind in [ShellKind::GitBash, ShellKind::PowerShell, ShellKind::Cmd] {
            if let Some(p) = profiles.iter().find(|p| p.kind == kind && p.available) {
                return p.clone();
            }
        }
        profiles
            .iter()
            .find(|p| p.kind == ShellKind::Cmd)
            .cloned()
            .unwrap_or_else(|| ShellProfile {
                kind: ShellKind::Cmd,
                name: ShellKind::Cmd.display_name().to_string(),
                executable: "cmd.exe".to_string(),
                args: Vec::new(),
                available: false,
            })
    }

    #[cfg(not(windows))]
    {
        // Respect user's configured $SHELL if it matches one of the discovered available shells.
        if let Ok(shell_env) = std::env::var("SHELL") {
            let name = Path::new(&shell_env)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            let preferred = match name {
                "zsh" => Some(ShellKind::Zsh),
                "bash" => Some(ShellKind::Bash),
                "fish" => Some(ShellKind::Fish),
                _ => None,
            };
            if let Some(kind) = preferred {
                if let Some(p) = profiles.iter().find(|p| p.kind == kind && p.available) {
                    return p.clone();
                }
            }
        }

        let fallback_order = if cfg!(target_os = "macos") {
            [ShellKind::Zsh, ShellKind::Bash, ShellKind::Fish]
        } else {
            [ShellKind::Bash, ShellKind::Zsh, ShellKind::Fish]
        };
        for kind in fallback_order {
            if let Some(p) = profiles.iter().find(|p| p.kind == kind && p.available) {
                return p.clone();
            }
        }
        profiles.first().cloned().unwrap_or_else(|| {
            if cfg!(target_os = "macos") {
                ShellProfile {
                    kind: ShellKind::Zsh,
                    name: ShellKind::Zsh.display_name().to_string(),
                    executable: "/bin/zsh".to_string(),
                    args: vec!["-i".to_string(), "-l".to_string()],
                    available: false,
                }
            } else {
                ShellProfile {
                    kind: ShellKind::Bash,
                    name: ShellKind::Bash.display_name().to_string(),
                    executable: "/bin/bash".to_string(),
                    args: vec!["-i".to_string()],
                    available: false,
                }
            }
        })
    }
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
    // A launcher may disable colors for its own output. daX renders ANSI colors.
    cmd.env_remove("NO_COLOR");

    if let Some(dir) = cwd {
        cmd.cwd(dir);
    }

    match profile.kind {
        ShellKind::GitBash | ShellKind::Bash => {
            let rc_path = ensure_dax_bashrc()?;
            let rc_arg = if cfg!(windows) {
                rc_path.to_string_lossy().replace('\\', "/")
            } else {
                rc_path.to_string_lossy().into_owned()
            };
            cmd.arg("--rcfile");
            cmd.arg(rc_arg);
            cmd.arg("-i");
        }
        ShellKind::Zsh => {
            let zdotdir = ensure_dax_zdotdir()?;
            if let Ok(orig) = std::env::var("ZDOTDIR") {
                if !orig.is_empty() && Path::new(&orig) != zdotdir.as_path() {
                    cmd.env("DAX_ORIG_ZDOTDIR", orig);
                }
            }
            cmd.env("ZDOTDIR", zdotdir.to_string_lossy().into_owned());
            cmd.arg("-i");
            cmd.arg("-l");
        }
        ShellKind::Fish => {
            cmd.arg("-i");
            cmd.arg("-C");
            cmd.arg(FISH_PROMPT_SCRIPT);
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

#[cfg(windows)]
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

#[cfg(windows)]
fn discover_powershell() -> ShellProfile {
    // Prefer standard trusted installation paths before searching PATH to avoid PATH hijacking.
    let mut pwsh_candidates: Vec<PathBuf> =
        vec![PathBuf::from(r"C:\Program Files\PowerShell\7\pwsh.exe")];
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

#[cfg(windows)]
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

#[cfg(windows)]
fn is_wsl_bash(path: &Path) -> bool {
    let lower = path
        .to_string_lossy()
        .to_ascii_lowercase()
        .replace('/', "\\");
    lower.ends_with(r"\system32\bash.exe")
        || lower.ends_with(r"\syswow64\bash.exe")
        || lower.ends_with(r"\windowsapps\bash.exe")
}

#[cfg(not(windows))]
fn discover_unix_shell(
    kind: ShellKind,
    exe_name: &str,
    trusted_paths: &[&str],
    args: Vec<String>,
) -> ShellProfile {
    let found = trusted_paths
        .iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
        .or_else(|| find_in_path(exe_name, |_| true));

    match found {
        Some(path) => ShellProfile {
            kind,
            name: kind.display_name().to_string(),
            executable: path.to_string_lossy().into_owned(),
            args,
            available: true,
        },
        None => ShellProfile {
            kind,
            name: kind.display_name().to_string(),
            executable: exe_name.to_string(),
            args,
            available: false,
        },
    }
}

#[cfg(not(windows))]
fn discover_zsh() -> ShellProfile {
    let trusted_paths: &[&str] = if cfg!(target_os = "macos") {
        &[
            "/bin/zsh",
            "/opt/homebrew/bin/zsh",
            "/usr/local/bin/zsh",
            "/usr/bin/zsh",
        ]
    } else {
        &["/usr/bin/zsh", "/bin/zsh", "/usr/local/bin/zsh"]
    };
    discover_unix_shell(
        ShellKind::Zsh,
        "zsh",
        trusted_paths,
        vec!["-i".to_string(), "-l".to_string()],
    )
}

#[cfg(not(windows))]
fn discover_unix_bash() -> ShellProfile {
    let trusted_paths: &[&str] = if cfg!(target_os = "macos") {
        &[
            "/opt/homebrew/bin/bash",
            "/usr/local/bin/bash",
            "/bin/bash",
            "/usr/bin/bash",
        ]
    } else {
        &["/usr/bin/bash", "/bin/bash", "/usr/local/bin/bash"]
    };
    discover_unix_shell(
        ShellKind::Bash,
        "bash",
        trusted_paths,
        vec!["-i".to_string()],
    )
}

#[cfg(not(windows))]
fn discover_fish() -> ShellProfile {
    let trusted_paths: &[&str] = if cfg!(target_os = "macos") {
        &[
            "/opt/homebrew/bin/fish",
            "/usr/local/bin/fish",
            "/usr/bin/fish",
            "/bin/fish",
        ]
    } else {
        &["/usr/bin/fish", "/bin/fish", "/usr/local/bin/fish"]
    };
    discover_unix_shell(
        ShellKind::Fish,
        "fish",
        trusted_paths,
        vec!["-i".to_string()],
    )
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

pub(crate) fn is_safe_local_disk_path(path: &Path) -> bool {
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
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let file = File::open(path).ok()?;
    let mut buf = String::new();
    file.take(MAX_GIT_FILE_BYTES)
        .read_to_string(&mut buf)
        .ok()?;
    Some(buf)
}

#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn is_xdg_absolute_path(path: &Path) -> bool {
    #[cfg(unix)]
    {
        path.is_absolute()
    }
    #[cfg(not(unix))]
    {
        matches!(path.components().next(), Some(Component::RootDir)) || path.is_absolute()
    }
}

/// Resolve the XDG config directory for daX according to the XDG Base Directory Specification:
/// ignores `XDG_CONFIG_HOME` if empty or not an absolute path, falling back to `$HOME/.config/daX`.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
pub(crate) fn resolve_xdg_config_dir(
    xdg: Option<&OsStr>,
    home: Option<&OsStr>,
) -> Result<PathBuf, String> {
    if let Some(dir) = xdg.filter(|v| !v.is_empty()) {
        let path = Path::new(dir);
        if is_xdg_absolute_path(path) {
            return Ok(path.join("daX"));
        }
    }
    if let Some(h) = home.filter(|v| !v.is_empty()) {
        let path = Path::new(h);
        if is_xdg_absolute_path(path) {
            return Ok(path.join(".config").join("daX"));
        }
    }
    Err("Neither XDG_CONFIG_HOME nor HOME is set to an absolute path".to_string())
}

/// Resolve the per-user configuration and managed-hook directory for daX.
/// Fails closed if no per-user base directory environment variable is available
/// (never falls back to the shared system temp root).
pub fn dax_config_dir_checked() -> Result<PathBuf, String> {
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(|d| PathBuf::from(d).join("daX"))
            .ok_or_else(|| "LOCALAPPDATA environment variable is not set".to_string())
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|h| PathBuf::from(h).join("Library/Application Support/daX"))
            .ok_or_else(|| "HOME environment variable is not set".to_string())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let xdg = std::env::var_os("XDG_CONFIG_HOME");
        let home = std::env::var_os("HOME");
        resolve_xdg_config_dir(xdg.as_deref(), home.as_deref())
    }
}

/// Per-user configuration and managed-hook directory for daX (for display/read-only paths).
pub fn dax_config_dir() -> PathBuf {
    dax_config_dir_checked().unwrap_or_else(|_| std::env::temp_dir().join("daX"))
}

pub(crate) fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    let sys_tmp = std::env::temp_dir();
    if dir == sys_tmp || dir.as_os_str().is_empty() {
        return Err(format!(
            "Refusing to use shared/invalid directory '{}' as private daX directory",
            dir.display()
        ));
    }
    fs::create_dir_all(dir).map_err(|e| format!("Failed to create '{}': {e}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("Failed to secure directory '{}': {e}", dir.display()))?;
    }
    Ok(())
}

static MANAGED_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub(crate) fn write_managed_file(
    dir: &Path,
    filename: &str,
    content: &str,
) -> Result<PathBuf, String> {
    let target_path = dir.join(filename);
    let already_current = fs::read_to_string(&target_path)
        .map(|existing| existing == content)
        .unwrap_or(false);

    if !already_current {
        let seq = MANAGED_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_name = format!("{filename}.{}.{seq}.tmp", std::process::id());
        let tmp_path = dir.join(tmp_name);

        let write_result = (|| -> std::io::Result<()> {
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut file = opts.open(&tmp_path)?;
            file.write_all(content.as_bytes())?;
            file.sync_all()?;
            Ok(())
        })();

        if let Err(e) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("Failed to write '{}': {e}", tmp_path.display()));
        }

        if let Err(e) = fs::rename(&tmp_path, &target_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("Failed to update '{}': {e}", target_path.display()));
        }
    }
    Ok(target_path)
}

fn ensure_dax_bashrc() -> Result<PathBuf, String> {
    let base_dir = dax_config_dir_checked()?;
    ensure_private_dir(&base_dir)?;
    write_managed_file(&base_dir, "dax_bashrc.sh", BASHRC_SCRIPT)
}

fn ensure_dax_zdotdir() -> Result<PathBuf, String> {
    let zdotdir = dax_config_dir_checked()?.join("zsh");
    ensure_private_dir(&zdotdir)?;
    write_managed_file(&zdotdir, ".zshenv", ZSHENV_SCRIPT)?;
    write_managed_file(&zdotdir, ".zprofile", ZPROFILE_SCRIPT)?;
    write_managed_file(&zdotdir, ".zshrc", ZSHRC_SCRIPT)?;
    Ok(zdotdir)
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

/// Converts MSYS paths like `/c/Users/...` into Windows paths `C:\Users\...` on Windows
/// when the input path does not exist verbatim on disk.
fn normalize_fs_path(path: &Path) -> PathBuf {
    if path.exists() {
        return path.to_path_buf();
    }
    #[cfg(windows)]
    if let Some(s) = path.to_str() {
        if let Some(win) = msys_to_windows_slash(s) {
            return PathBuf::from(win.replace('/', "\\"));
        }
    }
    path.to_path_buf()
}

/// Convert `/c` or `/c/...` (MSYS drive notation) to `C:/` or `C:/...`.
#[cfg(windows)]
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
    #[cfg(windows)]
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
        let dir =
            std::env::temp_dir().join(format!("dax_test_{label}_{}_{nanos}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn discover_profiles_order_and_availability() {
        let profiles = discover_profiles();
        assert_eq!(profiles.len(), 3);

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

        #[cfg(windows)]
        {
            assert_eq!(profiles[0].kind, ShellKind::GitBash);
            assert_eq!(profiles[1].kind, ShellKind::PowerShell);
            assert_eq!(profiles[2].kind, ShellKind::Cmd);
            assert!(
                profiles[1].available,
                "PowerShell should be available on Windows"
            );
            assert!(profiles[2].available, "CMD should be available on Windows");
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

        #[cfg(target_os = "macos")]
        {
            assert_eq!(profiles[0].kind, ShellKind::Zsh);
            assert_eq!(profiles[1].kind, ShellKind::Bash);
            assert_eq!(profiles[2].kind, ShellKind::Fish);
            assert!(
                profiles.iter().any(|p| p.available),
                "At least one POSIX shell should be available"
            );
            let def = default_profile();
            assert!(def.available);
        }

        #[cfg(all(not(windows), not(target_os = "macos")))]
        {
            assert_eq!(profiles[0].kind, ShellKind::Bash);
            assert_eq!(profiles[1].kind, ShellKind::Zsh);
            assert_eq!(profiles[2].kind, ShellKind::Fish);
            assert!(
                profiles.iter().any(|p| p.available),
                "At least one POSIX shell should be available"
            );
            let def = default_profile();
            assert!(def.available);
        }
    }

    #[test]
    fn shorten_path_windows_and_msys() {
        let home = Some(r"C:\Users\alice");

        // Exact home directory (Windows, case-insensitive)
        assert_eq!(shorten_path_with_home(r"C:\Users\alice", home), "~");
        assert_eq!(shorten_path_with_home(r"C:\Users\alice\", home), "~");
        #[cfg(windows)]
        {
            assert_eq!(shorten_path_with_home("/c/Users/alice", home), "~");
            assert_eq!(shorten_path_with_home("/c/users/ALICE/", home), "~");
        }

        // Shallow paths under home (<=3 components total)
        assert_eq!(
            shorten_path_with_home(r"C:\Users\alice\projects", home),
            "~/projects"
        );
        #[cfg(windows)]
        assert_eq!(
            shorten_path_with_home("/c/Users/alice/work/projects", home),
            "~/work/projects"
        );

        // Deep paths under home (>3 components)
        assert_eq!(
            shorten_path_with_home(r"C:\Users\alice\work\projects\Terminal", home),
            "~/.../projects/Terminal"
        );
        #[cfg(windows)]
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
        #[cfg(windows)]
        {
            assert_eq!(shorten_path_with_home("/c", home), "C:/");
            assert_eq!(shorten_path_with_home("/d/", home), "D:/");
        }
        #[cfg(not(windows))]
        assert_eq!(shorten_path_with_home("/d/work", home), "/d/work");
        assert_eq!(
            shorten_path_with_home(r"D:\work\repo", home),
            "D:/work/repo"
        );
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
        fs::write(
            dot_git.join("HEAD"),
            "ref: refs/heads/feat/native-rust-terminal\n",
        )
        .unwrap();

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
        assert!(pwsh_cmd.get_env("NO_COLOR").is_none());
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

        // Zsh (macOS / Unix)
        let zsh_profile = ShellProfile {
            kind: ShellKind::Zsh,
            name: "Zsh".to_string(),
            executable: "/bin/zsh".to_string(),
            args: vec!["-i".to_string(), "-l".to_string()],
            available: true,
        };
        let zsh_cmd = build_launch_command(&zsh_profile, Some(&cwd)).unwrap();
        let zsh_argv: Vec<String> = zsh_cmd
            .get_argv()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(zsh_argv, vec!["/bin/zsh", "-i", "-l"]);
        let zdotdir = zsh_cmd
            .get_env("ZDOTDIR")
            .expect("Zsh should set managed ZDOTDIR");
        let zshrc = fs::read_to_string(Path::new(zdotdir).join(".zshrc")).unwrap();
        assert!(zshrc.contains("9001;user="));
        assert!(zshrc.contains("setopt prompt_percent"));
        assert!(zshrc.contains("PROMPT=$'%{\\e]9001;user='"));
        assert!(zshrc.contains("add-zsh-hook precmd __dax_precmd"));

        // Fish (macOS / Unix)
        let fish_profile = ShellProfile {
            kind: ShellKind::Fish,
            name: "Fish".to_string(),
            executable: "/opt/homebrew/bin/fish".to_string(),
            args: vec!["-i".to_string()],
            available: true,
        };
        let fish_cmd = build_launch_command(&fish_profile, Some(&cwd)).unwrap();
        let fish_argv: Vec<String> = fish_cmd
            .get_argv()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(fish_argv[0], "/opt/homebrew/bin/fish");
        assert!(fish_argv.contains(&"-C".to_string()));
        assert!(fish_argv.last().unwrap().contains("9001;user="));
    }

    #[test]
    fn resolve_default_profile_honors_available_preference_and_falls_back() {
        let profiles = vec![
            ShellProfile {
                kind: ShellKind::Zsh,
                name: "Zsh".to_string(),
                executable: "/bin/zsh".to_string(),
                args: vec!["-i".to_string(), "-l".to_string()],
                available: true,
            },
            ShellProfile {
                kind: ShellKind::Bash,
                name: "Bash".to_string(),
                executable: "/bin/bash".to_string(),
                args: vec!["-i".to_string()],
                available: true,
            },
            ShellProfile {
                kind: ShellKind::Fish,
                name: "Fish".to_string(),
                executable: "fish".to_string(),
                args: vec!["-i".to_string()],
                available: false,
            },
            ShellProfile {
                kind: ShellKind::GitBash,
                name: "Git Bash".to_string(),
                executable: r"C:\Program Files\Git\bin\bash.exe".to_string(),
                args: vec!["-i".to_string()],
                available: true,
            },
            ShellProfile {
                kind: ShellKind::PowerShell,
                name: "PowerShell".to_string(),
                executable: "powershell.exe".to_string(),
                args: vec![],
                available: true,
            },
            ShellProfile {
                kind: ShellKind::Cmd,
                name: "Command Prompt".to_string(),
                executable: "cmd.exe".to_string(),
                args: vec![],
                available: true,
            },
        ];

        // Explicit available choice wins on every OS
        assert_eq!(
            resolve_default_profile(&profiles, Some(ShellKind::Bash)).kind,
            ShellKind::Bash
        );
        assert_eq!(
            resolve_default_profile(&profiles, Some(ShellKind::PowerShell)).kind,
            ShellKind::PowerShell
        );

        // Unavailable preferred shell falls back cleanly to OS default
        let fallback = resolve_default_profile(&profiles, Some(ShellKind::Fish));
        assert!(fallback.available);
        assert_ne!(fallback.kind, ShellKind::Fish);

        // None falls back to OS default
        let auto = resolve_default_profile(&profiles, None);
        assert!(auto.available);
    }

    #[test]
    fn shell_hooks_enable_incremental_history_persistence() {
        assert!(BASHRC_SCRIPT.contains("shopt -s histappend"));
        assert!(BASHRC_SCRIPT.contains("history -a"));
        assert!(ZSHRC_SCRIPT.contains("APPEND_HISTORY"));
        assert!(ZSHRC_SCRIPT.contains("INC_APPEND_HISTORY"));
    }

    #[test]
    fn ensure_private_dir_rejects_raw_system_temp_root() {
        assert!(ensure_private_dir(&std::env::temp_dir()).is_err());
    }

    #[test]
    fn resolve_xdg_config_dir_follows_xdg_base_dir_spec() {
        // Absolute XDG_CONFIG_HOME wins over HOME
        assert_eq!(
            resolve_xdg_config_dir(
                Some(OsStr::new("/custom/config")),
                Some(OsStr::new("/home/alice")),
            )
            .unwrap(),
            PathBuf::from("/custom/config").join("daX")
        );

        // Relative XDG_CONFIG_HOME is ignored per XDG spec -> falls back to $HOME/.config/daX
        assert_eq!(
            resolve_xdg_config_dir(
                Some(OsStr::new("relative/config")),
                Some(OsStr::new("/home/alice")),
            )
            .unwrap(),
            PathBuf::from("/home/alice").join(".config").join("daX")
        );

        // Empty XDG_CONFIG_HOME falls back to $HOME/.config/daX
        assert_eq!(
            resolve_xdg_config_dir(Some(OsStr::new("")), Some(OsStr::new("/home/alice"))).unwrap(),
            PathBuf::from("/home/alice").join(".config").join("daX")
        );

        // Missing XDG_CONFIG_HOME falls back to $HOME/.config/daX
        assert_eq!(
            resolve_xdg_config_dir(None, Some(OsStr::new("/home/alice"))).unwrap(),
            PathBuf::from("/home/alice").join(".config").join("daX")
        );

        // Relative HOME and invalid XDG fail closed
        assert!(resolve_xdg_config_dir(
            Some(OsStr::new("relative/config")),
            Some(OsStr::new("relative/home")),
        )
        .is_err());

        // Both missing fail closed
        assert!(resolve_xdg_config_dir(None, None).is_err());
    }

    #[test]
    fn bashrc_script_forwards_unix_user_rc_without_affecting_msys() {
        assert!(BASHRC_SCRIPT.contains("msys*|cygwin*) ;;"));
        assert!(BASHRC_SCRIPT.contains("__DAX_BASHRC_SOURCED"));
        assert!(BASHRC_SCRIPT.contains("source /etc/bash.bashrc"));
        assert!(BASHRC_SCRIPT.contains("source \"$HOME/.bashrc\""));
        assert!(BASHRC_SCRIPT.contains("BASH_SOURCE[0]"));

        // User rc forwarding must occur before daX sets TERM, PS1, PROMPT_COMMAND, and DEBUG trap
        let user_rc_idx = BASHRC_SCRIPT.find("source \"$HOME/.bashrc\"").unwrap();
        let term_idx = BASHRC_SCRIPT.find("export TERM=xterm-256color").unwrap();
        let ps1_idx = BASHRC_SCRIPT.find("PS1=\"\"").unwrap();
        let prompt_cmd_idx = BASHRC_SCRIPT
            .find("PROMPT_COMMAND='__dax_prompt_cmd'")
            .unwrap();
        let trap_idx = BASHRC_SCRIPT.find("trap '__dax_preexec' DEBUG").unwrap();
        assert!(user_rc_idx < term_idx);
        assert!(term_idx < ps1_idx);
        assert!(ps1_idx < prompt_cmd_idx);
        assert!(prompt_cmd_idx < trap_idx);
    }

    #[test]
    fn zshrc_script_enables_linux_color_ls() {
        assert!(ZSHRC_SCRIPT.contains("linux*)"));
        assert!(ZSHRC_SCRIPT.contains("alias ls='ls --color=auto'"));
    }
}
